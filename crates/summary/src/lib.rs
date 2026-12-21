//! The summary of a record: what it was about, decisions, tasks, open questions. `make` asks a language model for it
//! (quick: once; detailed: topic by topic, then checked), `server` runs one on this PC, `Summary` is what is kept
//! beside the record. Nothing here shows text to the user: the program words the steps and errors itself.

mod ask;
mod make;
pub mod server;
mod talk;

use std::path::Path;

use records::{Record, write_atomic};
use serde_json::{Value, json};

pub use ask::{Heard, Model, Question};
pub use make::{Shown, Step, make};
pub use talk::Talk;

pub const FILE: &str = "summary.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// the user stopped it
    Stopped,
    /// no video card that can take the model: the free memory of the best one, MB (none: no card)
    NoRoom { needed_mb: u64, free_mb: Option<u64> },
    /// said nothing for too long, or ended by itself
    Silent,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Decisions,
    Tasks,
    Questions,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Decisions, Part::Tasks, Part::Questions];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Part::Decisions => "decisions",
            Part::Tasks => "tasks",
            Part::Questions => "questions",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Point {
    pub text: String,
    /// a task: who does it (`records::speaker_key`, "" not known) and when, in the words of the talk
    pub who: String,
    pub due: String,
    /// the lines it comes from, by their start in seconds; none in a point the user added
    pub at: Vec<f64>,
    /// a number or a name in it is not in the talk
    pub doubt: bool,
    /// written or corrected by the user
    pub edited: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// the model's id
    pub model: String,
    /// when it was made (UTC, ISO 8601)
    pub made: String,
    pub detailed: bool,
    /// the text it was made from (`Talk::mark`)
    pub of: String,
    pub about: String,
    pub decisions: Vec<Point>,
    pub tasks: Vec<Point>,
    pub questions: Vec<Point>,
}

impl Summary {
    pub fn part(&self, p: Part) -> &Vec<Point> {
        match p {
            Part::Decisions => &self.decisions,
            Part::Tasks => &self.tasks,
            Part::Questions => &self.questions,
        }
    }

    pub fn part_mut(&mut self, p: Part) -> &mut Vec<Point> {
        match p {
            Part::Decisions => &mut self.decisions,
            Part::Tasks => &mut self.tasks,
            Part::Questions => &mut self.questions,
        }
    }

    /// The text of the record is another one than the summary was made from.
    pub fn outdated(&self, talk: &Talk) -> bool {
        self.of != talk.mark()
    }

    /// None: the record has no summary. A file that cannot be read is an error, never taken for none: it may hold the
    /// user's own words.
    pub fn load(rec: &Record) -> Result<Option<Summary>, String> {
        let path = rec.dir.join(FILE);
        match std::fs::read_to_string(&path) {
            Ok(t) => Summary::from_json(&t).map(Some).ok_or_else(|| format!("{}: not a summary", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, rec: &Record) -> Result<(), String> {
        self.save_as(&rec.dir.join(FILE))
    }

    pub fn save_as(&self, path: &Path) -> Result<(), String> {
        write_atomic(path, (serde_json::to_string_pretty(&self.to_json()).unwrap_or_default() + "\n").as_bytes())
    }

    fn to_json(&self) -> Value {
        let points = |p: Part| -> Value {
            self.part(p).iter().map(|x| {
                let mut v = json!({ "text": x.text, "at": x.at });
                if p == Part::Tasks {
                    v["who"] = json!(x.who);
                    v["due"] = json!(x.due);
                }
                for (k, on) in [("doubt", x.doubt), ("edited", x.edited)] {
                    if on {
                        v[k] = json!(true);
                    }
                }
                v
            }).collect()
        };
        json!({
            "version": 1, "model": self.model, "made": self.made, "detailed": self.detailed, "of": self.of, "about": self.about,
            "decisions": points(Part::Decisions), "tasks": points(Part::Tasks), "questions": points(Part::Questions),
        })
    }

    fn from_json(text: &str) -> Option<Summary> {
        let v: Value = serde_json::from_str(text).ok()?;
        if v["version"].as_u64() != Some(1) {
            return None;
        }
        let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let mut out = Summary { model: s(&v["model"]), made: s(&v["made"]), detailed: v["detailed"] == true, of: s(&v["of"]), about: s(&v["about"]), ..Default::default() };
        for p in Part::ALL {
            for x in v[p.key()].as_array()? {
                out.part_mut(p).push(Point {
                    text: x["text"].as_str()?.to_string(),
                    who: s(&x["who"]),
                    due: s(&x["due"]),
                    at: x["at"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default(),
                    doubt: x["doubt"] == true,
                    edited: x["edited"] == true,
                });
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_kept_comes_back_word_for_word() {
        let odd = "Ціна «5» \"six\" C:\\нова\\тека <b class=\"x\">\u{426}</b>";
        let mut s = Summary { model: "qwen".into(), made: "2026-12-21T10:00:00Z".into(), detailed: true, of: "ab".into(), about: odd.into(), ..Default::default() };
        s.tasks.push(Point { text: odd.into(), who: "speaker:2".into(), due: "до п'ятниці".into(), at: vec![1.5, 60.0], doubt: true, edited: false });
        s.questions.push(Point { text: odd.into(), edited: true, ..Default::default() });
        let dir = std::env::temp_dir().join(format!("movo-summary-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = records::create(&dir, std::time::SystemTime::now()).unwrap();
        assert_eq!(Summary::load(&rec), Ok(None));
        s.save(&rec).unwrap();
        assert_eq!(Summary::load(&rec), Ok(Some(s)));
        for broken in ["", "{}", r#"{"version":2}"#, r#"{"version":1,"decisions":[]}"#] {
            std::fs::write(rec.dir.join(FILE), broken).unwrap();
            assert!(Summary::load(&rec).is_err(), "{broken}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
