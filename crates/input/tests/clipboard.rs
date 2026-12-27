//! Pasting on a clipboard of the check's own (`apart`): the person's is not touched. Keys cannot be sent from there, so
//! a thread reading the clipboard stands for the program Ctrl+V goes to.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use input::apart;
use input::paste::{self, Pasted, READ_WAIT, Saved};

const TEXT: &str = "Папка \"C:\\нова\\Ц\" & «Ціна» <b class='x'>м'ята</b> 👍\nдругий рядок ";
const BEFORE: &str = "до вставки";
const TEXT_FORMAT: u32 = 13;

fn alone() -> MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    apart::enter();
    paste::TARGET_PROCESS.store(std::process::id(), Ordering::SeqCst);
    paste::put(&before(), true).unwrap();
    g
}

fn before() -> Vec<Saved> {
    vec![paste::text_item(BEFORE), Saved { format: paste::register_name("movo check format"), data: vec![1, 2, 3, 250] }]
}

/// The bytes of the text on the clipboard, read by a thread and a window that have nothing to do with the paste.
fn bytes() -> Option<Vec<u8>> {
    let read = || {
        apart::enter();
        paste::snapshot().unwrap().into_iter().find(|s| s.format == TEXT_FORMAT).map(|s| s.data)
    };
    std::thread::spawn(read).join().unwrap()
}

/// What Windows keeps on the clipboard for a text: UTF-16 with CRLF and a zero at the end.
fn stored(text: &str) -> Option<Vec<u8>> {
    Some(text.replace('\n', "\r\n").encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect())
}

/// What the field got.
static FIELD: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// The program that gets Ctrl+V: reads the text, then does `after`.
fn target(after: fn()) -> impl Fn() -> Result<(), String> {
    move || {
        std::thread::spawn(move || {
            apart::enter();
            *FIELD.lock().unwrap() = bytes();
            after();
        });
        Ok(())
    }
}

#[test]
fn the_text_stays_or_what_was_there_comes_back() {
    let _g = alone();
    assert_eq!(paste::paste_by(TEXT, false, &|| false, READ_WAIT, &target(|| {})), Ok(Pasted::Done));
    assert_eq!(FIELD.lock().unwrap().take(), stored(TEXT));
    assert_eq!(bytes(), stored(BEFORE));
    assert!(before().iter().all(|b| paste::snapshot().unwrap().contains(b)));
    assert_eq!(paste::paste_by(TEXT, true, &|| false, READ_WAIT, &target(|| {})), Ok(Pasted::Done));
    assert_eq!(FIELD.lock().unwrap().take(), stored(TEXT));
    assert_eq!(bytes(), stored(TEXT), "whole, though the window that offered it is gone");
    // left as a text no field read is left: out of the clipboard history
    let kept = paste::snapshot().unwrap();
    assert_eq!(paste::paste_by(TEXT, false, &|| false, Duration::from_millis(50), &|| Ok(())), Ok(Pasted::OnClipboard));
    assert_eq!(paste::snapshot().unwrap(), kept);
    assert!(kept.iter().any(|s| s.format == paste::register_name("CanIncludeInClipboardHistory") && s.data == [0; 4]));
}

#[test]
fn one_dictation_after_another_leaves_the_last() {
    let _g = alone();
    for text in ["перша ", TEXT] {
        let read = || {
            std::thread::spawn(bytes);
            Ok(())
        };
        assert_eq!(paste::paste_by(text, true, &|| false, READ_WAIT, &read), Ok(Pasted::Done));
        assert_eq!(bytes(), stored(text));
    }
}

#[test]
fn what_another_program_copied_meanwhile_stays() {
    let _g = alone();
    for keep in [false, true] {
        let copies = target(|| paste::put(&[paste::text_item("чуже")], false).unwrap());
        assert_eq!(paste::paste_by(TEXT, keep, &|| false, READ_WAIT, &copies), Ok(Pasted::Done));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(bytes(), stored("чуже"), "keep {keep}");
    }
}
