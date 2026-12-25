//! Speech to text with an offline NeMo transducer (Parakeet): encoder, decoder, joiner and tokens in one folder. The
//! model is held in memory only as long as the `Transducer` lives.

use std::path::Path;

use crate::{load_dlls, path};

/// The files of a transducer folder, as the catalog names them.
pub const FILES: [&str; 4] = ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"];

/// A word of a piece: when it begins, seconds from the piece's start, and how sure the model is of it, 0..=1.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub at: f32,
    pub text: String,
    pub sure: f32,
}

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

    /// The words of a piece; None when the model gave no result.
    pub fn words(&self, piece_16k: &[f32]) -> Option<Vec<Said>> {
        let s = self.r.create_stream();
        s.accept_waveform(16000, piece_16k);
        self.r.decode(&s);
        let r = s.get_result()?;
        Some(join(&r.tokens, &r.timestamps?, &r.ys_log_probs))
    }
}

/// Tokens as words: one that begins with a space (or its mark) begins a word. A word is as sure as its least sure
/// token with a letter or digit (a doubt about a comma is none about the word); all are sure without `logs`.
fn join(tokens: &[String], times: &[f32], logs: &[f32]) -> Vec<Said> {
    let mut out: Vec<Said> = vec![];
    for (i, (t, &at)) in tokens.iter().zip(times).enumerate() {
        let part = t.trim_matches([' ', '\u{2581}']);
        let sure = logs.get(i).filter(|_| part.chars().any(char::is_alphanumeric)).map_or(1.0, |p| p.exp().clamp(0.0, 1.0));
        match out.last_mut() {
            Some(l) if !t.starts_with([' ', '\u{2581}']) => {
                l.text.push_str(part);
                l.sure = l.sure.min(sure);
            }
            _ => out.push(Said { at, text: part.to_string(), sure }),
        }
    }
    out.retain(|w| !w.text.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_make_words() {
        let t = [" При", "віт", ",", "\u{2581}сві", "те", ".", " ", "Так"].map(String::from);
        let times = [0.1, 0.2, 0.3, 0.8, 0.9, 1.0, 1.5, 1.6];
        let said = |logs: &[f32]| join(&t, &times, logs).into_iter().map(|w| (w.at, w.text, w.sure)).collect::<Vec<_>>();
        assert_eq!(said(&[]), [(0.1, "Привіт,".into(), 1.0), (0.8, "світе.".into(), 1.0), (1.5, "Так".into(), 1.0)]);
        let half = 0.5f32.ln();
        let sure: Vec<f32> = said(&[0.0, half, -9.0, 0.0, 0.0, -9.0, -9.0, 0.0]).into_iter().map(|w| w.2).collect();
        assert!((sure[0] - 0.5).abs() < 1e-6 && sure[1..] == [1.0, 1.0], "{sure:?}");
    }
}
