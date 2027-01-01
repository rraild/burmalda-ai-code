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
