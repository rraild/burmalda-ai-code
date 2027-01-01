use anyhow::{Context, Result, bail, ensure};
use cpal::{
    self, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rubato::{FftFixedInOut, Resampler};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender},
};

pub struct Capture {
    pub stream: Stream,
    pub rx: Receiver<Vec<f32>>,
    pub convert: Converter,
    failed: Arc<AtomicBool>,
}
fn mono<T: SizedSample>(buf: &[T], channels: usize) -> Vec<f32>
where
    f32: FromSample<T>,
{
    buf.chunks_exact(channels)
        .map(|frame| {
            let x = frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
            if x.is_finite() { x.clamp(-1., 1.) } else { 0. }
        })
        .collect()
}
fn stream<T: SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    tx: SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let full = failed.clone();
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _| {
            // Never wait on the audio callback. Surface overflow instead of losing words silently.
            if tx.try_send(mono(data, channels)).is_err() {
                full.store(true, Ordering::Release)
            }
        },
        move |_| failed.store(true, Ordering::Release),
        None,
    )?)
}
impl Capture {
    pub fn start() -> Result<Self> {
        let device = cpal::default_host()
            .default_input_device()
            .context("Микрофон не найден. Подключите устройство ввода.")?;
        let native = device
            .default_input_config()
            .context("Не удалось получить параметры микрофона")?;
        let config = native.config();
        ensure!(config.channels > 0, "Микрофон не передаёт звук");
        let convert = Converter::new(config.sample_rate.0 as usize)?;
        let (tx, rx) = mpsc::sync_channel(512);
        let failed = Arc::new(AtomicBool::new(false));
        macro_rules! open {($($fmt:ident:$t:ty),*)=>{match native.sample_format(){
            $(SampleFormat::$fmt=>stream::<$t>(&device,&config,tx,failed.clone()),)*
            _=>bail!("Формат микрофона не поддерживается")
        }}}
        let stream =
            open!(F32:f32,F64:f64,I8:i8,I16:i16,I32:i32,I64:i64,U8:u8,U16:u16,U32:u32,U64:u64)
                .context("Нет доступа к микрофону. Проверьте разрешения в настройках системы.")?;
        stream.play().context("Не удалось включить микрофон")?;
        Ok(Self {
            stream,
            rx,
            convert,
            failed,
        })
    }
    pub fn check(&self) -> Result<()> {
        ensure!(
            !self.failed.load(Ordering::Acquire),
            "Поток микрофона прерван или переполнен. Проверьте устройство и повторите запись."
        );
        Ok(())
    }
}

pub struct Converter {
    fft: Option<FftFixedInOut<f32>>,
    pending: Vec<f32>,
    skip: usize,
    rate: usize,
    total: usize,
    sent: usize,
}
impl Converter {
    fn new(rate: usize) -> Result<Self> {
        ensure!(
            (8000..=384000).contains(&rate),
            "Частота микрофона не поддерживается"
        );
        let fft = if rate == 16000 {
            None
        } else {
            Some(FftFixedInOut::new(rate, 16000, rate / 50, 1)?)
        };
        let skip = fft.as_ref().map_or(0, |f| f.output_delay());
        Ok(Self {
            fft,
            pending: vec![],
            skip,
            rate,
            total: 0,
            sent: 0,
        })
    }
    pub fn push(&mut self, data: &[f32], finish: bool) -> Result<Vec<f32>> {
        let Some(fft) = &mut self.fft else {
            return Ok(data.to_vec());
        };
        self.pending.extend_from_slice(data);
        self.total += data.len();
        let mut out = Vec::new();
        let size = fft.input_frames_next();
        let target = self.total * 16000 / self.rate;
        while self.pending.len() >= size || (finish && self.sent < target) {
            if self.pending.len() < size {
                self.pending.resize(size, 0.)
            }
            let block = fft.process(&[&self.pending[..size]], None)?;
            self.pending.drain(..size);
            let samples = &block[0][self.skip..];
            self.skip = 0;
            let n = samples.len().min(target.saturating_sub(self.sent));
            out.extend_from_slice(&samples[..n]);
            self.sent += n;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn downmix_and_flush() {
        let data = mono(&[0i16, 16384, -16384, 16384], 2);
        assert_eq!(data, [0.25, 0.0]);
        for rate in [8000, 16000, 44100, 48000, 96000] {
            let mut c = Converter::new(rate).unwrap();
            let mut audio = vec![];
            for block in vec![0.3; rate + 33].chunks(417) {
                audio.extend(c.push(block, false).unwrap())
            }
            audio.extend(c.push(&[], true).unwrap());
            assert_eq!(audio.len(), (rate + 33) * 16000 / rate);
            assert!((audio[1000] - 0.3).abs() < 0.01)
        }
    }
}
