//! Which records get a summary by themselves, and how summaries are made: `summaries.json` beside the records. Rules of
//! their own, apart from what agents may open.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use records::{Book, Meta, write_atomic};
use serde_json::{Value, json};

pub const RULES: &str = "summaries.json";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// long talks topic by topic, each point checked
    pub detailed: bool,
    /// the records of these categories
    pub categories: BTreeSet<u32>,
    /// a person's own answer; without one, that of their categories
    pub people: BTreeMap<u32, bool>,
}

impl Rules {
    /// A file that cannot be read is an error: a «no» in it must not be lost.
    pub fn load(root: &Path) -> Result<Rules, String> {
        let path = root.join(RULES);
        match std::fs::read_to_string(&path) {
            Ok(t) => Rules::from_json(&t).ok_or_else(|| format!("{}: {}", path.display(), texts::tr("файл пошкоджено"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Rules::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn change(root: &Path, change: impl FnOnce(&mut Rules)) -> Result<(), String> {
        let mut r = Rules::load(root)?;
        change(&mut r);
        std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
        write_atomic(&root.join(RULES), r.to_json().as_bytes())
    }

    fn to_json(&self) -> String {
        let people: BTreeMap<String, bool> = self.people.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        serde_json::to_string_pretty(&json!({ "version": 1, "detailed": self.detailed, "categories": self.categories, "people": people })).unwrap_or_default() + "\n"
    }

    fn from_json(text: &str) -> Option<Rules> {
        let v: Value = serde_json::from_str(text).ok()?;
        if v["version"].as_u64() != Some(1) {
            return None;
        }
        Some(Rules {
            detailed: v["detailed"].as_bool()?,
            categories: v["categories"].as_array()?.iter().map(|c| c.as_u64().and_then(|n| n.try_into().ok())).collect::<Option<_>>()?,
            people: v["people"].as_object()?.iter().map(|(k, v)| Some((k.parse().ok()?, v.as_bool()?))).collect::<Option<_>>()?,
        })
    }

    /// Whether a record gets its summary by itself: anybody's own «no» stops it, else one «yes» is enough, a person's, or
    /// that of a category of the record or of its people.
    pub fn wants(&self, book: &Book, meta: &Meta) -> bool {
        let people = book.people_of(meta);
        let own = |id: &u32| self.people.get(id).copied();
        if people.iter().any(|p| own(&p.id) == Some(false)) {
            return false;
        }
        people.iter().any(|p| own(&p.id) == Some(true) || p.categories.iter().any(|c| self.categories.contains(c)))
            || book.categories_of(meta).iter().any(|c| self.categories.contains(c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every answer of two people and two categories, and of the record's own category, against the rule in words.
    #[test]
    fn every_case() {
        let dir = std::env::temp_dir().join(format!("movo-rules-{}", std::process::id()));
        let mut book = Book::default();
        let (a, b) = (book.add_person("Олена").unwrap(), book.add_person("Мама").unwrap());
        book.put(a, 1, true);
        book.put(b, 2, true);
        let mut meta = records::create(&dir, std::time::SystemTime::now()).unwrap().meta;
        std::fs::remove_dir_all(&dir).unwrap();
        let mut seen = 0;
        for there in 0..4 {
            meta.people = [("speaker:1", a), ("speaker:2", b)].iter().enumerate().filter(|(i, _)| there >> i & 1 == 1).map(|(_, (k, p))| (k.to_string(), *p)).collect();
            for own in [None, Some(vec![]), Some(vec![1]), Some(vec![2])] {
                meta.categories = own.clone();
                for says in 0..9 {
                    for cats in 0..4 {
                        let answer = |n: i32| [None, Some(true), Some(false)][n as usize];
                        let says = [(a, answer(says % 3)), (b, answer(says / 3))];
                        let on = |c: u32| cats >> (c - 1) & 1 == 1;
                        let r = Rules {
                            detailed: false,
                            categories: [1, 2].into_iter().filter(|c| on(*c)).collect(),
                            people: says.iter().filter_map(|(p, s)| Some((*p, (*s)?))).collect(),
                        };
                        let in_it: Vec<(u32, Option<bool>)> = says.iter().enumerate().filter(|(i, _)| there >> i & 1 == 1).map(|(_, s)| *s).collect();
                        let no = in_it.iter().any(|s| s.1 == Some(false));
                        let person = in_it.iter().any(|s| s.1 == Some(true) || on(if s.0 == a { 1 } else { 2 }));
                        let record = own.iter().flatten().any(|c| on(*c));
                        assert_eq!(r.wants(&book, &meta), !no && (person || record), "{there} {own:?} {r:?}");
                        seen += 1;
                    }
                }
            }
        }
        assert_eq!(seen, 4 * 4 * 9 * 4);
        assert!(!Rules::default().wants(&book, &meta), "off until the user says so");
    }

    #[test]
    fn rules_are_kept_and_a_broken_file_is_never_written_over() {
        let dir = std::env::temp_dir().join(format!("movo-rules-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Rules::load(&dir), Ok(Rules::default()));
        Rules::change(&dir, |r| {
            r.detailed = true;
            r.categories.insert(2);
            r.people.insert(7, false);
        })
        .unwrap();
        assert_eq!(Rules::load(&dir), Ok(Rules { detailed: true, categories: [2].into(), people: [(7, false)].into() }));
        for broken in ["", "{}", r#"{"version":1,"detailed":true,"categories":["2"],"people":{}}"#] {
            std::fs::write(dir.join(RULES), broken).unwrap();
            assert!(Rules::load(&dir).is_err() && Rules::change(&dir, |r| r.detailed = false).is_err());
            assert_eq!(std::fs::read_to_string(dir.join(RULES)).unwrap(), broken);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
