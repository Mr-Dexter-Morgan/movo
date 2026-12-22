//! Emoji in dictated text: where they go, and the model that picks them (`mood`), kept loaded on its own thread while
//! the setting is on.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// The text is pasted without an emoji when the answer takes longer.
const WAIT: Duration = Duration::from_millis(400);
/// The model needs no more of them for a sentence.
const THREADS: usize = 4;

pub struct Emoji {
    ask: Sender<(u64, String)>,
    answers: Receiver<(u64, Option<&'static str>)>,
    id: u64,
    gone: bool,
}

impl Emoji {
    /// Loads the model on a thread of its own (a second or two; until then nothing gets an emoji). None: the model is
    /// not downloaded.
    pub fn start(threads: usize) -> Option<Emoji> {
        Emoji::with(crate::models_ui::emoji_folder()?, diarize::runtime()?, threads)
    }

    fn with(dir: PathBuf, runtime: PathBuf, threads: usize) -> Option<Emoji> {
        let (ask, asked) = channel::<(u64, String)>();
        let (answer, answers) = channel();
        std::thread::Builder::new()
            .name("emoji".into())
            .spawn(move || {
                let mut mood = match mood::Mood::load(&dir, &runtime, threads.clamp(1, THREADS)) {
                    Ok(m) => m,
                    Err(e) => return eprintln!("emoji: {e}"),
                };
                while let Ok((id, text)) = asked.recv() {
                    let emoji = mood.emoji(&text).unwrap_or_else(|e| {
                        eprintln!("emoji: {e}");
                        None
                    });
                    if answer.send((id, emoji)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Emoji { ask, answers, id: 0, gone: false })
    }

    /// The model did not load: nothing answers any more.
    pub fn gone(&self) -> bool {
        self.gone
    }

    /// None: a plain text, or no answer in time.
    pub fn pick(&mut self, text: &str) -> Option<String> {
        self.id += 1;
        if self.ask.send((self.id, text.to_string())).is_err() {
            self.gone = true;
            return None;
        }
        let end = Instant::now() + WAIT;
        loop {
            let (id, emoji) = self.answers.recv_timeout(end.saturating_duration_since(Instant::now())).ok()?;
            if id == self.id {
                return emoji.map(str::to_string);
            }
        }
    }
}

/// `emoji_place` values in the settings file, in the window's order.
pub const PLACES: [&str; 2] = ["sentences", "end"];
/// The most emoji one dictation gets.
const MOST: usize = 3;
/// For all the sentences of a dictation together.
const WAIT_ALL: Duration = Duration::from_millis(600);
/// Shortened words whose period ends no sentence though a capital letter follows.
const SHORT: [&str; 22] = ["вул", "просп", "пл", "бульв", "м", "с", "смт", "обл", "ім", "проф", "акад", "доц", "др", "св", "гр", "п", "див", "напр", "mr", "mrs", "dr", "st"];

fn ends(t: &str) -> bool {
    t.trim_end_matches(['»', '"', '”', ')', '\'']).ends_with(['.', '?', '!', '…'])
}

/// The text cut after each sentence; joined, the pieces are the text again. A sentence ends with its mark when a
/// space and a capital letter follow, or with the line. One word with no «!» stays with what follows it.
fn sentences(text: &str) -> Vec<&str> {
    let mut cuts = Vec::new();
    let mut from = 0;
    for (i, c) in text.char_indices().filter(|(_, c)| c.is_whitespace()) {
        let piece = text[from..i].trim();
        if piece.is_empty() {
            continue;
        }
        let next = text[i..].trim_start().trim_start_matches(['«', '"', '„', '“', '(', '—', '-', ' ']).chars().next();
        let last = piece.rsplit(|c: char| !c.is_alphanumeric() && c != '.').next().unwrap_or("");
        let word = last.strip_suffix('.').unwrap_or("");
        let initial = word.chars().count() == 1 && word.chars().all(char::is_uppercase);
        let shortened = initial || SHORT.contains(&word.to_lowercase().as_str());
        let sentence = ends(piece) && next.is_some_and(char::is_uppercase) && !shortened;
        let alone = !piece.contains(char::is_whitespace) && !piece.contains('!');
        if c == '\n' || (sentence && !alone) {
            let end = i + c.len_utf8();
            cuts.push(&text[from..end]);
            from = end;
        }
    }
    if from < text.len() {
        cuts.push(&text[from..]);
    }
    cuts
}

/// `text` with an emoji after its end, or after each sentence that has one (`by_sentence`): `pick` gives them, the same
/// one is not repeated in a row. `whole`: only after an end mark (a text fitted into the middle of a sentence has none).
pub fn add(text: &str, by_sentence: bool, whole: bool, mut pick: impl FnMut(&str) -> Option<String>) -> String {
    let end = Instant::now() + WAIT_ALL;
    let (mut out, mut last, mut n) = (String::new(), String::new(), 0);
    for piece in if by_sentence { sentences(text) } else { vec![text] } {
        let ask = n < MOST && Instant::now() < end && !piece.trim().is_empty() && (!whole || ends(piece.trim_end()));
        match if ask { pick(piece.trim()) } else { None } {
            Some(e) if e != last => {
                out.push_str(&put(piece, &e));
                (last, n) = (e, n + 1);
            }
            _ => out.push_str(piece),
        }
    }
    out
}

/// The emoji goes after the text, before the spaces it ends with.
fn put(text: &str, emoji: &str) -> String {
    let body = text.trim_end();
    format!("{body} {emoji}{}", &text[body.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_goes_before_the_last_space() {
        assert_eq!(put("Так, давай. ", "👍"), "Так, давай. 👍 ");
        assert_eq!(put("Клас", "😊"), "Клас 😊");
    }

    #[test]
    fn sentences_are_cut_at_their_ends_only() {
        for (text, want) in [
            ("Ха-ха, оце ти! Коли ти будеш? Сумно без тебе. ", vec!["Ха-ха, оце ти! ", "Коли ти будеш? ", "Сумно без тебе. "]),
            ("Версія 10.5 вже є. Файл movo.exe там.", vec!["Версія 10.5 вже є. ", "Файл movo.exe там."]),
            ("Живу на вул. Шевченка, біля Т. Г. Коваля. Приходь.", vec!["Живу на вул. Шевченка, біля Т. Г. Коваля. ", "Приходь."]),
            ("Це був я. Привіт.", vec!["Це був я. ", "Привіт."]),
            ("Хліб, сир і т. д. вже купив.", vec!["Хліб, сир і т. д. вже купив."]),
            ("Так. Дуже дякую.", vec!["Так. Дуже дякую."]),
            ("Дякую! Завтра зайду.", vec!["Дякую! ", "Завтра зайду."]),
            ("Він сказав: «Так, іду.» «Добре», кажу.", vec!["Він сказав: «Так, іду.» ", "«Добре», кажу."]),
            ("перший рядок\nДругий рядок", vec!["перший рядок\n", "Другий рядок"]),
            ("Шлях C:\\Нова\\файл \"тут\"", vec!["Шлях C:\\Нова\\файл \"тут\""]),
            ("", vec![]),
        ] {
            assert_eq!(sentences(text), want);
            assert_eq!(sentences(text).concat(), text);
        }
    }

    #[test]
    fn emoji_after_sentences_or_the_end() {
        let pick = |t: &str| t.contains("дякую").then(|| "🙏".to_string()).or(t.contains("ха-ха").then(|| "😂".to_string()));
        let t = "Дуже дякую вам. І ще дякую. Просто ха-ха! Пишу звіт. ";
        let t = t.replace("Дуже дякую", "Я дякую");
        assert_eq!(add(&t, true, true, pick), "Я дякую вам. 🙏 І ще дякую. Просто ха-ха! 😂 Пишу звіт. ");
        assert_eq!(add(&t, false, true, pick), "Я дякую вам. І ще дякую. Просто ха-ха! Пишу звіт. 🙏 ");
        assert_eq!(add("дякую вам", true, true, pick), "дякую вам", "no end mark in the middle of a sentence");
        assert_eq!(add("дякую вам", true, false, pick), "дякую вам 🙏");
        let mut k = 0;
        let many = add(&"Ось і речення. ".repeat(9), true, true, |_| { k += 1; Some(k.to_string()) });
        assert_eq!(many.matches(". 1").count() + many.matches(". 2").count() + many.matches(". 3").count(), 3);
        assert_eq!(k, MOST);
    }

    /// `MOOD_MODEL`, `MOOD_RUNTIME`, `MOOD_CASES` as in `mood`'s own check; each case also has the wanted "emoji".
    #[test]
    #[ignore = "needs the model"]
    fn the_model_answers_in_time() {
        let var = |n: &str| std::env::var(n).unwrap();
        let mut e = Emoji::with(var("MOOD_MODEL").into(), var("MOOD_RUNTIME").into(), 4).unwrap();
        let t = Instant::now();
        while e.pick("Дуже дякую!").is_none() {
            assert!(!e.gone() && t.elapsed() < Duration::from_secs(20), "the model did not load");
        }
        let (mut n, mut with, mut slow, mut wrong) = (0, 0, Duration::ZERO, 0);
        for line in std::fs::read_to_string(var("MOOD_CASES")).unwrap().lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let t = Instant::now();
            let got = e.pick(v["text"].as_str().unwrap()).unwrap_or_default();
            slow = slow.max(t.elapsed());
            n += 1;
            with += usize::from(!got.is_empty());
            wrong += usize::from(got != v["emoji"].as_str().unwrap());
        }
        println!("{n} texts, {with} with an emoji, {wrong} unlike the reference, the slowest {slow:?}");
        assert!(n > 100 && wrong == 0);
    }
}
