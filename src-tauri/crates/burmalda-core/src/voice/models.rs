use anyhow::{Context, Result, anyhow, ensure};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::Path,
    time::Duration,
};
use tinyasr::{Files, Models, lid};
use tokio_util::sync::CancellationToken;

const URL: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/";
struct File {
    name: &'static str,
    size: usize,
    sha: &'static str,
}
const ASR: File = File {
    name: "en-ru-uk.tzf",
    size: 38257705,
    sha: "78ab8bfdf294829dcc804ec9403283bb9ce4e69483ea59812c49ea5934b7ee69",
};
const VAD: File = File {
    name: "silero_vad.onnx",
    size: 2204103,
    sha: "f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31",
};
const PARA: File = File {
    name: "tinypar.tpar",
    size: 809036,
    sha: "0a1d94dd4580a67ba3a38946ff66681e2640bf02e411604410a12b6103896ac9",
};
const LID: File = File {
    name: "tinylid.bin",
    size: 4443098,
    sha: "fd4535843d26625a3267b5ca269e145007c62188da718672930bb409653e64bc",
};

impl File {
    fn valid(&self, b: &[u8]) -> bool {
        b.len() == self.size && format!("{:x}", Sha256::digest(b)) == self.sha
    }
    fn unpack(&self, dir: &Path, gz: &[u8]) -> Result<Vec<u8>> {
        let mut data = Vec::with_capacity(self.size);
        GzDecoder::new(gz)
            .take(self.size as u64 + 1)
            .read_to_end(&mut data)
            .context("Не удалось распаковать модель")?;
        ensure!(
            self.valid(&data),
            "Файл {} не прошёл проверку SHA-256",
            self.name
        );
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(&data)?;
        temp.persist(dir.join(self.name))
            .context("Не удалось сохранить модель")?;
        Ok(data)
    }
    fn get(
        &self,
        dir: &Path,
        stop: &CancellationToken,
        progress: &impl Fn(&str, u64, Option<u64>),
    ) -> Result<Vec<u8>> {
        ensure!(!stop.is_cancelled(), "Загрузка отменена");
        let path = dir.join(self.name);
        if path.metadata().is_ok_and(|m| m.len() == self.size as u64)
            && let Ok(data) = std::fs::read(&path)
            && self.valid(&data)
        {
            return Ok(data);
        }
        progress(self.name, 0, None);
        let download = async {
            // Separate unauthenticated client: HF redirects to its storage CDN.
            let client = reqwest::Client::builder()
                .https_only(true)
                .connect_timeout(Duration::from_secs(20))
                .read_timeout(Duration::from_secs(45))
                .build()?;
            let mut response = client
                .get(format!("{URL}{}.gz", self.name))
                .send()
                .await?
                .error_for_status()?;
            let size = response.content_length();
            let mut gz = Vec::new();
            let mut last = 0;
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    gz.len() + chunk.len() <= self.size + 1_000_000,
                    "Слишком большой архив"
                );
                gz.extend_from_slice(&chunk);
                if gz.len() - last >= 131072 {
                    last = gz.len();
                    progress(self.name, last as u64, size)
                }
            }
            progress(self.name, gz.len() as u64, size);
            Ok::<_, anyhow::Error>(gz)
        };
        // Model loading runs on the dedicated voice thread, outside the caller's runtime.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let bytes = runtime.block_on(async {
            tokio::select! {
                _ = stop.cancelled() => Err(anyhow!("Загрузка отменена")),
                result = download => result,
            }
        }).map_err(|_| anyhow!("Не удалось загрузить {} с Hugging Face. Проверьте подключение и повторите попытку.", self.name))?;
        self.unpack(dir, &bytes)
    }
}

#[derive(Default)]
pub struct Cache {
    pub models: Option<Models>,
    pub lid: Option<lid::Model>,
    paragraphs: bool,
}
impl Cache {
    pub fn load(
        &mut self,
        dir: &Path,
        auto: bool,
        paragraphs: bool,
        stop: &CancellationToken,
        progress: impl Fn(&str, u64, Option<u64>),
    ) -> Result<()> {
        if self.models.is_some() && (!auto || self.lid.is_some()) && self.paragraphs == paragraphs {
            return Ok(());
        }
        std::fs::create_dir_all(dir).context("Не удалось создать папку моделей")?;
        let fetch = |f: &File| f.get(dir, stop, &progress);
        let threads = std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(2)
            .clamp(2, 4);
        let vad = if self.models.is_none() || (auto && self.lid.is_none()) {
            fetch(&VAD)?
        } else {
            Vec::new()
        };
        if self.models.is_none() {
            let mut m = Models::load(Files {
                asr: &fetch(&ASR)?,
                vad: &vad,
            })
            .map_err(|s| anyhow!("TinyASR: {s}"))?;
            m.set_threads(threads);
            self.models = Some(m)
        }
        if paragraphs != self.paragraphs {
            let para = if paragraphs {
                Some(fetch(&PARA)?)
            } else {
                None
            };
            self.models
                .as_mut()
                .unwrap()
                .set_para(para.as_deref())
                .map_err(|s| anyhow!("TinyPar: {s}"))?;
            self.paragraphs = paragraphs;
        }
        if auto && self.lid.is_none() {
            let mut m =
                lid::Model::from_bytes(&fetch(&LID)?).map_err(|s| anyhow!("TinyLID: {s}"))?;
            m.set_vad(&vad).map_err(|s| anyhow!("TinyLID: {s}"))?;
            m.set_threads(threads);
            self.lid = Some(m);
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires network access to the official TinyASR model repository"]
fn download_and_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let stop = CancellationToken::new();
    let mut cache = Cache::default();
    cache.load(dir.path(), true, true, &stop, |file, n, _| {
        if n == 0 {
            println!("Downloading {file}")
        }
    })?;
    drop(cache);
    Cache::default().load(dir.path(), true, true, &stop, |_, _, _| {
        panic!("cache miss")
    })
}

#[cfg(test)]
pub fn fixture(path: &Path, dir: &Path) -> Result<Cache> {
    for f in [&ASR, &PARA, &VAD, &LID] {
        f.unpack(dir, &std::fs::read(path.join(format!("{}.gz", f.name)))?)?;
    }
    let mut cache = Cache::default();
    cache.load(dir, true, true, &CancellationToken::new(), |_, _, _| {
        panic!("cache miss")
    })?;
    Ok(cache)
}
