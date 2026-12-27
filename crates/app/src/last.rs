//! The last dictations, for the page «Диктовки»: copied again from there. Kept in memory only, gone when Movo closes.

use std::collections::VecDeque;
use std::sync::Mutex;

pub const KEEP: usize = 5;

#[derive(Default)]
struct Last {
    /// the newest first; the ids are never used again
    texts: VecDeque<(i32, String)>,
    next: i32,
}

static LAST: Mutex<Last> = Mutex::new(Last { texts: VecDeque::new(), next: 0 });

impl Last {
    fn push(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.texts.push_front((self.next, text.into()));
        self.texts.truncate(KEEP);
        self.next += 1;
    }
}

pub fn add(text: &str) {
    if let Ok(mut l) = LAST.lock() {
        l.push(text);
    }
}

pub fn clear() {
    if let Ok(mut l) = LAST.lock() {
        l.texts.clear();
    }
}

/// (id, text), the newest first.
pub fn list() -> Vec<(i32, String)> {
    LAST.lock().map(|l| l.texts.iter().cloned().collect()).unwrap_or_default()
}

/// Puts a text on the clipboard; None: it is forgotten already.
pub fn copy(id: i32) -> Option<Result<(), String>> {
    let text = list().into_iter().find(|(i, _)| *i == id)?.1;
    Some(input::paste::put(&[input::paste::text_item(text.trim())], false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_five_stay_newest_first() {
        let mut l = Last::default();
        for i in 1..=7 {
            l.push(&format!("диктовка {i} "));
        }
        l.push(" \n");
        assert_eq!(l.texts, [7, 6, 5, 4, 3].map(|i| (i - 1, format!("диктовка {i} "))));
    }

    /// The check below in a process of its own: a window station is for a whole process.
    #[test]
    fn a_copied_dictation_is_on_the_clipboard_byte_for_byte() {
        let me = std::env::current_exe().unwrap();
        let out = std::process::Command::new(me).args(["--ignored", "--exact", "last::tests::on_a_clipboard_of_its_own"]).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    #[ignore = "run by the one above, with a clipboard of its own"]
    fn on_a_clipboard_of_its_own() {
        input::apart::enter();
        let text = "Папка \"C:\\нова\\Ц\" & «Ціна» <b class='x'>м'ята</b> 👍\nдругий рядок";
        add("старша ");
        add(&format!("{text} "));
        let ids: Vec<i32> = list().iter().map(|(id, _)| *id).collect();
        let stored = |t: &str| t.replace('\n', "\r\n").encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        for (id, want) in [(ids[1], "старша"), (ids[0], text)] {
            assert_eq!(copy(id), Some(Ok(())));
            let there = input::paste::snapshot().unwrap().into_iter().find(|s| s.format == 13).unwrap();
            assert_eq!(there.data, stored(want));
        }
        clear();
        assert_eq!(copy(ids[0]), None);
    }
}
