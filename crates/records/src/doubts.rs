//! Words of a record its model was not sure of: kept in `doubts.json` beside the text, asked about, corrected in the text.
//! Whether a word is corrected is read from the text itself, so a file left behind by a crash, an edit by hand or an
//! older Movo never says what the text does not.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use texts::{fold, tr};

use crate::folder::{Meta, Record, State, write_atomic};
use crate::markdown::{Line, Who};
use crate::whole::Word;

const FILE: &str = "doubts.json";
/// Under it a word is doubtful, and a word beside a doubtful one joins it («вер цель»).
const UNSURE: f32 = 0.5;
const NEARLY: f32 = 0.7;
/// Heard at least this surely, a word is known to the model.
const SURE: f32 = 0.8;
const ALIKE: f64 = 0.75;
/// The longest answer taken, characters.
pub const MAX_WRITE: usize = 80;

#[derive(Clone, Debug, PartialEq)]
pub struct Doubt {
    pub mine: bool,
    pub at_ms: u64,
    pub heard: String,
    pub sure: f32,
    /// the model hears the same word surely elsewhere in this record
    pub common: bool,
    /// the user's answer
    pub write: Option<String>,
    /// the user said to leave it
    pub left: bool,
    /// where it was last seen in its line, bytes
    near: Option<usize>,
}

impl Doubt {
    pub fn key(&self) -> String {
        format!("{}:{}:{}", if self.mine { "me" } else { "them" }, self.at_ms, self.heard)
    }

    fn json(&self) -> serde_json::Value {
        let mut v = serde_json::json!({ "side": if self.mine { "me" } else { "them" }, "at_ms": self.at_ms, "heard": self.heard, "sure": (f64::from(self.sure) * 1000.0).round() / 1000.0 });
        if self.common {
            v["common"] = true.into();
        }
        if let Some(w) = &self.write {
            v["write"] = w.as_str().into();
        }
        if self.left {
            v["left"] = true.into();
        }
        if let Some(n) = self.near {
            v["near"] = n.into();
        }
        v
    }

    fn from(v: &serde_json::Value) -> Option<Doubt> {
        Some(Doubt {
            mine: match v["side"].as_str()? {
                "me" => true,
                "them" => false,
                _ => return None,
            },
            at_ms: v["at_ms"].as_u64()?,
            heard: v["heard"].as_str().filter(|h| !h.is_empty())?.to_string(),
            sure: v["sure"].as_f64()? as f32,
            common: v["common"].as_bool().unwrap_or(false),
            write: v["write"].as_str().filter(|w| !w.is_empty()).map(str::to_string),
            left: v["left"].as_bool().unwrap_or(false),
            near: v["near"].as_u64().and_then(|n| usize::try_from(n).ok()),
        })
    }
}

pub(crate) fn to_json(list: &[Doubt]) -> serde_json::Value {
    list.iter().map(Doubt::json).collect()
}

/// Entries that cannot be read are left out.
pub(crate) fn from_json(v: &serde_json::Value) -> Vec<Doubt> {
    v.as_array().map(|a| a.iter().filter_map(Doubt::from).collect()).unwrap_or_default()
}

/// Those of the record's text; none when it has no file or one that cannot be read.
pub fn load(rec: &Record) -> Vec<Doubt> {
    let read = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(rec.dir.join(FILE)).ok()?).ok();
    read().filter(|v| v["version"] == 1).map(|v| from_json(&v["words"])).unwrap_or_default()
}

fn save(rec: &Record, list: &[Doubt]) -> Result<(), String> {
    let p = rec.dir.join(FILE);
    if list.is_empty() {
        return match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", p.display())),
            _ => Ok(()),
        };
    }
    let v = serde_json::json!({ "version": 1, "words": to_json(list) });
    write_atomic(&p, v.to_string().as_bytes())
}

fn bare(w: &Word) -> &str {
    w.text.trim_matches(|c: char| !c.is_alphanumeric())
}

/// How the words of a record were heard, by `fold`.
#[derive(Default)]
struct Heard {
    known: HashSet<String>,
    unsure: HashSet<String>,
    times: HashMap<String, usize>,
}

/// The doubtful words of both sides, each side in order of time.
pub(crate) fn find(mine: &[Word], theirs: &[Word]) -> Vec<Doubt> {
    let mut h = Heard::default();
    for (w, b) in mine.iter().chain(theirs).map(|w| (w, fold(bare(w)))).filter(|x| !x.1.is_empty()) {
        *h.times.entry(b.clone()).or_default() += 1;
        if w.sure >= SURE {
            h.known.insert(b);
        } else if w.sure < UNSURE {
            h.unsure.insert(b);
        }
    }
    let mut out = of_side(mine, true, &h);
    out.extend(of_side(theirs, false, &h));
    out
}

fn of_side(said: &[Word], mine: bool, h: &Heard) -> Vec<Doubt> {
    const PAUSE_S: f64 = 1.0;
    const LONGEST: usize = 3;
    let bare: Vec<&str> = said.iter().map(bare).collect();
    // nothing between word i and the next one but a space
    let joined = |i: usize| said[i].text.ends_with(char::is_alphanumeric) && said[i + 1].text.starts_with(char::is_alphanumeric) && said[i + 1].at - said[i].at <= PAUSE_S;
    let seed = |i: usize| !bare[i].is_empty() && said[i].sure < UNSURE;
    // beside a doubtful word: a piece of it, unless it is said elsewhere too and so is a word of its own
    let piece = |i: usize| !bare[i].is_empty() && said[i].sure < NEARLY && h.times.get(&fold(bare[i])) == Some(&1);
    let mut spans: Vec<Range<usize>> = vec![];
    let mut i = 0;
    while i < said.len() {
        if !seed(i) {
            i += 1;
            continue;
        }
        let from = if i > 0 && spans.last().is_none_or(|s| s.end < i) && piece(i - 1) && piece(i) && joined(i - 1) { i - 1 } else { i };
        let mut to = i + 1;
        while to < said.len() && piece(to) && piece(to - 1) && joined(to - 1) && (seed(to) || seed(to - 1)) {
            to += 1;
        }
        if to - from <= LONGEST {
            spans.push(from..to);
        } else {
            spans.extend((from..to).filter(|&k| seed(k)).map(|k| k..k + 1));
        }
        i = to;
    }
    // the same word said again and heard a little better
    let taken: HashSet<usize> = spans.iter().cloned().flatten().collect();
    spans.extend((0..said.len()).filter(|k| !taken.contains(k) && !bare[*k].is_empty() && said[*k].sure < SURE && h.unsure.contains(&fold(bare[*k]))).map(|k| k..k + 1));
    spans.sort_by_key(|s| s.start);
    spans
        .into_iter()
        .map(|s| Doubt {
            mine,
            at_ms: (said[s.start].at.max(0.0) * 1000.0) as u64,
            heard: if s.len() == 1 { bare[s.start].to_string() } else { s.clone().map(|k| bare[k]).collect::<Vec<_>>().join(" ") },
            sure: s.clone().map(|k| said[k].sure).fold(1.0, f32::min),
            common: s.clone().all(|k| h.known.contains(&fold(bare[k]))),
            write: None,
            left: false,
            near: None,
        })
        .collect()
}

/// Where a doubt is in the lines.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    line: usize,
    range: Range<usize>,
    /// the corrected word is there
    fixed: bool,
}

/// `form` in `text` as whole words.
fn occurrences<'a>(text: &'a str, form: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.match_indices(form).map(|(i, m)| i..i + m.len()).filter(move |r| {
        let cut = |i: usize| letter(text[..i].chars().next_back()) && letter(text[i..].chars().next());
        !cut(r.start) && !cut(r.end)
    })
}

/// The place of each doubt: in the nearest line of its side that has the word, at the occurrence nearest to where it is
/// expected; one occurrence is one doubt's.
fn places(lines: &[Line], doubts: &[Doubt]) -> Vec<Option<Place>> {
    const FAR_S: f64 = 5.0;
    let mut used: HashMap<usize, Vec<Range<usize>>> = HashMap::new();
    let mut out = vec![];
    for d in doubts {
        let at = d.at_ms as f64 / 1000.0;
        let far = |l: &Line| (l.start - at).max(at - l.end.unwrap_or(l.start)).max(0.0);
        let mut near: Vec<usize> = (0..lines.len()).filter(|&i| (lines[i].who == Who::Me) == d.mine && far(&lines[i]) <= FAR_S).collect();
        near.sort_by(|&a, &b| far(&lines[a]).total_cmp(&far(&lines[b])));
        let seek = |form: &str, fixed: bool| {
            near.iter().find_map(|&i| {
                let l = &lines[i];
                let long = l.end.map_or(0.0, |e| e - l.start).max(0.001);
                let expected = d.near.unwrap_or_else(|| ((at - l.start) / long).clamp(0.0, 1.0).mul_add(l.text.len() as f64, 0.0) as usize);
                let taken = |r: &Range<usize>| used.get(&i).is_some_and(|u| u.iter().any(|u| u.start < r.end && r.start < u.end));
                let range = occurrences(&l.text, form).filter(|r| !taken(r)).min_by_key(|r| r.start.abs_diff(expected))?;
                Some(Place { line: i, range, fixed })
            })
        };
        let place = d.write.as_deref().and_then(|w| seek(w, true)).or_else(|| seek(&d.heard, false));
        if let Some(p) = &place {
            used.entry(p.line).or_default().push(p.range.clone());
        }
        out.push(place);
    }
    out
}

/// The doubts of a new text: what its pass found (`new`) and what the user said of the text before (`old`): a corrected
/// word that is in the new text too stays corrected, a word to be left is left.
fn settle(lines: &[Line], new: Vec<Doubt>, old: Vec<Doubt>) -> Vec<Doubt> {
    let left: HashSet<String> = old.iter().filter(|d| d.left).map(|d| fold(&d.heard)).collect();
    let mut all: Vec<Doubt> = old.into_iter().filter(|d| d.write.is_some()).map(|d| Doubt { near: None, ..d }).collect();
    let fixed = places(lines, &all);
    let mut keep = fixed.iter().map(|p| p.as_ref().is_some_and(|p| p.fixed));
    all.retain(|_| keep.next().unwrap_or(false));
    all.extend(new.into_iter().map(|d| Doubt { left: left.contains(&fold(&d.heard)), ..d }));
    let at = places(lines, &all);
    let mut out: Vec<Doubt> = all.into_iter().zip(at).filter_map(|(d, p)| Some(Doubt { near: Some(p?.range.start), ..d })).collect();
    out.sort_by_key(|d| d.at_ms);
    out
}

/// Written before the text it belongs to: until then no question finds its word.
pub(crate) fn replace(rec: &Record, lines: &[Line], new: Vec<Doubt>) -> Result<(), String> {
    save(rec, &settle(lines, new, load(rec)))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// these doubts are written as `write` in the record
    Write { keys: Vec<String>, write: String },
    /// they are right as they are, or not worth a question
    Leave(Vec<String>),
    /// a corrected word as it was heard
    Back(String),
}

/// An answer as it is written: one line, no more than `MAX_WRITE` characters.
pub fn tidy(write: &str) -> String {
    let s = write.split_whitespace().collect::<Vec<_>>().join(" ");
    s.chars().filter(|c| !c.is_control()).take(MAX_WRITE).collect::<String>().trim().to_string()
}

/// Does as the user said, on the files as they are now; how many places of the text changed.
pub fn answer(rec: &Record, answer: &Answer) -> Result<usize, String> {
    rec.alone(|meta: &Meta| {
        if matches!(meta.state, State::Recording | State::Processing) {
            return Err(tr("Запис ще обробляється").to_string());
        }
        if crate::compare::is_waiting(rec) {
            return Err(tr("Спершу виберіть, який текст запису лишити").to_string());
        }
        let path = rec.dir.join("record.md");
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut doubts = load(rec);
        let edited = apply(&text, &mut doubts, answer)?;
        save(rec, &doubts)?;
        match edited {
            Some((text, n)) => write_atomic(&path, text.as_bytes()).map(|()| n),
            None => Ok(0),
        }
    })?
}

/// The text with the answer in it and the number of places changed; none when nothing in it changes.
fn apply(text: &str, doubts: &mut [Doubt], answer: &Answer) -> Result<Option<(String, usize)>, String> {
    let lines: Vec<(Line, usize)> = crate::view::placed(text).1;
    let (only, starts): (Vec<Line>, Vec<usize>) = lines.into_iter().unzip();
    let at = places(&only, doubts);
    let mut edits: Vec<(usize, Range<usize>, String)> = vec![];
    let keys = match answer {
        Answer::Write { keys, .. } | Answer::Leave(keys) => &keys[..],
        Answer::Back(key) => std::slice::from_ref(key),
    };
    for (d, p) in doubts.iter_mut().zip(&at) {
        let Some(p) = p.as_ref().filter(|_| keys.contains(&d.key())) else { continue };
        let put = match answer {
            Answer::Write { write, .. } => {
                let write = tidy(write);
                if write.is_empty() {
                    return Err(tr("Напишіть, як правильно").to_string());
                }
                (d.write, d.left) = if write == d.heard { (None, true) } else { (Some(write.clone()), false) };
                write
            }
            Answer::Leave(_) => {
                d.left = true;
                continue;
            }
            Answer::Back(_) => {
                (d.write, d.left) = (None, true);
                d.heard.clone()
            }
        };
        if only[p.line].text[p.range.clone()] != put {
            edits.push((p.line, p.range.clone(), put));
        }
    }
    for (d, p) in doubts.iter_mut().zip(&at) {
        if let Some(p) = p {
            let before = edits.iter().filter(|e| e.0 == p.line && e.1.start < p.range.start);
            d.near = Some(before.fold(p.range.start, |n, e| n + e.2.len() - e.1.len()));
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    edits.sort_by_key(|e| std::cmp::Reverse(starts[e.0] + e.1.start));
    let mut out = text.to_string();
    for (line, range, put) in &edits {
        out.replace_range(starts[*line] + range.start..starts[*line] + range.end, put);
    }
    Ok(Some((out, edits.len())))
}

/// A doubtful or corrected word as the page marks it.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub key: String,
    pub line: usize,
    /// bytes of the line's text
    pub range: Range<usize>,
    pub heard: String,
    /// seconds
    pub at: f64,
    /// its question in `Shown::groups`; none: corrected
    pub group: Option<usize>,
}

/// Doubtful words that sound alike: one question.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// (what was heard, the keys of its places, whether it is an everyday word: corrected here only)
    pub forms: Vec<(String, Vec<String>, bool)>,
    /// seconds of the first of them
    pub at: f64,
    /// the user's word it sounds like
    pub known: Option<String>,
}

impl Group {
    fn count(&self) -> usize {
        self.forms.iter().map(|f| f.1.len()).sum()
    }

    /// Asked about above the text: a word like one of the user's, or one met again and again. The others are asked
    /// about only when their word is clicked: most of them are right.
    pub fn asked(&self) -> bool {
        let word = |f: &(String, Vec<String>, bool)| !f.2 && f.0.chars().filter(|c| c.is_alphabetic()).count() >= 3;
        self.known.is_some() || (self.count() > 1 && self.forms.iter().any(word))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    /// in the order they are asked
    pub groups: Vec<Group>,
    pub marks: Vec<Mark>,
}

/// What of `doubts` the page shows; `known`: the words the user has already said how to write.
pub fn shown(lines: &[Line], doubts: &[Doubt], known: &[String]) -> Shown {
    let mut groups: Vec<Group> = vec![];
    let mut marks: Vec<Mark> = vec![];
    for (d, p) in doubts.iter().zip(places(lines, doubts)) {
        let Some(p) = p else { continue };
        let at = d.at_ms as f64 / 1000.0;
        let mark = |group| Mark { key: d.key(), line: p.line, range: p.range.clone(), heard: d.heard.clone(), at, group };
        if p.fixed {
            marks.push(mark(None));
            continue;
        }
        if d.left || known.iter().any(|k| fold(k) == fold(&d.heard)) {
            continue;
        }
        let i = groups.iter().position(|g| g.forms.iter().any(|f| fold(&f.0) == fold(&d.heard) || alike(&f.0, &d.heard) >= ALIKE)).unwrap_or_else(|| {
            groups.push(Group { forms: vec![], at, known: None });
            groups.len() - 1
        });
        let g = &mut groups[i];
        match g.forms.iter_mut().find(|f| fold(&f.0) == fold(&d.heard)) {
            Some(f) => f.1.push(d.key()),
            None => g.forms.push((d.heard.clone(), vec![d.key()], d.common)),
        }
        marks.push(mark(Some(i)));
    }
    for g in &mut groups {
        let like = |k: &String| g.forms.iter().map(|f| alike(&f.0, k)).fold(0.0, f64::max);
        g.known = known.iter().map(|k| (like(k), k)).filter(|x| x.0 >= ALIKE).max_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1.clone());
    }
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by_key(|&i| (!groups[i].asked(), groups[i].known.is_none(), std::cmp::Reverse(groups[i].count())));
    for m in &mut marks {
        m.group = m.group.and_then(|g| order.iter().position(|&o| o == g));
    }
    marks.sort_by_key(|m| (m.line, m.range.start));
    Shown { groups: order.iter().map(|&i| groups[i].clone()).collect(), marks }
}

/// How a word sounds, roughly: Latin letters as Cyrillic ones, vowels that are easily mixed up as one.
fn sound(word: &str) -> Vec<char> {
    const PAIRS: [(&str, &str); 10] = [("shch", "щ"), ("sh", "ш"), ("ch", "ч"), ("th", "т"), ("ph", "ф"), ("oo", "у"), ("ee", "и"), ("ck", "к"), ("w", "в"), ("x", "кс")];
    let mut w: String = word.to_lowercase().chars().filter(|c| c.is_alphabetic()).collect();
    for (a, b) in PAIRS {
        w = w.replace(a, b);
    }
    w.chars()
        .filter_map(|c| {
            Some(match c {
                'a' => 'а',
                'b' => 'б',
                'c' | 'k' | 'q' => 'к',
                'd' => 'д',
                'e' | 'э' | 'є' | 'ё' => 'е',
                'f' => 'ф',
                'g' | 'h' | 'ґ' => 'г',
                'i' | 'y' | 'і' | 'ї' | 'й' | 'ы' => 'и',
                'j' => 'ж',
                'l' => 'л',
                'm' => 'м',
                'n' => 'н',
                'o' => 'о',
                'p' => 'п',
                'r' => 'р',
                's' => 'с',
                't' => 'т',
                'u' => 'у',
                'v' => 'в',
                'z' => 'з',
                'ь' | 'ъ' => return None,
                c => c,
            })
        })
        .collect()
}

/// How alike two words sound, 0..=1; short ones are not compared.
fn alike(a: &str, b: &str) -> f64 {
    let (a, b) = (sound(a), sound(b));
    if a.len().min(b.len()) < 4 {
        return 0.0;
    }
    // the longest run of letters common to both, gaps allowed
    let mut row = vec![0usize; b.len() + 1];
    for x in &a {
        let mut corner = 0;
        for (j, y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = if x == y { corner + 1 } else { up.max(row[j]) };
            corner = up;
        }
    }
    2.0 * row[b.len()] as f64 / (a.len() + b.len()) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::record_markdown;

    const ODD: &str = r#"м'ята "C:\нова\u0426" «<b class='x'>» `**Я:** $1"#;

    fn w(at: f64, text: &str, sure: f32) -> Word {
        Word { at, text: text.into(), sure }
    }

    fn line(start: f64, end: f64, who: Who, text: &str) -> Line {
        Line { start, end: Some(end), who, text: text.into() }
    }

    fn doubt(mine: bool, at: f64, heard: &str) -> Doubt {
        Doubt { mine, at_ms: (at * 1000.0) as u64, heard: heard.into(), sure: 0.3, common: false, write: None, left: false, near: None }
    }

    fn heard(d: &[Doubt]) -> Vec<(&str, bool)> {
        d.iter().map(|d| (d.heard.as_str(), d.common)).collect()
    }

    fn talk() -> Vec<Line> {
        vec![
            line(0.0, 4.0, Who::Speaker(1), "Lindos, це простий Lindos."),
            line(4.0, 6.0, Who::Me, "Lindos?"),
            line(6.0, 9.0, Who::Speaker(2), "На вер цель і «Lindows»"),
            line(9.0, 9.5, Who::Me, "комп’ютер ACF"),
        ]
    }

    /// Every doubt of `talk`, in it once each.
    fn all() -> Vec<Doubt> {
        vec![doubt(false, 0.1, "Lindos"), doubt(false, 3.5, "Lindos"), doubt(true, 5.0, "Lindos"), doubt(false, 7.0, "вер цель"), doubt(false, 8.8, "Lindows"), doubt(true, 9.0, "комп’ютер"), doubt(true, 9.4, "ACF")]
    }

    fn record(name: &str) -> Record {
        let root = std::env::temp_dir().join(format!("movo-doubts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut r = crate::create(&root, std::time::SystemTime::now()).unwrap();
        r.update_meta(|m| m.state = State::Done).unwrap();
        r
    }

    fn text(r: &Record) -> String {
        std::fs::read_to_string(r.dir.join("record.md")).unwrap()
    }

    fn put(r: &Record, lines: &[Line], doubts: Vec<Doubt>) {
        replace(r, lines, doubts).unwrap();
        std::fs::write(r.dir.join("record.md"), record_markdown("T", lines)).unwrap();
    }

    fn gone(r: &Record) {
        std::fs::remove_dir_all(r.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn unsure_words_are_found_with_their_pieces_and_their_repeats() {
        let said = [
            w(0.0, "Простий", 0.9), w(0.5, "лендос,", 0.2), w(1.0, "на", 0.6), w(1.5, "вер", 0.4), w(1.8, "цель", 0.65), w(2.2, "на", 0.95),
            w(9.0, "лендос", 0.75), w(9.5, "Лендос.", 0.85), w(12.0, "ціль", 0.3), w(15.0, "—", 0.1), w(16.0, "На", 0.1),
        ];
        let d = find(&said[..6], &said[6..]);
        assert_eq!(heard(&d), [("лендос", true), ("на", true), ("вер цель", false), ("лендос", true), ("ціль", false), ("На", true)]);
        assert!(d.iter().map(|d| d.mine).eq([true, true, true, false, false, false]) && d[2].at_ms == 1500 && d[2].sure == 0.4);
        let many: Vec<Word> = (0..5).map(|i| w(f64::from(i) * 0.3, "ля", 0.1)).collect();
        assert_eq!(find(&[], &many).len(), 5, "a garbled run is not one long word");
        assert!(find(&[], &[]).is_empty());
    }

    #[test]
    fn each_answer_changes_its_places_only_and_back_gives_the_text_before() {
        let r = record("matrix");
        for write in ["лендос", "ACF Pro", "lindos", ODD, "Lindos ще Lindos"] {
            for d in all() {
                save(&r, &[]).unwrap();
                put(&r, &talk(), all());
                let before = text(&r);
                let lines = crate::view::text(&r).1;
                let marks = shown(&lines, &load(&r), &[]).marks;
                assert_eq!(marks.len(), all().len());
                let m = marks.iter().find(|m| m.key == d.key()).unwrap().clone();
                let ask = Answer::Write { keys: vec![d.key()], write: write.into() };
                assert_eq!(answer(&r, &ask), Ok(1), "{write} {}", d.key());
                let mut want = lines.clone();
                want[m.line].text.replace_range(m.range.clone(), write);
                assert_eq!(text(&r), record_markdown("T", &want), "what is marked is what changes");
                assert_eq!(crate::view::text(&r).1, want);
                let now = shown(&want, &load(&r), &[]);
                let fixed: Vec<&Mark> = now.marks.iter().filter(|m| m.group.is_none()).collect();
                assert_eq!((fixed.len(), fixed[0].key.clone(), &want[m.line].text[fixed[0].range.clone()], now.marks.len()), (1, d.key(), write, marks.len()));
                assert_eq!(answer(&r, &ask), Ok(0), "again: nothing to change");
                assert_eq!(answer(&r, &Answer::Back(d.key())), Ok(1));
                assert_eq!(text(&r), before);
                assert!(shown(&lines, &load(&r), &[]).marks.iter().all(|m| m.key != d.key()), "given back: not asked again");
            }
        }
        gone(&r);
    }

    #[test]
    fn one_answer_for_all_and_each_goes_back_on_its_own() {
        let r = record("group");
        put(&r, &talk(), all());
        let g = shown(&talk(), &load(&r), &[]).groups;
        assert_eq!(g[0].forms.iter().map(|f| (f.0.as_str(), f.1.len())).collect::<Vec<_>>(), [("Lindos", 3), ("Lindows", 1)]);
        let keys: Vec<String> = g[0].forms.iter().flat_map(|f| f.1.clone()).collect();
        assert_eq!(answer(&r, &Answer::Write { keys: keys.clone(), write: " лендос \n".into() }), Ok(4));
        let said = |r: &Record| crate::view::text(r).1.into_iter().map(|l| l.text).collect::<Vec<_>>();
        assert_eq!(said(&r)[..3], ["лендос, це простий лендос.", "лендос?", "На вер цель і «лендос»"]);
        assert_eq!(answer(&r, &Answer::Back(keys[1].clone())), Ok(1));
        assert_eq!(said(&r)[0], "лендос, це простий Lindos.");
        assert_eq!(answer(&r, &Answer::Write { keys: keys.clone(), write: "x".into() }), Ok(4), "a second answer takes the place of the first");
        assert_eq!(answer(&r, &Answer::Leave(vec![doubt(false, 7.0, "вер цель").key()])), Ok(0));
        assert_eq!(shown(&crate::view::text(&r).1, &load(&r), &[]).groups.iter().map(|g| g.forms[0].0.clone()).collect::<Vec<_>>(), ["комп’ютер", "ACF"]);
        assert!(answer(&r, &Answer::Write { keys, write: " \n".into() }).is_err());
        gone(&r);
    }

    #[test]
    fn what_the_text_says_goes_before_what_the_file_says() {
        let r = record("truth");
        put(&r, &talk(), all());
        // stopped after the first of the two files
        let mut d = load(&r);
        d[2].write = Some("лендос".into());
        save(&r, &d).unwrap();
        let open = |r: &Record| shown(&crate::view::text(r).1, &load(r), &[]).marks.iter().filter(|m| m.group.is_some()).count();
        assert_eq!(open(&r), all().len(), "asked again");
        assert_eq!(answer(&r, &Answer::Write { keys: vec![d[2].key()], write: "лендос".into() }), Ok(1));
        // edited by hand, a line taken out
        let edited = text(&r).replace("На вер цель і «Lindows»", "На Vercel").replace("`00:00:09` **Я:** комп’ютер ACF\n", "");
        std::fs::write(r.dir.join("record.md"), &edited).unwrap();
        assert_eq!(open(&r), 2);
        assert_eq!(answer(&r, &Answer::Write { keys: vec![d[4].key()], write: "лендос".into() }), Ok(0));
        assert_eq!(text(&r), edited);
        for broken in ["{ зламано", r#"{"version":2,"words":[{"side":"me","at_ms":1,"heard":"а","sure":0.1}]}"#, r#"{"version":1,"words":[5,{"side":"we"},{"side":"me","at_ms":-1,"heard":"а","sure":0.1}]}"#] {
            std::fs::write(r.dir.join(FILE), broken).unwrap();
            assert!(load(&r).is_empty());
        }
        gone(&r);
    }

    #[test]
    fn a_record_in_work_or_with_a_choice_to_make_is_not_changed() {
        let mut r = record("busy");
        put(&r, &talk(), all());
        let before = (text(&r), load(&r));
        let ask = Answer::Write { keys: vec![all()[2].key()], write: "лендос".into() };
        let stale = r.clone();
        r.update_meta(|m| m.state = State::Processing).unwrap();
        assert!(answer(&stale, &ask).is_err());
        r.update_meta(|m| m.state = State::Done).unwrap();
        let new = crate::New { markdown: record_markdown("T", &talk()[..2]), meta: r.meta.clone(), doubts: vec![doubt(true, 5.0, "Lindos")] };
        crate::compare::keep(&r, &new).unwrap();
        assert_eq!(crate::waiting(&r).unwrap().doubts, new.doubts);
        assert!(answer(&stale, &ask).is_err());
        assert_eq!((text(&r), load(&r)), before);
        gone(&r);
    }

    #[test]
    fn another_text_keeps_the_answers_it_still_has() {
        let mut r = record("again");
        put(&r, &talk(), all());
        assert_eq!(answer(&r, &Answer::Write { keys: vec![all()[0].key(), all()[2].key()], write: "лендос".into() }), Ok(2));
        assert_eq!(answer(&r, &Answer::Leave(vec![all()[6].key()])), Ok(0));
        // the replacement wrote the first word itself, the second one is heard wrong again
        let new = [line(0.2, 4.0, Who::Speaker(1), "лендос, це просто"), line(4.0, 6.0, Who::Me, "Lindos? acf")];
        let found = vec![doubt(true, 5.0, "Lindos"), doubt(true, 5.9, "acf")];
        for some in [false, true] {
            let mut r2 = r.clone();
            let (old, before) = (load(&r), text(&r));
            crate::compare::keep(&r, &crate::New { markdown: record_markdown("T", &new), meta: r.meta.clone(), doubts: found.clone() }).unwrap();
            if some { crate::take_some(&mut r2, &[]) } else { crate::take(&mut r2) }.unwrap();
            let d = load(&r);
            assert_eq!(d.iter().map(|d| (d.heard.as_str(), d.write.as_deref(), d.left)).collect::<Vec<_>>(), [("Lindos", Some("лендос"), false), ("Lindos", None, false), ("acf", None, true)]);
            assert_eq!(answer(&r, &Answer::Back(d[0].key())), Ok(1));
            assert!(text(&r).contains("Lindos, це просто"));
            save(&r, &old).unwrap();
            std::fs::write(r.dir.join("record.md"), before).unwrap();
        }
        // a model that does not tell how sure it is
        replace(&r, &[], vec![]).unwrap();
        assert!(!r.dir.join(FILE).exists());
        r.update_meta(|_| {}).unwrap();
        gone(&r);
    }

    #[test]
    fn a_word_like_one_the_user_wrote_is_asked_with_it() {
        let mut d = all();
        d[5].common = true;
        let s = shown(&talk(), &d, &["Vercel".into(), "лендос".into(), "acf".into()]);
        assert_eq!(s.groups.iter().map(|g| (g.forms[0].0.as_str(), g.known.as_deref(), g.asked())).collect::<Vec<_>>(), [("Lindos", Some("лендос"), true), ("вер цель", Some("Vercel"), true), ("комп’ютер", None, false)]);
        assert!(s.marks.iter().all(|m| m.heard != "ACF"), "already as the user writes it");
        assert_eq!(s.marks.iter().filter(|m| m.group == Some(0)).count(), 4);
        assert!(alike("там", "тут") == 0.0 && alike("лендос", "лендінг") < ALIKE, "{}", alike("лендос", "лендінг"));
    }
}
