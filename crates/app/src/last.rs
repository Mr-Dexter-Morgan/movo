//! The last dictations, for the tray menu: a click copies one again. Kept in memory only, gone when Movo closes.

use std::collections::VecDeque;
use std::sync::Mutex;

pub const KEEP: usize = 5;
const LABEL_CHARS: usize = 40;

static LAST: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn push(list: &mut VecDeque<String>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    list.push_front(text.into());
    list.truncate(KEEP);
}

/// How a menu line shows a text: its start in one line; `&` would underline the next letter there.
fn label(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short = match line.char_indices().nth(LABEL_CHARS) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line,
    };
    short.replace('&', "&&")
}

pub fn add(text: &str) {
    if let Ok(mut l) = LAST.lock() {
        push(&mut l, text);
    }
}

pub fn clear() {
    if let Ok(mut l) = LAST.lock() {
        l.clear();
    }
}

/// What the menu shows and copies, the newest first.
pub fn list() -> Vec<(String, String)> {
    LAST.lock().map(|l| l.iter().map(|t| (label(t), t.clone())).collect()).unwrap_or_default()
}

pub fn copy(text: &str) -> Result<(), String> {
    input::paste::put(&[input::paste::text_item(text)], false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_five_stay_newest_first() {
        let mut l = VecDeque::new();
        for i in 1..=7 {
            push(&mut l, &format!("диктовка {i} "));
        }
        push(&mut l, " \n");
        assert_eq!(l, ["диктовка 7", "диктовка 6", "диктовка 5", "диктовка 4", "диктовка 3"]);
    }

    #[test]
    fn a_text_is_kept_whole_and_shown_in_one_short_line() {
        let text = "Папка \"C:\\нова\" & «Ціна» <b class='x'>\nдругий рядок, який уже не вміщається";
        let mut l = VecDeque::new();
        push(&mut l, text);
        assert_eq!(l[0], text);
        assert_eq!(label(text), "Папка \"C:\\нова\" && «Ціна» <b class='x'> д…");
        assert_eq!(label("Так"), "Так");
    }
}
