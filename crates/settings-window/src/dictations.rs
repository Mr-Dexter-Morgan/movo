//! The section «Диктовки»: the last dictations. The program keeps the texts and gives them with `dictations`; the window
//! asks for one to be copied by its id and forgets them when it closes.

use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{DictationRow, Dictations, SettingsWindow, with};

/// More of a text than three lines of the widest window show.
const SHOWN_CHARS: usize = 1500;
/// A line that leaves has folded by then (`DictationLine`).
const FOLDED: Duration = Duration::from_millis(200);
const COPIED: Duration = Duration::from_millis(1600);

#[derive(Default)]
pub(crate) struct State {
    // changed in place: the lines that stay do not move or lose «Скопійовано»
    rows: Rc<VecModel<DictationRow>>,
    /// the first list was given: what comes later unfolds
    given: bool,
}

/// The last dictations as (id, text), the newest first; after each dictation and once they are forgotten.
pub fn dictations(list: Vec<(i32, String)>) {
    with(|o| {
        let (rows, fresh) = (o.dictations.rows.clone(), std::mem::replace(&mut o.dictations.given, true));
        let mut known = vec![];
        for (i, mut r) in rows.iter().enumerate() {
            known.push(r.id);
            if !r.leaving && !list.iter().any(|(id, _)| *id == r.id) {
                r.leaving = true;
                rows.set_row_data(i, r);
                slint::Timer::single_shot(FOLDED, || {
                    with(|o| {
                        let rows = &o.dictations.rows;
                        for i in (0..rows.row_count()).rev().filter(|i| rows.row_data(*i).is_some_and(|r| r.leaving)) {
                            rows.remove(i);
                        }
                    });
                });
            }
        }
        for (id, text) in list.iter().rev().filter(|(id, _)| !known.contains(id)) {
            let text: String = text.chars().take(SHOWN_CHARS).collect();
            rows.insert(0, DictationRow { id: *id, text: text.into(), fresh, leaving: false, copied: false });
        }
    });
}

/// The asked text is on the clipboard: its button says so for a moment.
pub fn dictation_copied(id: i32) {
    fn mark(id: i32, copied: bool) {
        with(|o| {
            let rows = &o.dictations.rows;
            if let Some((i, mut r)) = rows.iter().enumerate().find(|(_, r)| r.id == id) {
                r.copied = copied;
                rows.set_row_data(i, r);
            }
        });
    }
    mark(id, true);
    slint::Timer::single_shot(COPIED, move || mark(id, false));
}

pub(crate) fn connect(ui: &SettingsWindow, state: &State) {
    let g = ui.global::<Dictations>();
    g.set_rows(ModelRc::from(state.rows.clone()));
    g.on_copy(|id| {
        with(|o| (o.hooks.dictation_copy)(id));
    });
}
