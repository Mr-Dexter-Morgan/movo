//! An emoji for a sentence by its mood: rules for a few plain words (`words`), else the emotion a small model hears in
//! it (multilingual-emotions-small, 28 emotions of GoEmotions, run by ONNX Runtime on the processor).

mod tokens;
mod words;

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor;

pub use words::by_words;

/// The model's files, as the catalog names them.
pub const MODEL: &str = "model.onnx";
pub const TOKENIZER: &str = "tokenizer.json";

/// The model's emotions in the order of its answer: from which score each counts (the authors' `thresholds.json` of
/// this version) and its emoji; the last one is «neutral».
const EMOTIONS: [(f32, &str); 28] = [
    (0.4, "🔥"),   // admiration
    (0.2, "😂"),   // amusement
    (0.28, "😡"),  // anger
    (0.16, "😤"),  // annoyance
    (0.16, "👍"),  // approval
    (0.28, "🤗"),  // caring
    (0.16, "😕"),  // confusion
    (0.26, "🤔"),  // curiosity
    (0.3, "🤩"),   // desire
    (0.16, "😞"),  // disappointment
    (0.2, "👎"),   // disapproval
    (0.32, "🤢"),  // disgust
    (0.2, "🤦"),   // embarrassment
    (0.18, "🎉"),  // excitement
    (0.2, "😱"),   // fear
    (0.6, "🙏"),   // gratitude
    (0.1, "💔"),   // grief
    (0.26, "😊"),  // joy
    (0.5, "❤️"),   // love
    (0.62, "😬"),  // nervousness
    (0.4, "🤞"),   // optimism
    (0.28, "💪"),  // pride
    (0.18, "💡"),  // realization
    (0.32, "😌"),  // relief
    (0.14, "😔"),  // remorse
    (0.34, "😢"),  // sadness
    (0.2, "😮"),   // surprise
    (0.36, ""),    // neutral
];

pub struct Mood {
    tokens: tokens::Tokens,
    session: Session,
}

impl Mood {
    /// The model in `dir`, run by the ONNX Runtime at `runtime` (its full path) on `threads` threads.
    pub fn load(dir: &Path, runtime: &Path, threads: usize) -> Result<Mood, String> {
        let runtime = ort::init_from(runtime).map_err(|e| e.to_string())?.build().map_err(|e| e.to_string())?;
        let session = Session::builder(&runtime)
            .and_then(|b| b.with_intra_threads(threads)?.with_intra_op_spinning(false)?.commit_from_file(dir.join(MODEL)))
            .map_err(|e| e.to_string())?;
        Ok(Mood { tokens: tokens::Tokens::load(&dir.join(TOKENIZER))?, session })
    }

    /// The emotions' scores (0..1), in the order of `EMOTIONS`.
    fn scores(&mut self, text: &str) -> Result<Vec<f32>, String> {
        let ids = self.tokens.ids(text);
        let n = ids.len();
        let go = || -> ort::Result<Vec<f32>> {
            let mask = Tensor::from_array(([1, n], vec![1i64; n]))?;
            let ids = Tensor::from_array(([1, n], ids))?;
            let out = self.session.run(ort::inputs!["input_ids" => ids, "attention_mask" => mask])?;
            let (_, v) = out[0].try_extract_tensor::<f32>()?;
            Ok(v.iter().map(|x| 1.0 / (1.0 + (-x).exp())).collect())
        };
        let s = go().map_err(|e| e.to_string())?;
        if s.len() == EMOTIONS.len() { Ok(s) } else { Err(format!("{} scores", s.len())) }
    }

    /// The emoji of `text`: the rules', else of its strongest emotion when that one counts; None for a plain text.
    pub fn emoji(&mut self, text: &str) -> Result<Option<&'static str>, String> {
        if let Some(said) = by_words(text) {
            return Ok(said);
        }
        let s = self.scores(text)?;
        let best = s.iter().zip(EMOTIONS).max_by(|a, b| a.0.total_cmp(b.0));
        Ok(best.filter(|(s, (from, e))| **s >= *from && !e.is_empty()).map(|(_, (_, e))| e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MOOD_MODEL`: the model's folder; `MOOD_RUNTIME`: onnxruntime.dll; `MOOD_CASES`: JSON lines
    /// {"text", "ids", "scores"} made by the model's own Python libraries.
    #[test]
    #[ignore = "needs the model"]
    fn answers_as_the_reference() {
        let var = |n: &str| std::env::var(n).unwrap();
        let t = std::time::Instant::now();
        let mut m = Mood::load(Path::new(&var("MOOD_MODEL")), Path::new(&var("MOOD_RUNTIME")), 4).unwrap();
        println!("loaded in {:?}", t.elapsed());
        let (mut n, mut far, mut slow) = (0, 0f32, std::time::Duration::ZERO);
        for line in std::fs::read_to_string(var("MOOD_CASES")).unwrap().lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let text = v["text"].as_str().unwrap();
            let ids: Vec<i64> = v["ids"].as_array().unwrap().iter().map(|x| x.as_i64().unwrap()).collect();
            assert_eq!(m.tokens.ids(text), ids, "{text:?}");
            let t = std::time::Instant::now();
            let s = m.scores(text).unwrap();
            slow = slow.max(t.elapsed());
            for (a, b) in s.iter().zip(v["scores"].as_array().unwrap()) {
                far = far.max((a - b.as_f64().unwrap() as f32).abs());
            }
            n += 1;
        }
        println!("{n} texts, scores differ by {far} at most, the slowest {slow:?}");
        assert!(n > 100 && far < 0.02);
    }
}
