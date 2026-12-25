//! Words of a record Movo is not sure of: marked in its text and asked about above it or by a click on them. The program
//! gives them with the record's page and corrects the text; what is to be written so from now on goes to «Заміни».

use std::ops::Range;
use std::time::Duration;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use texts::{fold, trf};

use crate::{Open, RecordView, SettingsWindow, Unsure, WordPiece, WordQuestion, with};

/// How long «Виправлено…» stays.
const NOTE: Duration = Duration::from_secs(8);

/// A word marked in a line; `range`: bytes of the line's text; `ask`: its question in `RecordView::asks`, none:
/// corrected.
#[derive(Clone, Debug, PartialEq)]
pub struct WordMark {
    pub range: Range<usize>,
    pub key: String,
    pub heard: String,
    pub at: f32,
    pub ask: Option<usize>,
}

/// A way a word was heard; `everyday`: the model knows the word well, so it is corrected in this place only.
#[derive(Clone, Debug, PartialEq)]
pub struct WordForm {
    pub heard: String,
    pub keys: Vec<String>,
    pub everyday: bool,
}

/// Words that sound alike: one question; `known`: the user's word they sound like; `above`: asked above the text.
#[derive(Clone, Debug, PartialEq)]
pub struct WordAsk {
    pub forms: Vec<WordForm>,
    pub at: f32,
    pub known: Option<String>,
    pub above: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WordAnswer {
    Write { keys: Vec<String>, write: String },
    Leave(Vec<String>),
    Back(String),
}

#[derive(Default)]
pub(crate) struct State {
    asks: Vec<WordAsk>,
    marks: Vec<Vec<WordMark>>,
    /// the question above the text and that of the word clicked, without the forms taken out of them
    top: Option<WordAsk>,
    word: Option<WordAsk>,
    fixed: Option<WordMark>,
    done: usize,
    note: slint::Timer,
}

/// The record's page came; `same`: the one shown already.
pub(crate) fn record(o: &mut Open, v: &RecordView, same: bool) {
    let g = o.ui.global::<Unsure>();
    if !same {
        o.unsure.note.stop();
        o.unsure.done = 0;
        o.unsure.top = None;
        g.set_note("".into());
        g.set_open(false);
    }
    o.unsure.asks.clone_from(&v.asks);
    o.unsure.marks = v.lines.iter().map(|l| l.words.clone()).collect();
    show(o);
}

/// Puts the first question above the text; the one being answered stays as it is while it is still there.
fn show(o: &mut Open) {
    let g = o.ui.global::<Unsure>();
    let above: Vec<&WordAsk> = o.unsure.asks.iter().filter(|a| a.above).collect();
    let n = above.len();
    let left = match (n % 10, n % 100) {
        _ if n == 0 => String::new(),
        (1, r) if r != 11 => trf("Movo не впевнений, як писати {} слово", &[&n]),
        (2..=4, r) if !(12..=14).contains(&r) => trf("Movo не впевнений, як писати {} слова", &[&n]),
        _ => trf("Movo не впевнений, як писати {} слів", &[&n]),
    };
    g.set_left(left.into());
    g.set_number(trf("{} з {}", &[&(o.unsure.done + 1), &(o.unsure.done + n)]).into());
    let there = |t: &WordAsk| t.forms.iter().all(|f| above.iter().any(|a| a.known == t.known && a.forms.contains(f)));
    if o.unsure.top.as_ref().is_some_and(there) {
        return;
    }
    o.unsure.top = above.first().map(|a| (*a).clone());
    g.set_top_write("".into());
    g.set_top(question(o, o.unsure.top.as_ref()));
}

fn question(o: &Open, ask: Option<&WordAsk>) -> WordQuestion {
    let Some(a) = ask else { return WordQuestion::default() };
    let heard: Vec<SharedString> = a.forms.iter().map(|f| f.heard.as_str().into()).collect();
    WordQuestion {
        heard: ModelRc::new(VecModel::from(heard)),
        at: a.at,
        known: a.known.as_deref().unwrap_or_default().into(),
        kept: o.ui.global::<crate::Swaps>().get_broken().is_empty() && a.forms.iter().any(|f| !f.everyday),
        fixed: false,
    }
}

fn answer(o: &mut Open, top: bool, write: Option<String>) {
    let ask = if top { o.unsure.top.take() } else { o.unsure.word.take() };
    let (Some(record), Some(ask)) = (o.record.clone(), ask) else { return };
    let keys: Vec<String> = ask.forms.iter().flat_map(|f| f.keys.clone()).collect();
    // gone at once; the page that follows says how it is
    for a in &mut o.unsure.asks {
        a.forms.iter_mut().for_each(|f| f.keys.retain(|k| !keys.contains(k)));
        a.forms.retain(|f| !f.keys.is_empty());
    }
    o.unsure.asks.retain(|a| !a.forms.is_empty());
    if top {
        o.unsure.done += 1;
    }
    match write {
        Some(write) => {
            if top {
                let g = o.ui.global::<Unsure>();
                g.set_note(trf("Виправлено на «{}» у цьому записі", &[&write]).into());
                g.set_open(false);
                o.unsure.note.start(slint::TimerMode::SingleShot, NOTE, || {
                    with(|o| o.ui.global::<Unsure>().set_note("".into()));
                });
            }
            (o.hooks.record_words)(record, WordAnswer::Write { keys, write: write.clone() });
            let new: Vec<&str> = ask.forms.iter().filter(|f| !f.everyday && fold(&f.heard) != fold(&write)).map(|f| f.heard.as_str()).collect();
            crate::swaps::remember(o, &new, &write);
        }
        None => (o.hooks.record_words)(record, WordAnswer::Leave(keys)),
    }
    show(o);
}

/// A line's text in pieces as `WordPiece` has them; none without marked words.
pub(crate) fn pieces(text: &str, words: &[WordMark]) -> ModelRc<WordPiece> {
    let mut out: Vec<WordPiece> = vec![];
    let mut begun = false; // the last piece goes on: no space after it yet
    let plain = |out: &mut Vec<WordPiece>, t: &str, begun: &mut bool| {
        for (i, part) in t.split(char::is_whitespace).enumerate() {
            *begun &= i == 0;
            if part.is_empty() {
                continue;
            }
            match out.last_mut().filter(|_| *begun) {
                Some(p) if p.mark > 0 => p.after = format!("{}{part}", p.after).into(),
                Some(p) => p.before = format!("{}{part}", p.before).into(),
                None => out.push(WordPiece { before: part.into(), ..Default::default() }),
            }
            *begun = true;
        }
    };
    let mut at = 0;
    for (n, w) in words.iter().enumerate() {
        let (Some(before), Some(word)) = (text.get(at..w.range.start), text.get(w.range.clone())) else { continue };
        plain(&mut out, before, &mut begun);
        let mark = if w.ask.is_some() { 1 } else { 2 };
        // two marked words with no space between are two pieces
        match out.last_mut().filter(|p| begun && p.mark == 0) {
            Some(p) => (p.word, p.mark, p.n) = (word.into(), mark, n as i32),
            None => out.push(WordPiece { word: word.into(), mark, n: n as i32, ..Default::default() }),
        }
        begun = true;
        at = w.range.end;
    }
    if at == 0 {
        return ModelRc::default();
    }
    plain(&mut out, &text[at..], &mut begun);
    ModelRc::new(VecModel::from(out))
}

pub(crate) fn connect(ui: &SettingsWindow) {
    let g = ui.global::<Unsure>();
    g.on_cut(|top, i| {
        with(|o| {
            let ask = if top { &mut o.unsure.top } else { &mut o.unsure.word };
            if let Some(a) = ask.as_mut().filter(|a| a.forms.len() > 1 && (i as usize) < a.forms.len()) {
                a.forms.remove(i as usize);
            }
            let g = o.ui.global::<Unsure>();
            if top { g.set_top(question(o, o.unsure.top.as_ref())) } else { g.set_word(question(o, o.unsure.word.as_ref())) }
        });
    });
    g.on_keep(|top| {
        with(|o| {
            let g = o.ui.global::<Unsure>();
            let ask = if top { &o.unsure.top } else { &o.unsure.word };
            let typed = if top { g.get_top_write() } else { g.get_word_write() };
            let write = ask.as_ref().and_then(|a| a.known.clone()).unwrap_or_else(|| typed.split_whitespace().collect::<Vec<_>>().join(" "));
            if !write.is_empty() {
                answer(o, top, Some(write));
            }
        });
    });
    g.on_leave(|top| {
        with(|o| answer(o, top, None));
    });
    g.on_back(|| {
        with(|o| {
            if let (Some(record), Some(w)) = (o.record.clone(), o.unsure.fixed.take()) {
                (o.hooks.record_words)(record, WordAnswer::Back(w.key));
            }
        });
    });
    g.on_pick(|line, n| {
        with(|o| {
            let mark = o.unsure.marks.get(line as usize).and_then(|l| l.get(n as usize)).cloned();
            let Some(m) = mark else { return false };
            let g = o.ui.global::<Unsure>();
            g.set_word_write("".into());
            if m.ask.is_none() {
                let heard = vec![SharedString::from(m.heard.as_str())];
                g.set_word(WordQuestion { heard: ModelRc::new(VecModel::from(heard)), at: m.at, fixed: true, ..Default::default() });
                o.unsure.fixed = Some(m);
                return true;
            }
            // by its key: the questions answered a moment ago are gone from the list
            let Some(ask) = o.unsure.asks.iter().find(|a| a.forms.iter().any(|f| f.keys.contains(&m.key))) else { return false };
            // an everyday word is asked about in this place only
            let forms = match ask.forms.iter().find(|f| f.keys.contains(&m.key)) {
                Some(f) if f.everyday => vec![WordForm { keys: vec![m.key.clone()], ..f.clone() }],
                _ => ask.forms.clone(),
            };
            o.unsure.word = Some(WordAsk { forms, at: m.at, ..ask.clone() });
            g.set_word(question(o, o.unsure.word.as_ref()));
            true
        })
        .unwrap_or_default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_at_spaces_with_its_marked_words_apart() {
        use slint::Model;
        let text = "Ось «Lindos», на вер цель-збірку  \"C:\\нова\" <b> лендос";
        let mark = |s: &str, ask| {
            let i = text.find(s).unwrap();
            WordMark { range: i..i + s.len(), key: String::new(), heard: s.into(), at: 0.0, ask }
        };
        let got: Vec<_> = pieces(text, &[mark("Lindos", Some(0)), mark("вер цель", Some(1)), mark("лендос", None)]).iter().map(|p| (p.before.to_string(), p.word.to_string(), p.after.to_string(), p.mark, p.n)).collect();
        let is = |before: &str, word: &str, after: &str, mark, n| (before.to_string(), word.to_string(), after.to_string(), mark, n);
        assert_eq!(got, [is("Ось", "", "", 0, 0), is("«", "Lindos", "»,", 1, 0), is("на", "", "", 0, 0), is("", "вер цель", "-збірку", 1, 1), is("\"C:\\нова\"", "", "", 0, 0), is("<b>", "", "", 0, 0), is("", "лендос", "", 2, 2)]);
        assert_eq!(pieces(text, &[]).row_count(), 0);
    }
}
