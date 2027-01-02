mod audio;
mod models;
mod recognize;
use crate::{
    Engine,
    db::Settings,
    error::{Result, err},
};
use anyhow::{Context, ensure};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
struct Control {
    stop: CancellationToken,
    cancel: CancellationToken,
}
struct Job {
    sink: Arc<dyn crate::EventSink>,
    id: String,
    prefs: Settings,
    control: Control,
}
pub struct Voice {
    active: Arc<Mutex<Option<Control>>>,
    worker: Mutex<Option<Worker>>,
}
struct Worker {
    tx: mpsc::Sender<Job>,
    thread: std::thread::JoinHandle<()>,
}
impl Voice {
    pub fn new(dir: PathBuf) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let active = Arc::new(Mutex::new(None));
        let current = active.clone();
        let thread = std::thread::Builder::new()
            .name("tinyasr".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut cache = models::Cache::default();
                while let Ok(job) = rx.recv() {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        job.record(&mut cache, &dir)
                    }))
                    .unwrap_or_else(|_| {
                        cache = Default::default();
                        Err(anyhow::anyhow!(
                            "Ошибка распознавания TinyASR. Повторите запись."
                        ))
                    });
                    let mut guard = current.lock().unwrap();
                    if !job.control.cancel.is_cancelled() {
                        match result {
                            Ok(text) => job.emit("voice_final", json!({"text":text})),
                            Err(e) => {
                                job.emit("voice_error", json!({"message":format!("Диктовка: {e}")}))
                            }
                        }
                    }
                    *guard = None;
                    job.state("idle");
                }
            })?;
        Ok(Self {
            worker: Mutex::new(Some(Worker { tx, thread })),
            active,
        })
    }

    pub async fn shutdown(&self) {
        let worker = self.worker.lock().unwrap().take();
        if let Some(Worker { tx, thread }) = worker {
            drop(tx);
            if let Some(control) = self.active.lock().unwrap().as_ref() {
                control.cancel.cancel();
            }
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
    }
}
impl Job {
    fn emit(&self, event: &str, mut data: Value) {
        data["id"] = json!(self.id);
        self.sink.emit(event, data);
    }
    fn state(&self, state: &str) {
        self.emit("voice_state", json!({"state":state}))
    }
    fn record(&self, cache: &mut models::Cache, dir: &std::path::Path) -> anyhow::Result<String> {
        self.state("loading");
        let cancel = &self.control.cancel;
        #[cfg(target_os = "macos")]
        microphone_permission(&self.control, |request| {
            unsafe extern "C" {
                fn burmalda_microphone_access(request: i32) -> i32;
            }
            // SAFETY: microphone.m takes and returns C int, retaining no caller state.
            unsafe { burmalda_microphone_access(i32::from(request)) }
        })?;
        cache.load(
            dir,
            self.prefs.voice_auto,
            self.prefs.voice_paragraphs,
            cancel,
            |file, bytes, total| {
                self.emit(
                    "voice_state",
                    json!({"state":"downloading","file":file,"bytes":bytes,"total":total}),
                )
            },
        )?;
        ensure!(
            !cancel.is_cancelled() && !self.control.stop.is_cancelled(),
            "Запись отменена"
        );
        let mut decoder =
            recognize::Decoder::new(cache, &self.prefs.voice_language, self.prefs.voice_auto);
        let mut capture = audio::Capture::start()?;
        self.state("recording");
        let preview = |text: &str, lang: &str, eou: Option<(f32, f32)>| {
            self.emit(
                "voice_partial",
                json!({"text":text,"language":lang,"eou":eou}),
            )
        };
        while !self.control.stop.is_cancelled() {
            ensure!(!cancel.is_cancelled(), "Запись отменена");
            capture.check()?;
            match capture.rx.recv_timeout(Duration::from_millis(40)) {
                Ok(data) => decoder.push(&capture.convert.push(&data, false)?, false, preview),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(_) => anyhow::bail!("Микрофон отключён"),
            }
        }
        capture.check()?;
        drop(capture.stream);
        self.state("processing");
        for data in capture.rx.try_iter() {
            ensure!(!cancel.is_cancelled(), "Запись отменена");
            decoder.push(&capture.convert.push(&data, false)?, false, preview)
        }
        decoder.push(&capture.convert.push(&[], true)?, true, preview);
        let text = decoder.result();
        Some(text)
            .filter(|s| !s.is_empty())
            .context("Не слышно речи. Проверьте микрофон и выбранный язык.")
    }
}

#[cfg(any(target_os = "macos", test))]
fn microphone_permission(
    control: &Control,
    mut access: impl FnMut(bool) -> i32,
) -> anyhow::Result<()> {
    // Only the voice worker waits. Check cancellation while macOS owns the prompt.
    let mut request = true;
    loop {
        ensure!(
            !control.cancel.is_cancelled() && !control.stop.is_cancelled(),
            "Запись отменена"
        );
        match access(request) {
            1 => return Ok(()),
            0 => {
                request = false;
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => anyhow::bail!(
                "Нет доступа к микрофону. Откройте Системные настройки → Конфиденциальность и безопасность → Микрофон и разрешите доступ Burmalda AI Code."
            ),
        }
    }
}

#[test]
fn permission_handles_pending_denial_and_cancellation_without_audio() {
    let control = Control::default();
    let mut calls = vec![];
    let mut replies = [0, 1].into_iter();
    microphone_permission(&control, |request| {
        calls.push(request);
        replies.next().unwrap()
    })
    .unwrap();
    assert_eq!(calls, [true, false]);
    let error = microphone_permission(&control, |_| -1).unwrap_err();
    assert!(error.to_string().contains("Системные настройки"));
    let error = microphone_permission(&control, |_| {
        control.cancel.cancel();
        0
    })
    .unwrap_err();
    assert!(error.to_string().contains("отменена"));
    let stopped = Control::default();
    stopped.stop.cancel();
    assert!(microphone_permission(&stopped, |_| unreachable!()).is_err());
}

impl Engine {
    pub fn voice_start(&self, id: String) -> Result<()> {
        let mut active = self
            .voice
            .active
            .lock()
            .map_err(|_| err("Микрофон недоступен"))?;
        if active.is_some() {
            return Err(err("Диктовка уже запущена"));
        }
        let control = Control::default();
        self.voice
            .worker
            .lock()
            .unwrap()
            .as_ref()
            .ok_or_else(|| err("Диктовка остановлена"))?
            .tx
            .send(Job {
                sink: self.events.clone(),
                id,
                prefs: self.db.settings()?,
                control: control.clone(),
            })
            .map_err(|_| err("Перезапустите приложение для диктовки"))?;
        *active = Some(control);
        Ok(())
    }

    pub fn voice_stop(&self) {
        if let Some(c) = self.voice.active.lock().unwrap().as_ref() {
            c.stop.cancel()
        }
    }

    pub fn voice_cancel(&self) {
        if let Some(c) = self.voice.active.lock().unwrap().as_ref() {
            c.cancel.cancel()
        }
    }
}
