//! Speech to text with an offline NeMo transducer (Parakeet): encoder, decoder, joiner and tokens in one folder. The
//! model is held in memory only as long as the `Transducer` lives.

use std::path::Path;

use crate::{load_dlls, path};

/// The files of a transducer folder, as the catalog names them.
pub const FILES: [&str; 4] = ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"];

pub struct Transducer {
    r: sherpa_onnx::OfflineRecognizer,
}

impl Transducer {
    /// Loads the model from `dir` (greedy search on the CPU, `threads` threads).
    pub fn new(dir: &Path, threads: usize) -> Result<Transducer, String> {
        load_dlls()?;
        let mut c = sherpa_onnx::OfflineRecognizerConfig::default();
        let m = &mut c.model_config;
        m.transducer.encoder = Some(path(&dir.join(FILES[0]))?);
        m.transducer.decoder = Some(path(&dir.join(FILES[1]))?);
        m.transducer.joiner = Some(path(&dir.join(FILES[2]))?);
        m.tokens = Some(path(&dir.join(FILES[3]))?);
        m.model_type = Some("nemo_transducer".into());
        m.num_threads = threads.max(1) as i32;
        m.provider = Some("cpu".into());
        c.decoding_method = Some("greedy_search".into());
        let r = sherpa_onnx::OfflineRecognizer::create(&c).ok_or(format!("the model in {} did not load", dir.display()))?;
        Ok(Transducer { r })
    }

    /// The text of one piece of 16 kHz mono speech; None when the model gave no result.
    pub fn text(&self, piece_16k: &[f32]) -> Option<String> {
        let s = self.r.create_stream();
        s.accept_waveform(16000, piece_16k);
        self.r.decode(&s);
        s.get_result().map(|r| r.text.trim().to_string())
    }

    /// The words of a piece and when each begins, seconds from its start; None when the model gave no result.
    pub fn words(&self, piece_16k: &[f32]) -> Option<Vec<(f32, String)>> {
        let s = self.r.create_stream();
        s.accept_waveform(16000, piece_16k);
        self.r.decode(&s);
        let r = s.get_result()?;
        Some(join(&r.tokens, &r.timestamps?))
    }
}

/// Tokens as words: one that begins with a space (or its mark) begins a word.
fn join(tokens: &[String], times: &[f32]) -> Vec<(f32, String)> {
    let mut out: Vec<(f32, String)> = vec![];
    for (t, &at) in tokens.iter().zip(times) {
        let part = t.trim_matches([' ', '\u{2581}']);
        match out.last_mut() {
            Some(l) if !t.starts_with([' ', '\u{2581}']) => l.1.push_str(part),
            _ => out.push((at, part.to_string())),
        }
    }
    out.retain(|w| !w.1.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_make_words() {
        let t = [" При", "віт", ",", "\u{2581}сві", "те", ".", " ", "Так"].map(String::from);
        let got = join(&t, &[0.1, 0.2, 0.3, 0.8, 0.9, 1.0, 1.5, 1.6]);
        assert_eq!(got, [(0.1, "Привіт,".into()), (0.8, "світе.".into()), (1.5, "Так".into())]);
    }
}
