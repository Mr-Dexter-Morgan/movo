//! «Сервер для підсумків» in Моделі and the question before a text goes there. The program checks, saves and words it all
//! and gives it with `summary_server`; the window reports what is asked with `ServerAction`.

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{FoundServer, SettingsWindow, SummaryServer, with};

/// A key as typed: on its way to the program, never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct TypedKey(pub String);

impl std::fmt::Debug for TypedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServerBusy {
    #[default]
    No,
    Checking,
    Finding,
}

/// The place of the user's own server among the tabs.
pub const OWN_TAB: usize = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerView {
    /// the tab of the connected server
    pub connected: Option<usize>,
    pub name: String,
    pub has_key: bool,
    pub models: Vec<String>,
    pub model: Option<usize>,
    /// texts stay on this PC
    pub local: bool,
    pub hide_names: bool,
    pub busy: ServerBusy,
    pub said: String,
    pub wrong: bool,
    /// (name, what is known of it); none: not looked for yet
    pub found: Option<Vec<(String, String)>>,
    pub find: bool,
    pub ports: String,
    /// the check just ended well: the form closes
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerPlace {
    /// a service, or the connected server again
    Known,
    /// in `ServerView::found`
    Found(usize),
    Address(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerAction {
    /// the page came or went, on this tab, with its form or with what is connected
    Page { shown: bool, tab: usize, form: bool },
    Check { tab: usize, place: ServerPlace, key: TypedKey },
    Disconnect,
    Model(usize),
    HideNames(bool),
    Find,
    FindBySelf(bool),
    /// none: the usual ones
    Ports(Option<String>),
    /// yes to `ServerQuestion::of`
    Agree(String),
}

/// Asked before the first text goes to a server.
#[derive(Clone, Debug, PartialEq)]
pub struct ServerQuestion {
    /// what is asked about; it comes back with the yes
    pub of: String,
    pub name: String,
    /// with the speakers' names
    pub names: bool,
    /// it may send the text on
    pub passes: bool,
}

pub fn summary_server(v: ServerView) {
    with(|o| {
        let g = o.ui.global::<SummaryServer>();
        g.set_used(true);
        if let Some(t) = v.connected {
            g.set_tab(t as i32);
        }
        if v.done {
            g.set_key("".into());
            g.set_address("".into());
            g.set_editing(false);
        }
        if v.connected.is_none() {
            g.set_editing(false);
        }
        g.set_connected(v.connected.is_some());
        g.set_name(v.name.into());
        g.set_has_key(v.has_key);
        let models: Vec<SharedString> = v.models.iter().map(|m| m.as_str().into()).collect();
        g.set_models(ModelRc::new(VecModel::from(models)));
        g.set_model(v.model.map_or(-1, |m| m as i32));
        g.set_local(v.local);
        g.set_hide_names(v.hide_names);
        g.set_busy(v.busy as i32);
        g.set_said(v.said.into());
        g.set_wrong(v.wrong);
        g.set_searched(v.found.is_some());
        let found: Vec<FoundServer> = v.found.unwrap_or_default().into_iter().map(|(name, note)| FoundServer { name: name.into(), note: note.into() }).collect();
        // what the user picked stays while the list is the same; else the first one found
        let before = g.get_found();
        let same = slint::Model::iter(&before).eq(found.iter().cloned());
        if !same {
            g.set_picked(0);
        }
        g.set_found(ModelRc::new(VecModel::from(found)));
        g.set_find(v.find);
        g.set_ports(v.ports.into());
    });
}

/// Asks whether the text may go; the yes comes as `ServerAction::Agree`.
pub fn server_question(q: ServerQuestion) {
    with(|o| {
        let g = o.ui.global::<SummaryServer>();
        g.set_ask_name(q.name.into());
        g.set_ask_names(q.names);
        g.set_ask_passes(q.passes);
        o.server_asked = q.of;
        g.set_asking(true);
    });
}

pub(crate) fn connect(ui: &SettingsWindow) {
    fn ask(a: ServerAction) {
        with(|o| (o.hooks.summary_server)(a));
    }
    let g = ui.global::<SummaryServer>();
    g.on_shown(|shown, tab, form| ask(ServerAction::Page { shown, tab: tab.max(0) as usize, form }));
    g.on_check(|| {
        with(|o| {
            let g = o.ui.global::<SummaryServer>();
            let (tab, picked) = (g.get_tab().max(0) as usize, g.get_picked().max(0) as usize);
            let place = match (tab, slint::Model::row_count(&g.get_found())) {
                (OWN_TAB, found) if picked < found => ServerPlace::Found(picked),
                (OWN_TAB, _) => ServerPlace::Address(g.get_address().into()),
                _ => ServerPlace::Known,
            };
            (o.hooks.summary_server)(ServerAction::Check { tab, place, key: TypedKey(g.get_key().into()) });
        });
    });
    g.on_disconnect(|| ask(ServerAction::Disconnect));
    g.on_model_chosen(|m| ask(ServerAction::Model(m.max(0) as usize)));
    g.on_names_toggled(|on| ask(ServerAction::HideNames(on)));
    g.on_find_now(|| ask(ServerAction::Find));
    g.on_find_toggled(|on| ask(ServerAction::FindBySelf(on)));
    g.on_ports_typed(|t| ask(ServerAction::Ports(Some(t.into()))));
    g.on_usual_ports(|| ask(ServerAction::Ports(None)));
    g.on_agree(|| {
        with(|o| (o.hooks.summary_server)(ServerAction::Agree(o.server_asked.clone())));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_key_is_not_printed() {
        let a = ServerAction::Check { tab: 0, place: ServerPlace::Known, key: TypedKey("sk-Marker".into()) };
        assert!(!format!("{a:?} {a:#?}").contains("Marker"));
    }
}
