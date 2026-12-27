//! The summary of a record: what it was about, decisions, tasks, open questions. `make` asks a language model for it
//! (quick: once; detailed: topic by topic, then checked), `server` runs one on this PC, `remote` asks a service or a
//! server of the user's, `Summary` is what is kept
//! beside the record. Nothing here shows text to the user: the program words the steps and errors itself.

mod address;
mod ask;
pub mod compare;
mod key;
mod make;
pub mod remote;
mod rules;
pub mod server;
mod service;
mod talk;

use std::collections::BTreeMap;
use std::path::Path;

use records::{Record, write_atomic};
use serde_json::{Value, json};

pub use address::{Address, BadAddress};
pub use ask::{Heard, Model, Question};
pub use key::Key;
pub use make::{Shown, Step, make, smaller};
pub use rules::Rules;
pub use service::Service;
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
    /// a service or a server of the user's did not do it
    Server(Fault),
    Failed(String),
}

/// Why a server made no summary. Never holds its own words: they are somebody else's and may repeat the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// no server is connected, or another one than the summary was asked of
    NotConnected,
    /// the user has not agreed to send texts there
    NoConsent,
    NoKey,
    /// the key is not taken (401)
    BadKey,
    /// this key may not do it, or not from this country (403)
    Denied,
    /// too many questions, or the money is spent (402, 429)
    Limit,
    NoModel,
    /// not reached
    Offline,
    /// reached, but it said nothing for too long
    Slow,
    /// another program answers there now, or its model does not stay on this PC any more
    Changed,
    /// it answers, but cannot work now (5xx)
    Down,
    /// it stopped in the middle of the answer
    Cut,
    /// the model declined to answer
    Declined,
    /// the talk or its answer is longer than the model takes
    TooLong,
    /// it sends to another address (3xx)
    Moved,
    /// it did not take the question, with this HTTP status
    Refused(u16),
    /// what it answered is no summary
    Unreadable,
}

impl From<Fault> for Error {
    fn from(f: Fault) -> Error {
        Error::Server(f)
    }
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
    /// the server that made it, as the user knows it; "": a model on this PC
    pub by: String,
    /// when it was made (UTC, ISO 8601)
    pub made: String,
    pub detailed: bool,
    /// the text it was made from (`Talk::mark`)
    pub of: String,
    /// the speakers' names it was made with, by `records::speaker_key`: they are in the words of its points
    pub names: BTreeMap<String, String>,
    pub about: String,
    /// `about` is the user's
    pub about_edited: bool,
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
        Summary::read(&rec.dir.join(FILE))
    }

    fn read(path: &Path) -> Result<Option<Summary>, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => Summary::from_json(&t).map(Some).ok_or_else(|| format!("{}: not a summary", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// With the names speakers have now where a point was written with «Мовець 1»: such a name is never declined, a
    /// real one is, and stays as it was written.
    pub fn named(mut self, talk: &Talk) -> Summary {
        let mut renamed: Vec<(String, String)> = vec![];
        for (key, was) in &mut self.names {
            let Some(now) = talk.name_of(key) else { continue };
            if now != was && numbered(was) {
                renamed.push((std::mem::replace(was, now.into()), now.into()));
            }
        }
        for (was, now) in &renamed {
            let put = |s: &mut String| *s = replaced(s, was, now);
            put(&mut self.about);
            for p in Part::ALL {
                self.part_mut(p).iter_mut().filter(|p| !p.edited).for_each(|p| put(&mut p.text));
            }
        }
        self
    }

    /// Does what the user asked; false: what they saw is not there any more.
    pub fn edit(&mut self, e: &Edit) -> bool {
        let (text, due) = (e.point.text.trim(), e.point.due.trim());
        let Some(part) = e.part else {
            if self.about != e.was {
                return false;
            }
            (self.about, self.about_edited) = (text.into(), true);
            return true;
        };
        let points = self.part_mut(part);
        let Some(at) = e.at else {
            if text.is_empty() {
                return false;
            }
            points.push(Point { text: text.into(), who: e.point.who.clone(), due: due.into(), edited: true, ..Default::default() });
            return true;
        };
        if points.get(at).is_none_or(|p| p.text != e.was) {
            return false;
        }
        if text.is_empty() {
            points.remove(at);
            return true;
        }
        let p = &mut points[at];
        if (p.text.as_str(), p.who.as_str(), p.due.as_str()) != (text, e.point.who.as_str(), due) {
            *p = Point { text: text.into(), who: e.point.who.clone(), due: due.into(), at: std::mem::take(&mut p.at), doubt: false, edited: true };
        }
        true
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
        let mut out = json!({
            "version": 1, "model": self.model, "made": self.made, "detailed": self.detailed, "of": self.of, "names": self.names,
            "about": self.about, "about_edited": self.about_edited,
            "decisions": points(Part::Decisions), "tasks": points(Part::Tasks), "questions": points(Part::Questions),
        });
        if !self.by.is_empty() {
            out["by"] = json!(self.by);
        }
        out
    }

    fn from_json(text: &str) -> Option<Summary> {
        let v: Value = serde_json::from_str(text).ok()?;
        if v["version"].as_u64() != Some(1) {
            return None;
        }
        let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let mut out = Summary { model: s(&v["model"]), by: s(&v["by"]), made: s(&v["made"]), detailed: v["detailed"] == true, of: s(&v["of"]), about: s(&v["about"]), about_edited: v["about_edited"] == true, ..Default::default() };
        out.names = v["names"].as_object().into_iter().flatten().map(|(k, n)| (k.clone(), s(n))).collect();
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

/// One change of the user's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    /// none: what the talk was about
    pub part: Option<Part>,
    /// the point's place in its part; none: a new one
    pub at: Option<usize>,
    /// its words as the user saw them
    pub was: String,
    /// its new words, who and when; without words it is deleted
    pub point: Point,
}

/// A name like «Мовець 1»: nobody's own.
fn numbered(name: &str) -> bool {
    name.split(' ').next_back().is_some_and(|n| n.parse::<u32>().is_ok())
}

/// `s` with each `was` that is not a part of a longer word or number put as `now`.
fn replaced(s: &str, was: &str, now: &str) -> String {
    let (mut out, mut rest) = (String::new(), s);
    while let Some(i) = rest.find(was) {
        let (before, after) = (&rest[..i], &rest[i + was.len()..]);
        let whole = !before.ends_with(char::is_alphanumeric) && !after.starts_with(char::is_alphanumeric);
        out.push_str(before);
        out.push_str(if whole { now } else { was });
        rest = after;
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(names: &[(&str, &str)]) -> Talk {
        Talk { lines: names.iter().map(|(k, n)| talk::Said { key: k.to_string(), name: n.to_string(), text: "так".into(), start: 0.0 }).collect() }
    }

    #[test]
    fn a_speaker_named_later_is_named_in_the_points() {
        let names = [("speaker:1", "Мовець 1"), ("speaker:10", "Мовець 10"), ("speaker:2", "Олена")];
        let point = |t: &str, edited| Point { text: t.into(), edited, ..Default::default() };
        let s = Summary {
            names: names.iter().map(|(k, n)| (k.to_string(), n.to_string())).collect(),
            about: "Мовець 1 і Мовець 10".into(),
            tasks: vec![point("Мовець 1 напише Олені", false), point("Мовець 1 — мої слова", true)],
            ..Default::default()
        };
        let now = s.clone().named(&talk(&[("speaker:1", "Сергій"), ("speaker:10", "Мовець 10"), ("speaker:2", "Леся")]));
        assert_eq!(now.about, "Сергій і Мовець 10");
        assert_eq!((now.tasks[0].text.as_str(), now.tasks[1].text.as_str()), ("Сергій напише Олені", "Мовець 1 — мої слова"));
        assert_eq!(now.names["speaker:1"], "Сергій");
        assert_eq!(s.clone().named(&talk(&names)), s);
    }

    #[test]
    fn the_user_corrects_adds_and_deletes() {
        let mut s = Summary { about: "а".into(), tasks: vec![Point { text: "б".into(), at: vec![5.0], doubt: true, ..Default::default() }], ..Default::default() };
        let edit = |part, at, was: &str, text: &str| Edit { part, at, was: was.into(), point: Point { text: text.into(), who: "me".into(), due: " завтра ".into(), ..Default::default() } };
        let tasks = Some(Part::Tasks);
        assert!(!s.edit(&edit(tasks, Some(0), "інше", "в")) && !s.edit(&edit(tasks, Some(3), "б", "в")) && !s.edit(&edit(None, None, "в", "г")), "not what the user saw");
        assert!(s.edit(&edit(tasks, Some(0), "б", " «в» \\ ")));
        assert_eq!(s.tasks[0], Point { text: "«в» \\".into(), who: "me".into(), due: "завтра".into(), at: vec![5.0], doubt: false, edited: true });
        assert!(s.edit(&edit(tasks, None, "", "нове")) && !s.edit(&edit(tasks, None, "", " ")));
        assert!(s.tasks.len() == 2 && s.tasks[1].edited && s.tasks[1].at.is_empty());
        assert!(s.edit(&edit(tasks, Some(0), "«в» \\", "")) && s.tasks.len() == 1);
        assert!(s.edit(&edit(None, None, "а", "про все")) && s.about == "про все" && s.about_edited);
        let mut kept = Summary { tasks: vec![Point { text: "б".into(), doubt: true, ..Default::default() }], ..Default::default() };
        let mut same = edit(tasks, Some(0), "б", "б");
        (same.point.who, same.point.due) = (String::new(), String::new());
        assert!(kept.edit(&same) && !kept.tasks[0].edited && kept.tasks[0].doubt, "saved without a change is no correction");
    }

    #[test]
    fn what_is_kept_comes_back_word_for_word() {
        let odd = "Ціна «5» \"six\" C:\\нова\\тека <b class=\"x\">\u{426}</b>";
        let mut s = Summary { model: "qwen".into(), by: odd.into(), made: "2026-12-21T10:00:00Z".into(), detailed: true, of: "ab".into(), about: odd.into(), about_edited: true, names: [("me".to_string(), odd.to_string())].into(), ..Default::default() };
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
