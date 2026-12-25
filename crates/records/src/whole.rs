//! Lines of a record from streams recognised in long pieces: the sound is cut only where a piece gets too long, in its
//! quietest place, and the lines are made of the ready words by their times. For models that take a long piece and tell
//! when each word was said (`Recognize::long`).

use crate::markdown::{Line, Who};
use crate::pass::{Recognize, words};
use texts::tr;

const RATE: f64 = 16000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    /// seconds
    pub at: f64,
    pub text: String,
    /// how sure the model is of it, 0..=1
    pub sure: f32,
}

/// A stretch of a stream one person speaks in, seconds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Unit {
    pub start: f64,
    pub end: f64,
    pub who: Who,
}

/// The parts of a stream that are recognised: everything but the middles of its long silences (`KEEP` seconds stay on
/// each side of speech), which only cost time and make a model write words nobody said.
fn heard(len: usize, speech: &[(usize, usize)]) -> Vec<(usize, usize)> {
    const KEEP: usize = 16000;
    let mut out: Vec<(usize, usize)> = vec![];
    for &(a, b) in speech {
        let (a, b) = (a.saturating_sub(KEEP), (b + KEEP).min(len));
        match out.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Sample ranges of at most `most` samples that cover `x`, cut in the quietest 0.3 s of a piece's last third.
fn pieces(x: &[f32], most: usize) -> Vec<(usize, usize)> {
    const HOP: usize = 320; // 20 ms
    const CALM: usize = 15;
    let level: Vec<f32> = x.chunks(HOP).map(|c| c.iter().map(|v| v * v).sum::<f32>()).collect();
    let mut out = vec![];
    let mut a = 0;
    while x.len() - a > most {
        let (from, to) = ((a + most * 2 / 3) / HOP, (a + most) / HOP - CALM);
        let calm = |i: usize| level[i..i + CALM].iter().sum::<f32>();
        let best = (from..to).min_by(|&i, &j| calm(i).total_cmp(&calm(j))).unwrap_or(from);
        let b = (best + CALM / 2) * HOP;
        out.push((a, b));
        a = b;
    }
    out.push((a, x.len()));
    out
}

/// The words of a stream with their times in it. `speech`: where someone speaks. `tell`: samples done, of how many.
pub(crate) fn stream(x: &[f32], speech: &[(usize, usize)], r: &dyn Recognize, most_s: f32, tell: &dyn Fn(usize, usize)) -> Vec<Word> {
    let parts = heard(x.len(), speech);
    let sound: Vec<f32> = parts.iter().flat_map(|&(a, b)| x[a..b].iter().copied()).collect();
    if sound.is_empty() {
        return vec![];
    }
    // a time in `sound` as a time in `x`
    let back = |t: f64| {
        let mut n = (t.max(0.0) * RATE) as usize;
        for &(a, b) in &parts {
            if n < b - a {
                return (a + n) as f64 / RATE;
            }
            n -= b - a;
        }
        parts.last().map_or(0.0, |p| p.1 as f64 / RATE)
    };
    let mut out = vec![];
    for (a, b) in pieces(&sound, (f64::from(most_s) * RATE) as usize) {
        let from = a as f64 / RATE;
        match r.words(&sound[a..b]) {
            Some(w) => out.extend(w.into_iter().map(|w| Word { at: back(from + w.at), ..w })),
            None => out.push(Word { at: back(from), text: tr("[не розпізнано]").to_string(), sure: 1.0 }),
        }
        tell(b, sound.len());
    }
    out
}

/// Texts of units as lines: what one person says goes on in the same line over a pause within a sentence, and over a
/// breath after it; a longer pause ends the line.
pub(crate) fn lines(units: Vec<Unit>, texts: Vec<String>, r: &dyn Recognize) -> Vec<Line> {
    const BREATH_S: f64 = 0.4;
    const PAUSE_S: f64 = 1.0;
    let mut out: Vec<Line> = vec![];
    for (u, text) in units.into_iter().zip(texts).filter(|x| !x.1.trim().is_empty()) {
        match out.last_mut() {
            Some(l) if l.who == u.who && u.start - end(l) < if l.text.ends_with(['.', '?', '!', '…']) { BREATH_S } else { PAUSE_S } => {
                l.end = Some(end(l).max(u.end));
                l.text.push(' ');
                l.text.push_str(&text);
            }
            _ => out.push(Line { start: u.start, end: Some(u.end), who: u.who, text }),
        }
    }
    for l in &mut out {
        l.text = r.tidy(std::mem::take(&mut l.text));
    }
    out.retain(|l| !l.text.trim().is_empty());
    out
}

fn end(l: &Line) -> f64 {
    l.end.unwrap_or(l.start)
}

/// Units cut at `edges`; no part is shorter than 0.3 s.
fn split(units: &[Unit], edges: &[f64]) -> Vec<Unit> {
    const LEAST: f64 = 0.3;
    units
        .iter()
        .flat_map(|u| {
            let mut at: Vec<f64> = edges.iter().copied().filter(|e| *e >= u.start + LEAST && *e + LEAST <= u.end).collect();
            at.sort_by(f64::total_cmp);
            at.dedup();
            let bounds: Vec<f64> = std::iter::once(u.start).chain(at).chain(std::iter::once(u.end)).collect();
            bounds.windows(2).map(|b| Unit { start: b[0], end: b[1], who: u.who }).collect::<Vec<_>>()
        })
        .collect()
}

/// The text of each unit: a word goes to the unit it is said in, else to the nearest one.
pub(crate) fn told(units: &[Unit], said: &[Word]) -> Vec<String> {
    let mut of: Vec<Vec<&str>> = vec![vec![]; units.len()];
    for w in said {
        let t = w.at;
        let far = |u: &Unit| (u.start - t).max(t - u.end).max(0.0);
        if let Some((i, _)) = units.iter().enumerate().min_by(|a, b| far(a.1).total_cmp(&far(b.1))) {
            of[i].push(&w.text);
        }
    }
    of.into_iter().map(|w| w.join(" ")).collect()
}

/// The units and texts of the user's speech without the parts that repeat what the other side says at that moment
/// (`theirs`): the microphone heard the speakers.
pub(crate) fn without_echo(mine: &[Unit], said: &[Word], theirs: &[Line], share: f64) -> (Vec<Unit>, Vec<String>) {
    let edges: Vec<f64> = theirs.iter().flat_map(|l| [l.start, end(l)]).collect();
    let parts = split(mine, &edges);
    let texts = told(&parts, said);
    parts
        .into_iter()
        .zip(texts)
        .filter(|(part, text)| {
            let own = words(text);
            let heard: Vec<String> = theirs.iter().filter(|l| l.start < part.end && part.start < end(l)).flat_map(|l| words(&l.text)).collect();
            let found = own.iter().filter(|w| heard.contains(w)).count();
            own.is_empty() || (found as f64) < share * own.len() as f64
        })
        .unzip()
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: usize = 16000;

    struct Plain;
    impl Recognize for Plain {
        fn text(&self, _: &[f32]) -> Option<String> {
            None
        }
    }

    /// Says one word a second: the piece's own sample there, times 1000.
    struct Seconds;
    impl Recognize for Seconds {
        fn text(&self, _: &[f32]) -> Option<String> {
            None
        }
        fn words(&self, x: &[f32]) -> Option<Vec<Word>> {
            Some((0..x.len() / R).map(|i| Word { at: i as f64 + 0.5, text: format!("{:.0}", x[i * R + R / 2] * 1000.0), sure: 1.0 }).collect())
        }
    }

    fn u(start: f64, end: f64, who: Who) -> Unit {
        Unit { start, end, who }
    }

    fn w(at: f64, text: &str) -> Word {
        Word { at, text: text.into(), sure: 1.0 }
    }

    #[test]
    fn long_silence_is_skipped_and_the_times_stay_those_of_the_stream() {
        // second n holds n / 1000
        let x: Vec<f32> = (0..100 * R).map(|i| (i / R) as f32 / 1000.0).collect();
        let got = stream(&x, &[(10 * R, 12 * R), (13 * R, 14 * R), (80 * R, 81 * R)], &Seconds, 60.0, &|_, _| {});
        assert_eq!(got.iter().map(|w| w.text.parse::<usize>().unwrap()).collect::<Vec<_>>(), [9, 10, 11, 12, 13, 14, 79, 80, 81]);
        for w in &got {
            assert_eq!(w.at.floor(), w.text.parse::<f64>().unwrap(), "{w:?}");
        }
        assert!(stream(&x, &[], &Seconds, 60.0, &|_, _| {}).is_empty());
    }

    #[test]
    fn pieces_cover_the_sound_and_are_cut_where_it_is_quiet() {
        let mut x = vec![0.5f32; 150 * R];
        x[50 * R..51 * R].fill(0.0);
        x[95 * R..96 * R].fill(0.0);
        let p = pieces(&x, 60 * R);
        assert_eq!((p[0].0, p[p.len() - 1].1), (0, x.len()));
        assert!(p.windows(2).all(|w| w[0].1 == w[1].0) && p.iter().all(|p| p.1 - p.0 <= 60 * R), "{p:?}");
        assert!((50 * R..51 * R).contains(&p[0].1) && (95 * R..96 * R).contains(&p[1].1), "{p:?}");
        assert_eq!(pieces(&x[..60 * R], 60 * R), [(0, 60 * R)]);
    }

    #[test]
    fn no_word_is_lost_between_units() {
        let units = [u(1.0, 2.0, Who::Speaker(1)), u(5.0, 6.0, Who::Speaker(2))];
        let said = [w(0.2, "a"), w(1.5, "b"), w(3.0, "c"), w(4.9, "d"), w(5.5, "e"), w(9.0, "f")];
        assert_eq!(told(&units, &said), ["a b c", "d e f"]);
    }

    #[test]
    fn a_sentence_goes_on_over_a_pause_and_a_new_one_begins_a_line() {
        let (a, b) = (Who::Speaker(1), Who::Speaker(2));
        let units = vec![u(0.0, 1.0, a), u(1.8, 2.0, a), u(2.3, 3.0, a), u(3.6, 4.0, a), u(5.5, 6.0, a), u(6.1, 7.0, b)];
        let texts = ["Стандартні функції, але", "на Ютубі.", "Ось", "так.", "", "Добре."].map(String::from).to_vec();
        let got: Vec<_> = lines(units, texts, &Plain).into_iter().map(|l| (l.start, l.end.unwrap(), l.text)).collect();
        assert_eq!(got, [(0.0, 4.0, "Стандартні функції, але на Ютубі. Ось так.".to_string()), (6.1, 7.0, "Добре.".to_string())]);
        let got = lines(vec![u(0.0, 1.0, a), u(1.8, 2.0, a)], vec!["Так.".into(), "Ні.".into()], &Plain);
        assert_eq!(got.len(), 2, "{got:?}");
    }

    #[test]
    fn echo_is_dropped_by_words_and_the_own_reply_after_it_stays() {
        let theirs = [Line { start: 10.0, end: Some(12.0), who: Who::Them, text: "Добрий день, усі на зв'язку?".into() }];
        let left = |unit: Unit, said: &[Word]| {
            let (units, texts) = without_echo(&[unit], said, &theirs, 0.6);
            lines(units, texts, &Plain).into_iter().map(|l| (l.start, l.end.unwrap(), l.text)).collect::<Vec<_>>()
        };
        let echo = [w(10.1, "добрий"), w(10.5, "день"), w(11.0, "усі"), w(11.8, "звʼязку"), w(12.4, "Почнімо")];
        assert_eq!(left(u(10.0, 14.0, Who::Me), &echo), [(12.0, 14.0, "Почнімо".to_string())]);
        // two replies with their phrase between them in the microphone
        let both = [w(8.5, "Почнімо"), w(10.1, "добрий"), w(10.5, "день"), w(11.0, "усі"), w(12.4, "Так")];
        assert_eq!(left(u(8.0, 14.0, Who::Me), &both), [(8.0, 10.0, "Почнімо".to_string()), (12.0, 14.0, "Так".to_string())]);
        // their words over the user's own phrase take nothing from it
        let own = [w(9.5, "Ні,"), w(10.1, "це"), w(10.9, "моя"), w(11.5, "власна"), w(13.0, "фраза")];
        assert_eq!(left(u(9.0, 14.0, Who::Me), &own), [(9.0, 14.0, "Ні, це моя власна фраза".to_string())]);
    }
}
