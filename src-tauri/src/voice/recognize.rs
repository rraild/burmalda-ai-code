use super::models::Cache;
use tinyasr::{Event, Session, Word, lid};

fn append(text: &mut String, words: Vec<Word>) {
    for word in words {
        if !word.join
            && !text.is_empty()
            && !text.ends_with(char::is_whitespace)
            && !word.text.starts_with(char::is_whitespace)
        {
            text.push(' ')
        }
        text.push_str(&word.text)
    }
}
#[derive(Default)]
struct Transcript {
    committed: String,
    preview: String,
    eou: Option<(f32, f32)>,
}
impl Transcript {
    fn apply(&mut self, events: Vec<Event>) {
        self.eou = None;
        for event in events {
            match event {
                Event::Commit(words) => {
                    append(&mut self.committed, words);
                    self.preview.clone_from(&self.committed)
                }
                Event::Replace(words) => {
                    self.committed.clear();
                    append(&mut self.committed, words);
                    self.preview.clone_from(&self.committed)
                }
                Event::Partial { open, tail } => {
                    self.preview.clone_from(&self.committed);
                    append(&mut self.preview, open);
                    append(&mut self.preview, tail)
                }
                Event::Eou { at, p } => self.eou = Some((at, p)),
                Event::Language(_) => (), // Session::lang() reports the resulting language.
            }
        }
    }
}

pub struct Decoder<'a> {
    cache: &'a Cache,
    session: Option<Session<'a>>,
    fallback: &'a str,
    probe: Vec<f32>,
    next: usize,
    text: Transcript,
}
impl<'a> Decoder<'a> {
    pub fn new(cache: &'a Cache, lang: &'a str, auto: bool) -> Self {
        Self {
            cache,
            session: None,
            fallback: lang,
            probe: vec![],
            next: if auto { 32000 } else { 0 },
            text: Transcript::default(),
        }
    }
    fn detect(&mut self, finish: bool) -> Option<String> {
        if self.next == 0 {
            return Some(self.fallback.into());
        }
        if !finish && self.probe.len() < self.next {
            return None;
        }
        let m = self.cache.lid.as_ref()?;
        let audio = m.speech(&self.probe).unwrap_or_default();
        if audio.len() < 16000 && !finish && self.probe.len() < 128000 {
            self.next += 16000;
            return None;
        }
        if audio.len() >= 4000 {
            let scores = m.restrict(
                &m.predict_parallel(&audio, lid::Mode::Fast),
                &["ru", "en", "uk"],
            );
            // `other` aggregates all unsupported languages. With a short sample it
            // can outweigh the best individual language. Wait for more speech.
            let best = m
                .top(&scores, 4)
                .into_iter()
                .find(|(code, _)| matches!(*code, "ru" | "en" | "uk"));
            if let Some((code, prob)) = best
                && prob >= 0.5
            {
                return Some(code.into());
            }
            if !finish && self.probe.len() < 80000 {
                self.next += 16000;
                return None;
            }
            if let Some((code, prob)) = best
                && prob >= 0.3
            {
                return Some(code.into());
            }
        }
        Some(self.fallback.into())
    }
    pub fn push(
        &mut self,
        data: &[f32],
        finish: bool,
        mut emit: impl FnMut(&str, &str, Option<(f32, f32)>),
    ) {
        if self.session.is_none() {
            self.probe.extend_from_slice(data);
            let Some(lang) = self.detect(finish) else {
                return;
            };
            self.session = Some(Session::new(
                self.cache.models.as_ref().unwrap(),
                &[&lang],
                Default::default(),
            ));
        }
        let session = self.session.as_mut().unwrap();
        let data = if self.probe.is_empty() {
            data
        } else {
            &self.probe
        };
        for block in data.chunks(1600) {
            let events = session.push(block);
            if !events.is_empty() {
                self.text.apply(events);
                emit(&self.text.preview, session.lang(), self.text.eou)
            }
        }
        self.probe.clear();
        if finish {
            self.text.apply(session.finish());
        }
    }
    pub fn result(self) -> String {
        self.text.committed.trim().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacement_partial_and_join() {
        let w = |s: &str, join| Word {
            text: s.into(),
            start: 0.,
            end: 1.,
            join,
        };
        let mut t = Transcript::default();
        t.apply(vec![
            Event::Commit(vec![w("Да", false)]),
            Event::Partial {
                open: vec![w(",", true)],
                tail: vec![w("нет", false)],
            },
        ]);
        assert_eq!(t.preview, "Да, нет");
        assert_eq!(t.committed, "Да");
        t.apply(vec![Event::Replace(vec![
            w("Да.", false),
            w("\n\nНет!", false),
        ])]);
        assert_eq!(t.committed, "Да.\n\nНет!")
    }
    #[test]
    #[ignore = "requires official model archives and English PCM WAV in BURMALDA_VOICE_TEST"]
    fn real_wav() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var_os("BURMALDA_VOICE_TEST").unwrap());
        let temp = tempfile::tempdir()?;
        let cache = crate::voice::models::fixture(&dir, temp.path())?;
        let wav = std::fs::read(dir.join("test.wav"))?;
        let i = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        let (samples, remainder) = wav[i..].as_chunks::<2>();
        assert!(remainder.is_empty(), "incomplete PCM sample");
        let audio = samples
            .iter()
            .map(|&b| i16::from_le_bytes(b) as f32 / 32768.)
            .collect::<Vec<_>>();
        for auto in [false, true] {
            let mut d = Decoder::new(&cache, if auto { "ru" } else { "en" }, auto);
            let mut partial = 0;
            for block in audio.chunks(320) {
                d.push(block, false, |text, _, _| {
                    if !text.is_empty() {
                        partial += 1
                    }
                })
            }
            d.push(&[], true, |_, _, _| {});
            assert_eq!(d.session.as_ref().unwrap().lang(), "en");
            let text = d.result();
            println!("Test WAV ({partial} previews): {text}");
            assert!(partial > 0 && text.split_whitespace().count() >= 3);
        }
        Ok(())
    }
}
