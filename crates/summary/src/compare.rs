//! A summary made again: it waits beside the one the record has until the user chooses, point by point. What the user
//! wrote or corrected stays unless they pick the new one.

use std::collections::BTreeSet;

use records::Record;

use crate::{Part, Point, Summary, Talk};

pub const NEW: &str = "summary-new.json";

/// A point of the old summary and what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// none: what the talk was about
    pub part: Option<Part>,
    pub old: Option<Point>,
    pub new: Option<Point>,
}

impl Change {
    /// Both say the same, wherever in the talk they lead to.
    pub fn same(&self) -> bool {
        match (&self.old, &self.new) {
            (Some(a), Some(b)) => says(a) == says(b),
            _ => false,
        }
    }

    /// The old one is picked until the user says otherwise.
    pub fn keeps_old(&self) -> bool {
        self.old.as_ref().is_some_and(|p| p.edited)
    }

    fn picked(&self, old: bool) -> Option<Point> {
        if self.same() {
            // the lines of the new one are those of the text there is now
            let (old, new) = (self.old.as_ref()?, self.new.as_ref()?);
            let edited = old.edited;
            return Some(Point { edited, doubt: new.doubt && !edited, ..new.clone() });
        }
        if old { self.old.clone() } else { self.new.clone() }
    }
}

fn says(p: &Point) -> (&str, &str, &str) {
    (p.text.trim(), &p.who, p.due.trim())
}

fn words(s: &str) -> BTreeSet<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 2).map(str::to_string).collect()
}

/// How much two points are about the same thing; none: they are not.
pub(crate) fn alike(a: &Point, b: &Point) -> Option<f64> {
    let (x, y) = (words(&a.text), words(&b.text));
    let shared = 2.0 * x.intersection(&y).count() as f64 / (x.len() + y.len()).max(1) as f64;
    let near = a.at.iter().any(|s| b.at.contains(s));
    if a.text.trim() == b.text.trim() {
        return Some(3.0);
    }
    (shared >= 0.5 || near && shared >= 0.15).then_some(shared + f64::from(u8::from(near)))
}

/// Every point of both, in the order of the new one; an old one gone stands after the one it stood after.
pub fn changes(old: &Summary, new: &Summary) -> Vec<Change> {
    let about = |s: &Summary| Some(Point { text: s.about.clone(), edited: s.about_edited, ..Default::default() }).filter(|p| !p.text.is_empty());
    let mut out = vec![];
    if !old.about.is_empty() || !new.about.is_empty() {
        out.push(Change { part: None, old: about(old), new: about(new) });
    }
    for part in Part::ALL {
        let (a, b) = (old.part(part), new.part(part));
        let mut pairs: Vec<(f64, usize, usize)> = vec![];
        for (i, x) in a.iter().enumerate() {
            pairs.extend(b.iter().enumerate().filter_map(|(j, y)| Some((alike(x, y)?, i, j))));
        }
        pairs.sort_by(|x, y| y.0.total_cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));
        let (mut of_old, mut of_new) = (vec![None; a.len()], vec![None; b.len()]);
        for (_, i, j) in pairs {
            if of_old[i].is_none() && of_new[j].is_none() {
                (of_old[i], of_new[j]) = (Some(j), Some(i));
            }
        }
        let gone_after = |i: Option<usize>| {
            let from = i.map_or(0, |i| i + 1);
            (from..a.len()).take_while(|k| of_old[*k].is_none()).map(|k| Change { part: Some(part), old: Some(a[k].clone()), new: None }).collect::<Vec<_>>()
        };
        out.extend(gone_after(None));
        for (j, y) in b.iter().enumerate() {
            out.push(Change { part: Some(part), old: of_new[j].map(|i| a[i].clone()), new: Some(y.clone()) });
            if let Some(i) = of_new[j] {
                out.extend(gone_after(Some(i)));
            }
        }
    }
    out
}

/// The new summary with the old points picked (`old[n]` for `changes[n]`).
pub fn merged(new: &Summary, changes: &[Change], old: impl Fn(usize) -> bool) -> Summary {
    let mut out = Summary { about: String::new(), about_edited: false, decisions: vec![], tasks: vec![], questions: vec![], ..new.clone() };
    for (n, c) in changes.iter().enumerate() {
        let Some(p) = c.picked(old(n)) else { continue };
        match c.part {
            None => (out.about, out.about_edited) = (p.text, p.edited),
            Some(part) => out.part_mut(part).push(p),
        }
    }
    out
}

/// The summary waiting for the user's choice, with the names of now; one that cannot be read is no loss, it can be made
/// again.
pub fn waiting(rec: &Record, talk: &Talk) -> Option<Summary> {
    Summary::read(&rec.dir.join(NEW)).ok().flatten().map(|s| s.named(talk))
}

pub fn drop_new(rec: &Record) -> Result<(), String> {
    let path = rec.dir.join(NEW);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// What became of a summary just made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// the record's own now
    First,
    /// it says what the one before said
    Same,
    /// beside that one, until the user chooses
    Waits,
}

pub fn keep(rec: &Record, talk: &Talk, new: &Summary) -> Result<Kept, String> {
    let Some(old) = Summary::load(rec)? else {
        new.save(rec)?;
        drop_new(rec)?;
        return Ok(Kept::First);
    };
    let old = old.named(talk);
    // made with hidden names, it says «Мовець 1» where the old one has a name
    let new = &new.clone().named(talk);
    let changes = changes(&old, new);
    if changes.iter().all(Change::same) {
        merged(new, &changes, |_| false).save(rec)?;
        drop_new(rec)?;
        return Ok(Kept::Same);
    }
    new.save_as(&rec.dir.join(NEW))?;
    Ok(Kept::Waits)
}

/// What the user chose of the two.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Old,
    New,
    /// for each of `changes`, whether the old one stays
    Some(Vec<bool>),
}

pub fn choose(rec: &Record, talk: &Talk, choice: &Choice) -> Result<(), String> {
    let (Some(old), Some(new)) = (Summary::load(rec)?.map(|s| s.named(talk)), waiting(rec, talk)) else { return Ok(()) };
    match choice {
        // compared with one of the text there is now: it is not out of date any more
        Choice::Old => Summary { of: new.of, ..old }.save(rec)?,
        Choice::New => new.save(rec)?,
        Choice::Some(picks) => {
            let changes = changes(&old, &new);
            if picks.len() != changes.len() {
                return Err("the summary changed meanwhile".into());
            }
            merged(&new, &changes, |n| picks[n]).save(rec)?;
        }
    }
    drop_new(rec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(text: &str, at: &[f64]) -> Point {
        Point { text: text.into(), at: at.to_vec(), ..Default::default() }
    }

    fn mine(text: &str, at: &[f64]) -> Point {
        Point { edited: true, ..point(text, at) }
    }

    fn texts(s: &Summary) -> Vec<&str> {
        s.tasks.iter().map(|p| p.text.as_str()).collect()
    }

    fn two() -> (Summary, Summary) {
        let old = Summary {
            about: "Про випуск".into(),
            of: "1".into(),
            tasks: vec![point("Написати тексти сторінки", &[20.0]), mine("Зробити знімки екрана", &[30.0]), mine("Моє власне \\ «завдання»", &[]), point("Купити каву", &[90.0])],
            ..Default::default()
        };
        let new = Summary {
            about: "Про випуск".into(),
            of: "2".into(),
            tasks: vec![point("Зробити нові знімки", &[30.0]), point("Написати тексти сторінки", &[21.0]), point("Перекласти сторінку", &[50.0])],
            ..Default::default()
        };
        (old, new)
    }

    #[test]
    fn points_are_paired_and_none_is_lost() {
        let (old, new) = two();
        let c = changes(&old, &new);
        let shown: Vec<(Option<&str>, Option<&str>)> = c.iter().map(|c| (c.old.as_ref().map(|p| p.text.as_str()), c.new.as_ref().map(|p| p.text.as_str()))).collect();
        assert_eq!(shown, [
            (Some("Про випуск"), Some("Про випуск")),
            (Some("Зробити знімки екрана"), Some("Зробити нові знімки")),
            (Some("Моє власне \\ «завдання»"), None),
            (Some("Купити каву"), None),
            (Some("Написати тексти сторінки"), Some("Написати тексти сторінки")),
            (None, Some("Перекласти сторінку")),
        ]);
        assert_eq!(c.iter().map(Change::same).collect::<Vec<_>>(), [true, false, false, false, true, false]);
        assert_eq!(c.iter().map(Change::keeps_old).collect::<Vec<_>>(), [false, true, true, false, false, false]);
        let m = merged(&new, &c, |n| c[n].keeps_old());
        assert_eq!(texts(&m), ["Зробити знімки екрана", "Моє власне \\ «завдання»", "Написати тексти сторінки", "Перекласти сторінку"], "the user's words stay by themselves");
        assert_eq!((m.of.as_str(), m.tasks[2].at.as_slice()), ("2", [21.0].as_slice()), "a point that says the same leads to where it is now");
        assert_eq!(texts(&merged(&new, &c, |_| false)), texts(&new));
        assert_eq!(merged(&new, &c, |_| true).tasks.len(), old.tasks.len());
    }

    #[test]
    fn a_task_given_to_another_is_a_change() {
        let a = Change { part: Some(Part::Tasks), old: Some(Point { who: "me".into(), ..point("x", &[]) }), new: Some(point("x", &[])) };
        assert!(!a.same());
    }

    fn record(name: &str) -> (std::path::PathBuf, Record) {
        let d = std::env::temp_dir().join(format!("movo-summary-compare-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let r = records::create(&d, std::time::SystemTime::now()).unwrap();
        (d, r)
    }

    #[test]
    fn the_new_one_waits_until_it_is_chosen() {
        let (d, rec) = record("waits");
        let t = Talk::of(&rec);
        let (old, new) = two();
        assert_eq!(keep(&rec, &t, &old), Ok(Kept::First), "the first one is the record's at once");
        assert_eq!(keep(&rec, &t, &new), Ok(Kept::Waits));
        assert_eq!((Summary::load(&rec).unwrap().as_ref(), waiting(&rec, &t).as_ref()), (Some(&old), Some(&new)));
        assert!(choose(&rec, &t, &Choice::Some(vec![true])).is_err(), "picks of another comparison");
        assert_eq!(waiting(&rec, &t).as_ref(), Some(&new));
        choose(&rec, &t, &Choice::Old).unwrap();
        assert_eq!(Summary::load(&rec).unwrap(), Some(Summary { of: "2".into(), ..old.clone() }));
        assert_eq!(waiting(&rec, &t), None);
        keep(&rec, &t, &new).unwrap();
        let picks = changes(&old, &new).iter().map(Change::keeps_old).collect();
        choose(&rec, &t, &Choice::Some(picks)).unwrap();
        assert_eq!(texts(&Summary::load(&rec).unwrap().unwrap()).len(), 4);
        old.save(&rec).unwrap();
        keep(&rec, &t, &new).unwrap();
        choose(&rec, &t, &Choice::New).unwrap();
        assert_eq!(Summary::load(&rec).unwrap(), Some(new));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_same_again_needs_no_choice_and_keeps_what_is_the_users() {
        let (d, rec) = record("same");
        let t = Talk::of(&rec);
        let old = Summary { of: "1".into(), about: "а".into(), about_edited: true, tasks: vec![mine("б", &[1.0])], ..Default::default() };
        old.save(&rec).unwrap();
        let new = Summary { of: "2".into(), about: "а".into(), tasks: vec![point("б", &[2.0])], ..Default::default() };
        assert_eq!(keep(&rec, &t, &new), Ok(Kept::Same));
        let s = Summary::load(&rec).unwrap().unwrap();
        assert!(s.of == "2" && s.about_edited && s.tasks == [mine("б", &[2.0])] && waiting(&rec, &t).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
