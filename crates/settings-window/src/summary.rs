//! The summary of the open record, a tab beside its text. The program words it and gives it with `summary`, after
//! `record_page` and as the work goes on.

use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::{Open, SettingsWindow, SummaryRow, update, with};

#[derive(Clone, Debug, PartialEq)]
pub enum SummaryState {
    /// the record has no finished text yet: no tab
    Hidden,
    None,
    /// no model that writes summaries is downloaded
    NoModel,
    Working { text: String, percent: Option<u8> },
    Failed(String),
    Ready { outdated: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum SummaryLine {
    Heading(String),
    Text(String),
    /// `note`: who and when; `line`: its place in the record's lines
    Point { text: String, note: String, time: String, line: Option<usize> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SummaryView {
    /// the record's
    pub key: String,
    pub state: SummaryState,
    pub lines: Vec<SummaryLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SummaryAction {
    /// make it, or make it again
    Make,
    Stop,
}

#[derive(Default)]
pub(crate) struct State {
    rows: Rc<VecModel<SummaryRow>>,
    key: String,
}

/// Answers `Hooks::record_open` and `Hooks::summary`; that of another record than the open one is dropped.
pub fn summary(view: SummaryView) {
    with(|o| {
        if o.record.as_deref() != Some(view.key.as_str()) {
            return;
        }
        let g = o.ui.global::<crate::Summary>();
        let (state, status, percent, outdated) = match &view.state {
            SummaryState::Hidden => (0, "", None, false),
            SummaryState::None => (1, "", None, false),
            SummaryState::NoModel => (2, "", None, false),
            SummaryState::Working { text, percent } => (3, text.as_str(), *percent, false),
            SummaryState::Failed(why) => (4, why.as_str(), None, false),
            SummaryState::Ready { outdated } => (5, "", None, *outdated),
        };
        let same = o.summary.key == view.key;
        // points that are there stay in place, so only the new ones come in
        update(&o.summary.rows, view.lines.iter().map(row).collect(), same);
        o.summary.key.clone_from(&view.key);
        g.set_rows(ModelRc::from(o.summary.rows.clone()));
        g.set_status(status.into());
        g.set_percent(percent.map_or(-1.0, f32::from));
        g.set_outdated(outdated);
        g.set_state(state);
    });
}

fn row(l: &SummaryLine) -> SummaryRow {
    match l {
        SummaryLine::Heading(t) => SummaryRow { kind: 0, text: t.into(), line: -1, ..Default::default() },
        SummaryLine::Text(t) => SummaryRow { kind: 1, text: t.into(), line: -1, ..Default::default() },
        SummaryLine::Point { text, note, time, line } => SummaryRow { kind: 2, text: text.into(), note: note.into(), time: time.into(), line: line.map_or(-1, |n| n as i32) },
    }
}

/// Another record opens: its summary comes after its page, nothing of the last one shows meanwhile.
pub(crate) fn leave(o: &Open) {
    o.summary.rows.set_vec(vec![]);
    o.ui.global::<crate::Summary>().set_state(0);
}

pub(crate) fn connect(ui: &SettingsWindow) {
    let g = ui.global::<crate::Summary>();
    let ask = |a: SummaryAction| {
        with(|o| {
            if let Some(key) = o.record.clone() {
                (o.hooks.summary)(key, a);
            }
        });
    };
    g.on_make(move || ask(SummaryAction::Make));
    g.on_stop(move || ask(SummaryAction::Stop));
}
