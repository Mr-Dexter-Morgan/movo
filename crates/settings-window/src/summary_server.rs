//! «Сервер для підсумків» in Моделі and the question before a text goes there. The program checks, saves and words it all
//! and gives it with `summary_server`; the window reports what is asked with `ServerAction`.

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use texts::tr;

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
    /// of the connected own server
    pub address: String,
    pub has_key: bool,
    pub models: Vec<String>,
    pub model: Option<usize>,
    /// texts stay on this PC
    pub local: bool,
    pub hide_names: bool,
    pub busy: ServerBusy,
    pub said: String,
    pub wrong: bool,
    /// (address, name, what is known of it); none: not looked for yet
    pub found: Option<Vec<(String, String, String)>>,
    pub find: bool,
    pub ports: String,
    /// the check just ended well: the form closes
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerPlace {
    /// a service
    Known,
    /// the user's own server, found or typed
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

/// What the form of an own server stands on (design, K6): an address of `found`, "": the one typed. A key goes there, so
/// a search that ends moves nothing the user has chosen or is typing for.
fn settled(picked: &str, chosen: bool, typing: bool, found: &[String]) -> String {
    if chosen || typing || found.iter().any(|f| f == picked) {
        return picked.into();
    }
    found.first().cloned().unwrap_or_default()
}

/// The form opened by «Змінити»: what is connected, as its row or as an address.
fn opened(connected: &str, found: &[String]) -> (String, String) {
    if found.iter().any(|f| f == connected) { (connected.into(), String::new()) } else { (String::new(), connected.into()) }
}

fn empty(g: &SummaryServer) {
    g.set_key("".into());
    g.set_address("".into());
    g.set_picked("".into());
    g.set_chosen(false);
    g.set_editing(false);
}

fn addresses(g: &SummaryServer) -> Vec<String> {
    slint::Model::iter(&g.get_found()).map(|f| f.address.into()).collect()
}

pub fn summary_server(v: ServerView) {
    with(|o| {
        let g = o.ui.global::<SummaryServer>();
        g.set_used(true);
        if let Some(t) = v.connected {
            g.set_tab(t as i32);
        }
        if v.done || v.connected.is_none() && g.get_connected() {
            empty(&g);
        }
        g.set_connected(v.connected.is_some());
        g.set_name(v.name.into());
        g.set_connected_address(v.address.into());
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
        let mut found: Vec<FoundServer> = v.found.unwrap_or_default().into_iter().map(|(address, name, note)| FoundServer { address: address.into(), name: name.into(), note: note.into() }).collect();
        let typing = !g.get_key().is_empty() || !g.get_address().is_empty();
        let all: Vec<String> = found.iter().map(|f| f.address.to_string()).collect();
        let picked = settled(&g.get_picked(), g.get_chosen(), typing, &all);
        // the one chosen stays before the user also when it is gone
        if !all.contains(&picked) && let Some(was) = slint::Model::iter(&g.get_found()).find(|f| f.address == picked.as_str()) {
            found.push(FoundServer { note: tr("не відповідає").into(), ..was });
        }
        g.set_picked(picked.into());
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
            let (tab, picked) = (g.get_tab().max(0) as usize, g.get_picked());
            let place = if tab == OWN_TAB { ServerPlace::Address(if picked.is_empty() { g.get_address() } else { picked }.into()) } else { ServerPlace::Known };
            (o.hooks.summary_server)(ServerAction::Check { tab, place, key: TypedKey(g.get_key().into()) });
        });
    });
    g.on_edit(|| {
        with(|o| {
            let g = o.ui.global::<SummaryServer>();
            let (picked, address) = opened(&g.get_connected_address(), &addresses(&g));
            g.set_picked(picked.into());
            g.set_address(address.into());
            g.set_chosen(true);
            g.set_key("".into());
            g.set_editing(true);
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

    /// Where a key pasted after the search goes: what was chosen × what is typed × what the search found.
    #[test]
    fn a_search_moves_no_choice_of_the_users() {
        let (a, b, own) = ("http://127.0.0.1:11434/v1", "http://127.0.0.1:1234/v1", "https://my.server/v1");
        let found = |of: &[&str]| of.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        for (what, picked, chosen, typing, of, want) in [
            ("nothing yet, one found", "", false, false, &[a][..], a),
            ("nothing yet, none found", "", false, false, &[], ""),
            ("the first by itself, now second", b, false, false, &[a, b], b),
            ("the first by itself, now gone", b, false, false, &[a], a),
            ("another address typed", "", false, true, &[a], ""),
            ("a key typed", b, false, true, &[a], b),
            ("clicked, another before it now", b, true, false, &[a, b], b),
            ("clicked, gone", b, true, false, &[a], b),
            ("clicked «another address»", "", true, false, &[a], ""),
            ("clicked and typed", b, true, true, &[], b),
        ] {
            assert_eq!(settled(picked, chosen, typing, &found(of)), want, "{what}");
        }
        for (what, connected, of, want) in [
            ("its row is there", b, &[a, b][..], (b, "")),
            ("not on this PC", own, &[a], ("", own)),
            ("not looked for yet", b, &[], ("", b)),
        ] {
            let (picked, address) = opened(connected, &found(of));
            assert_eq!((picked.as_str(), address.as_str()), want, "{what}");
            // then the search ends, with whatever it found
            for of in [&[a][..], &[a, b], &[b, a], &[]] {
                let now = settled(&picked, true, !address.is_empty(), &found(of));
                assert_eq!(if now.is_empty() { address.as_str() } else { &now }, connected, "{what}, then {of:?}");
            }
        }
    }

    #[test]
    fn a_typed_key_is_not_printed() {
        let a = ServerAction::Check { tab: 0, place: ServerPlace::Known, key: TypedKey("sk-Marker".into()) };
        assert!(!format!("{a:?} {a:#?}").contains("Marker"));
    }
}
