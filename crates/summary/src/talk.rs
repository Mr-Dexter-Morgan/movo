//! The record's text as the model reads it: numbered lines with who says them.

use records::{Line, Meta, Record, Who, speaker_key, speaker_name};

#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    /// `records::speaker_key`
    pub key: String,
    pub name: String,
    pub text: String,
    pub start: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Talk {
    pub lines: Vec<Said>,
}

impl Talk {
    pub fn of(rec: &Record) -> Talk {
        Talk::from(&rec.meta, &records::text(rec).1)
    }

    pub fn from(meta: &Meta, lines: &[Line]) -> Talk {
        let mut names: Vec<(Who, String)> = vec![];
        for w in records::heard(lines) {
            // one line per phrase, and the model tells two people of one name apart
            let name = speaker_name(meta, w).split_whitespace().collect::<Vec<_>>().join(" ").replace(':', " ");
            let taken = names.iter().filter(|(_, n)| *n == name || n.starts_with(&format!("{name} ("))).count();
            names.push((w, if taken == 0 { name } else { format!("{name} ({})", taken + 1) }));
        }
        let name = |w: Who| names.iter().find(|n| n.0 == w).map(|n| n.1.clone()).unwrap_or_default();
        Talk {
            lines: lines.iter().map(|l| Said { key: speaker_key(l.who), name: name(l.who), text: l.text.split_whitespace().collect::<Vec<_>>().join(" "), start: l.start }).collect(),
        }
    }

    /// The same talk with «Мовець 1» in place of every name the user gave; names said aloud stay in the words.
    pub fn hidden(&self) -> Talk {
        let number = |key: &str| key.strip_prefix("speaker:").and_then(|n| n.parse::<u32>().ok());
        let next = self.lines.iter().filter_map(|l| number(&l.key)).max().unwrap_or(0) + 1;
        let name = |l: &Said| match (l.key.as_str(), number(&l.key)) {
            ("me", _) => records::who(Who::Me),
            (_, Some(n)) => records::who(Who::Speaker(n)),
            _ if l.name == records::who(Who::Them) => l.name.clone(),
            _ => records::who(Who::Speaker(next)),
        };
        Talk { lines: self.lines.iter().map(|l| Said { name: name(l), ..l.clone() }).collect() }
    }

    /// Lines `from..to` (from 0), numbered from 1 as in the whole talk.
    pub(crate) fn numbered(&self, from: usize, to: usize) -> String {
        let to = to.min(self.lines.len());
        (from..to).map(|i| format!("{}. {}: {}", i + 1, self.lines[i].name, self.lines[i].text)).collect::<Vec<_>>().join("\n")
    }

    pub(crate) fn names(&self) -> Vec<&str> {
        let mut out: Vec<&str> = vec![];
        for l in &self.lines {
            if !out.contains(&l.name.as_str()) {
                out.push(&l.name);
            }
        }
        out
    }

    pub(crate) fn key_of(&self, name: &str) -> String {
        self.lines.iter().find(|l| l.name == name).map(|l| l.key.clone()).unwrap_or_default()
    }

    pub(crate) fn name_of(&self, key: &str) -> Option<&str> {
        self.lines.iter().find(|l| l.key == key).map(|l| l.name.as_str())
    }

    /// The language to write in, as the model is told.
    pub(crate) fn language(&self) -> &'static str {
        let of = |f: fn(char) -> bool| self.lines.iter().filter(|l| l.text.to_lowercase().contains(f)).count();
        if of(|c| "іїєґ".contains(c)) * 10 > self.lines.len() {
            "Ukrainian"
        } else if of(|c| c.is_ascii_alphabetic()) * 2 > self.lines.len() {
            "English"
        } else {
            "the language of the talk"
        }
    }

    /// Tells one text from another: changes with the words or who says them, not with a speaker's name.
    pub fn mark(&self) -> String {
        // FNV-1a: the same in every version of the program
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        for l in &self.lines {
            for b in l.key.bytes().chain([0]).chain(l.text.bytes()).chain([0]) {
                h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        format!("{h:016x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(who: Who, text: &str) -> Line {
        Line { start: 0.0, end: None, who, text: text.into() }
    }

    fn meta(names: &[(&str, &str)]) -> Meta {
        let dir = std::env::temp_dir().join(format!("movo-talk-{}-{:?}", std::process::id(), std::thread::current().id()));
        let mut m = records::create(&dir, std::time::SystemTime::now()).unwrap().meta;
        std::fs::remove_dir_all(dir).unwrap();
        m.names = names.iter().map(|(k, n)| (k.to_string(), n.to_string())).collect();
        m
    }

    #[test]
    fn two_people_of_one_name_stay_two() {
        let t = Talk::from(&meta(&[("speaker:1", "Олена"), ("speaker:2", "Олена")]), &[line(Who::Speaker(1), "так"), line(Who::Speaker(2), "ні\nа може")]);
        assert_eq!(t.numbered(0, 9), "1. Олена: так\n2. Олена (2): ні а може");
        assert_eq!((t.key_of("Олена"), t.key_of("Олена (2)"), t.key_of("Хтось")), ("speaker:1".into(), "speaker:2".into(), String::new()));
    }

    #[test]
    fn hidden_names_are_nowhere_but_in_the_words() {
        let lines = [line(Who::Me, "Олено, так"), line(Who::Speaker(2), "ні"), line(Who::Them, "що?")];
        let t = Talk::from(&meta(&[("me", "Вітя"), ("speaker:2", "Олена \"Л\""), ("them", "Банк")]), &lines);
        assert_eq!(t.hidden().numbered(0, 9), "1. Я: Олено, так\n2. Мовець 2: ні\n3. Мовець 3: що?");
        assert_eq!((t.hidden().mark(), t.hidden().key_of("Мовець 3")), (t.mark(), "them".into()));
        let usual = Talk::from(&meta(&[]), &lines);
        assert_eq!(usual.hidden(), usual, "nothing to hide");
    }

    #[test]
    fn the_mark_follows_the_words_not_the_names() {
        let lines = [line(Who::Me, "так"), line(Who::Them, "ні")];
        let a = Talk::from(&meta(&[]), &lines).mark();
        assert_eq!(a, Talk::from(&meta(&[("them", "Олена")]), &lines).mark());
        assert_ne!(a, Talk::from(&meta(&[]), &[line(Who::Me, "так"), line(Who::Them, "ні!")]).mark());
        assert_ne!(a, Talk::from(&meta(&[]), &[line(Who::Them, "так"), line(Who::Them, "ні")]).mark());
    }

    #[test]
    fn the_language_is_the_talks() {
        let l = |t: &str| Talk::from(&meta(&[]), &[line(Who::Me, t)]).language();
        assert_eq!((l("Добрий вечір"), l("Hello there"), l("123")), ("Ukrainian", "English", "the language of the talk"));
    }
}
