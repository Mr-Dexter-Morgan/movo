//! «Сервер для підсумків» between the settings window and what does the work: checks a server, keeps its key, looks for
//! servers on this PC, words what came of it. Everything that waits for an answer runs on a thread of its own.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use settings_window::{OWN_TAB, ServerAction, ServerBusy, ServerPlace, ServerQuestion, ServerView};
use summary::remote::find::{Found, PORTS, find};
use summary::remote::models::{Engine, Listed, Models, models};
use summary::{Address, BadAddress, Error, Fault, Key, Service};
use texts::{tr, trf};

use crate::keys::{Keys, NotKept};
use crate::summary_server::{self, ServerSettings};

/// Work for another thread.
#[derive(Debug)]
pub enum Job {
    Check { n: u64, service: Service, address: Address, key: Option<Key>, typed: bool, stop: Arc<AtomicBool> },
    Find { n: u64, ports: Vec<u16> },
}

#[derive(Debug)]
pub enum Came {
    Checked { n: u64, service: Service, address: Address, key: Option<Key>, typed: bool, r: Result<Models, Error> },
    Found { n: u64, found: Vec<Found> },
}

impl Came {
    /// What the worker found out about the connected own server: as if the page had asked.
    pub fn own(address: Address, m: Models) -> Came {
        Came::Checked { n: 0, service: Service::Own, address, key: None, typed: false, r: Ok(m) }
    }
}

impl Job {
    pub fn run(self) -> Came {
        match self {
            Job::Check { n, service, address, key, typed, stop } => {
                let r = models(service, &address, key.as_ref(), &stop);
                Came::Checked { n, service, address, key, typed, r }
            }
            Job::Find { n, ports } => Came::Found { n, found: find(&ports) },
        }
    }
}

/// What an action or an answer led to.
#[derive(Debug, Default)]
pub struct Did {
    pub job: Option<Job>,
    /// the settings changed: they are to be saved
    pub save: bool,
    /// nothing may go to the server any more
    pub stop: bool,
}

#[derive(Default)]
pub struct Panel {
    keys: Keys,
    tab: usize,
    /// the form is before the user, not what is connected
    form: bool,
    shown: bool,
    /// the number of the check and of the search last begun: an answer to an earlier one is dropped
    n: u64,
    check: Option<Arc<AtomicBool>>,
    finding: Option<u64>,
    found: Option<Vec<Found>>,
    /// the models of the connected server, and of which one they are
    listed: Option<(Service, Address, Models)>,
    /// asked for already while the program runs, with any answer
    asked: bool,
    said: String,
    wrong: bool,
    done: Cell<bool>,
}

fn tab(s: Service) -> usize {
    match s {
        Service::OpenAi => 0,
        Service::Google => 1,
        Service::OpenRouter => 2,
        Service::Claude => 3,
        Service::Own => OWN_TAB,
    }
}

fn of_tab(t: usize) -> Service {
    Service::ALL.into_iter().find(|s| tab(*s) == t).unwrap_or(Service::OpenAi)
}

impl Panel {
    #[cfg(test)]
    fn with(keys: Keys) -> Panel {
        Panel { keys, ..Panel::default() }
    }

    fn say(&mut self, text: impl Into<String>, wrong: bool) {
        (self.said, self.wrong) = (text.into(), wrong);
    }

    fn number(&mut self) -> u64 {
        self.n += 1;
        self.n
    }

    pub fn act(&mut self, a: ServerAction, s: &mut ServerSettings) -> Did {
        let mut did = Did::default();
        match a {
            ServerAction::Page { shown, tab, form } => {
                if (self.tab, self.form) != (tab, form) {
                    self.say("", false);
                    // an answer for a form that is not there any more
                    self.end_check();
                }
                (self.shown, self.tab, self.form) = (shown, tab, form);
                self.done.set(false);
                if shown && form && tab == OWN_TAB && s.find {
                    did.job = self.look(s);
                } else if shown && !form && !self.asked {
                    did.job = self.list(s);
                }
            }
            ServerAction::Check { tab, place, key } => match self.checked_place(tab, place, s) {
                Ok((service, address)) => {
                    let typed = !key.0.trim().is_empty();
                    let key = if typed { Key::new(&key.0) } else { self.keys.get(service, &address) };
                    if typed && key.is_none() {
                        self.say(tr("У ключі є зайві символи. Скопіюйте його ще раз."), true);
                    } else if key.is_none() && service != Service::Own {
                        self.say(tr("Вставте ключ."), true);
                    } else {
                        self.say("", false);
                        did.job = Some(self.begin(service, address, key, typed));
                    }
                }
                Err(why) => self.say(why, true),
            },
            ServerAction::Disconnect => {
                self.end_check();
                if let Some(service) = s.service
                    && let Err(e) = self.keys.remove(service)
                {
                    self.say(not_removed(&e), true);
                } else {
                    self.say("", false);
                }
                s.disconnect();
                (self.listed, self.asked) = (None, false);
                (did.save, did.stop) = (true, true);
            }
            ServerAction::Model(i) => {
                if let Some(m) = self.models(s).get(i).filter(|m| s.models.get(&of_tab(self.tab)).is_none_or(|c| c.id != m.id)).cloned() {
                    s.choose(&m);
                    self.say("", false);
                    did.save = true;
                }
            }
            ServerAction::HideNames(on) => {
                did.save = s.hide_names != on;
                s.hide_names = on;
            }
            ServerAction::Find => did.job = self.look(s),
            ServerAction::FindBySelf(on) => {
                did.save = s.find != on;
                s.find = on;
                if on && self.found.is_none() {
                    did.job = self.look(s);
                }
            }
            ServerAction::Ports(typed) => match typed.as_deref().map_or(Some(PORTS.to_vec()), summary_server::ports) {
                Some(p) => {
                    did.save = p != s.ports;
                    s.ports = p;
                    if self.wrong {
                        self.say("", false);
                    }
                }
                None => self.say(tr("Порти — це числа від 1 до 65535 через кому, не більше двадцяти."), true),
            },
            ServerAction::Agree(of) => {
                // only what the question was about
                if Some(of) == about(s) {
                    s.agree();
                    did.save = true;
                }
            }
        }
        did
    }

    fn checked_place(&self, tab: usize, place: ServerPlace, s: &ServerSettings) -> Result<(Service, Address), String> {
        let service = of_tab(tab);
        let address = match place {
            ServerPlace::Address(a) => Some(Address::parse(&a).map_err(|e| match e {
                BadAddress::Unreadable => trf("Адреса не підходить. Вона має виглядати так: {}", &[&"https://example.com/v1"]),
                BadAddress::NotSecure => tr("Для сервера не на цьому комп’ютері потрібна адреса, що починається з https://").into(),
            })?),
            ServerPlace::Known => s.place(service),
        };
        address.map(|a| (service, a)).ok_or_else(|| tr("Виберіть сервер.").into())
    }

    fn begin(&mut self, service: Service, address: Address, key: Option<Key>, typed: bool) -> Job {
        self.end_check();
        let stop: Arc<AtomicBool> = Arc::default();
        self.check = Some(stop.clone());
        Job::Check { n: self.number(), service, address, key, typed, stop }
    }

    fn end_check(&mut self) {
        if let Some(stop) = self.check.take() {
            stop.store(true, Ordering::SeqCst);
        }
    }

    fn look(&mut self, s: &ServerSettings) -> Option<Job> {
        if self.finding.is_some() {
            return None;
        }
        let n = self.number();
        self.finding = Some(n);
        Some(Job::Find { n, ports: s.ports.clone() })
    }

    /// The models of the connected server, to choose another: once while the program runs.
    fn list(&mut self, s: &ServerSettings) -> Option<Job> {
        let service = s.service?;
        let address = s.place(service)?;
        let key = self.keys.get(service, &address);
        if key.is_none() && service != Service::Own {
            return None;
        }
        self.asked = true;
        self.n += 1;
        Some(Job::Check { n: 0, service, address, key, typed: false, stop: Arc::default() })
    }

    pub fn came(&mut self, c: Came, s: &mut ServerSettings) -> Did {
        let mut did = Did::default();
        match c {
            Came::Found { n, found } => {
                if self.finding == Some(n) {
                    self.finding = None;
                    self.found = Some(found);
                }
            }
            // the list asked for by the page; without it the chosen model is still there
            Came::Checked { n: 0, service, address, r, .. } => {
                if let Ok(m) = r
                    && s.service == Some(service)
                    && s.place(service).as_ref() == Some(&address)
                {
                    did.save = s.seen(&m);
                    self.listed = Some((service, address, m));
                }
            }
            Came::Checked { n, .. } if n != self.n && self.check.is_none() => {}
            Came::Checked { r: Err(Error::Stopped), .. } => {}
            Came::Checked { service, address, key, typed, r, .. } => {
                self.check = None;
                let r = r.map_err(|e| (e, key.is_some())).map_err(|(e, had)| {
                    let name = service.name().map_or_else(|| address.host(), str::to_string);
                    not_connected(&e, &name, address.local(), had, service)
                });
                let kept = r.and_then(|m| match &key {
                    Some(k) if typed => self.keys.put(service, &address, k).map(|()| m).map_err(|e| not_kept(&e)),
                    _ => Ok(m),
                });
                match kept {
                    Ok(m) => {
                        // a key of an address there was before is no key of this one
                        if key.is_none() {
                            let _ = self.keys.remove(service);
                        }
                        let moved = s.target().map(|t| t.address) != Some(address.clone());
                        s.connect(service, Some(address.clone()), &m);
                        self.listed = Some((service, address, m));
                        self.asked = true;
                        self.done.set(true);
                        (did.save, did.stop) = (true, moved);
                        let name = name(s, service);
                        match s.target() {
                            Some(_) => self.say(trf("{} відповідає. Можна робити підсумки.", &[&name]), false),
                            None => self.say(trf("{} відповідає. Виберіть модель.", &[&name]), false),
                        }
                    }
                    Err(why) => self.say(why, true),
                }
            }
        }
        did
    }

    /// Those to choose from: the server's, else the chosen one alone.
    fn models(&self, s: &ServerSettings) -> Vec<Listed> {
        let of = s.service.and_then(|x| Some((x, s.place(x)?)));
        if let (Some((service, address, m)), Some(now)) = (&self.listed, &of)
            && (*service, address) == (now.0, &now.1)
        {
            return m.models.clone();
        }
        let one = s.service.and_then(|x| s.models.get(&x));
        one.map(|c| Listed { id: c.id.clone(), name: c.id.clone(), context: c.context, output: c.output, stays: c.stays }).into_iter().collect()
    }

    pub fn view(&self, s: &ServerSettings) -> ServerView {
        let mut models = self.models(s);
        let chosen = s.service.and_then(|x| s.models.get(&x));
        // one the server has no more, as long as no other is chosen
        if let Some(c) = chosen.filter(|c| models.iter().all(|m| m.id != c.id)) {
            models.push(Listed { id: c.id.clone(), name: c.id.clone(), context: c.context, output: c.output, stays: c.stays });
        }
        let connected = s.service.filter(|x| s.place(*x).is_some());
        ServerView {
            connected: connected.map(tab),
            name: connected.map(|x| name(s, x)).unwrap_or_default(),
            address: s.address.as_ref().filter(|_| s.service == Some(Service::Own)).map(Address::to_string).unwrap_or_default(),
            has_key: connected.and_then(|x| self.keys.get(x, &s.place(x)?)).is_some(),
            model: chosen.and_then(|c| models.iter().position(|m| m.id == c.id)),
            models: models.into_iter().map(|m| m.name).collect(),
            local: s.stays(),
            hide_names: s.hide_names,
            busy: if self.check.is_some() { ServerBusy::Checking } else if self.finding.is_some() { ServerBusy::Finding } else { ServerBusy::No },
            said: self.said.clone(),
            wrong: self.wrong,
            found: self.found.as_ref().map(|f| f.iter().map(row).collect()),
            find: s.find,
            ports: s.ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", "),
            done: self.done.take(),
        }
    }
}

/// The server as the user knows it, also before a model is chosen.
fn name(s: &ServerSettings, service: Service) -> String {
    let own = || s.engine.name().map(str::to_string).or_else(|| s.address.as_ref().map(Address::host)).unwrap_or_default();
    service.name().map_or_else(own, str::to_string)
}

fn row(f: &Found) -> (String, String, String) {
    let name = if f.engine == Engine::Unknown { tr("Сервер") } else { f.engine.name().unwrap_or_default() };
    let n = f.models.len();
    let port = f.address.port();
    (f.address.to_string(), name.into(), if n == 0 { trf("порт {} · потрібен ключ", &[&port]) } else { trf("порт {} · моделей: {}", &[&port, &n]) })
}

/// What a yes would be about; the window gives it back with the yes.
fn about(s: &ServerSettings) -> Option<String> {
    let t = s.target()?;
    Some(format!("{} names:{} local:{}", t.address.origin(), !s.hides(), s.stays()))
}

/// The question before a text goes; none: agreed already, or nothing is connected.
pub fn question(s: &ServerSettings) -> Option<ServerQuestion> {
    let t = s.target().filter(|_| !s.agreed())?;
    Some(ServerQuestion { of: about(s)?, name: t.name, names: !s.hides(), passes: t.service == Service::Own && t.address.local() && !s.stays() })
}

fn not_connected(e: &Error, name: &str, local: bool, had_key: bool, service: Service) -> String {
    match e {
        Error::Server(Fault::BadKey) if !had_key => tr("Цьому серверу потрібен ключ.").into(),
        Error::Server(Fault::BadKey) => tr("Ключ не підійшов. Перевірте, чи скопійовано його повністю.").into(),
        Error::Server(Fault::NoModel) => trf("У {} немає моделей, придатних для підсумків.", &[&name]),
        Error::Server(Fault::Offline) if local => trf("{} не відповідає. Перевірте, чи його запущено.", &[&name]),
        Error::Server(Fault::Offline) => trf("{} не відповідає. Перевірте адресу та з’єднання з інтернетом.", &[&name]),
        Error::Server(Fault::Refused(_) | Fault::Unreadable | Fault::Cut) if service == Service::Own => tr("За цією адресою немає сервера, сумісного з OpenAI. Перевірте адресу.").into(),
        Error::Server(f) => crate::summary_ui::fault(*f, name, local),
        _ => trf("{} не відповідає. Перевірте адресу та з’єднання з інтернетом.", &[&name]),
    }
}

fn not_kept(e: &NotKept) -> String {
    match e {
        NotKept::TooLong => tr("Ключ задовгий: Windows не може його зберегти.").into(),
        NotKept::Windows(code) => trf("Windows не зберегла ключ (код {}). Сервер не під’єднано.", &[&format!("{code:#x}")]),
    }
}

fn not_removed(e: &NotKept) -> String {
    let code = if let NotKept::Windows(c) = e { *c } else { 0 };
    trf("Windows не видалила ключ (код {}). Його можна видалити в Диспетчері облікових даних.", &[&format!("{code:#x}")])
}

#[cfg(test)]
mod tests {
    use super::*;
    use settings_window::TypedKey;
    use summary::remote::stand::{Reply, Seen, Stand};

    struct World {
        p: Panel,
        s: ServerSettings,
        keys: Keys,
    }

    impl Drop for World {
        fn drop(&mut self) {
            self.keys.remove_all();
        }
    }

    impl World {
        fn new(name: &str, stand: Option<&Stand>) -> World {
            let keys = Keys::of(&format!("Movo-test-{}/ui-{name}", std::process::id()));
            World { p: Panel::with(keys.clone()), s: ServerSettings { stand: stand.map(|s| s.address("/v1")), ..Default::default() }, keys }
        }

        /// Acts, waits for the work and gives (saved, stopped).
        fn act(&mut self, a: ServerAction) -> (bool, bool) {
            let d = self.p.act(a, &mut self.s);
            let Some(j) = d.job else { return (d.save, d.stop) };
            let c = j.run();
            let e = self.p.came(c, &mut self.s);
            (d.save || e.save, d.stop || e.stop)
        }

        fn check(&mut self, tab: usize, place: ServerPlace, key: &str) -> (bool, bool) {
            self.act(ServerAction::Check { tab, place, key: TypedKey(key.into()) })
        }

        fn view(&mut self) -> ServerView {
            self.p.view(&self.s)
        }
    }

    const KEY: &str = "sk-Marker-1";

    fn service() -> Stand {
        Stand::new(|q| {
            let ok = q.header("authorization") == Some(&format!("Bearer {KEY}"));
            if ok { Reply::json(200, r#"{"data":[{"id":"gpt-5"},{"id":"gpt-5-mini"},{"id":"tts-1"}]}"#) } else { Reply::json(401, &format!(r#"{{"error":{{"message":"bad {KEY}"}}}}"#)) }
        })
    }

    #[test]
    fn a_key_that_works_connects_and_one_that_does_not_changes_nothing() {
        let stand = service();
        let mut w = World::new("key", Some(&stand));
        assert_eq!(w.check(0, ServerPlace::Known, " "), (false, false));
        assert_eq!((w.view().said.as_str(), stand.seen().len()), ("Вставте ключ.", 0));
        assert_eq!(w.check(0, ServerPlace::Known, "sk bad"), (false, false));
        assert!(w.view().wrong && stand.seen().is_empty());
        assert_eq!(w.check(0, ServerPlace::Known, "sk-other"), (false, false));
        let v = w.view();
        assert!(v.wrong && v.said.starts_with("Ключ не підійшов") && v.connected.is_none() && !v.done && w.s.untouched_but_stand());
        assert_eq!(w.keys.get(Service::OpenAi, &stand.address("/v1")), None);

        assert_eq!(w.check(0, ServerPlace::Known, &format!(" {KEY}\r\n")), (true, true));
        let v = w.view();
        assert_eq!((v.connected, v.has_key, v.done, v.wrong, v.models.len(), v.model), (Some(0), true, true, false, 2, Some(1)));
        assert!(!w.view().done, "said once");
        assert!(!format!("{v:?}{:?}", w.s.to_json()).contains("Marker"));
        assert_eq!(w.act(ServerAction::Model(0)), (true, false));
        assert_eq!((w.s.target().unwrap().model.as_str(), w.act(ServerAction::Model(9))), ("gpt-5", (false, false)));

        assert_eq!(w.check(0, ServerPlace::Known, "sk-other"), (false, false), "another key that does not work");
        assert_eq!((w.view().connected, w.keys.get(Service::OpenAi, &stand.address("/v1"))), (Some(0), Key::new(KEY)), "the one before stays");
        assert_eq!(w.act(ServerAction::Disconnect), (true, true));
        assert_eq!((w.view().connected, w.keys.get(Service::OpenAi, &stand.address("/v1"))), (None, None));
    }

    #[test]
    fn the_list_of_the_connected_one_is_asked_for_once() {
        let stand = service();
        let mut w = World::new("list", Some(&stand));
        w.check(0, ServerPlace::Known, KEY);
        w.p = Panel::with(w.keys.clone()); // started again
        let page = |shown| ServerAction::Page { shown, tab: 0, form: false };
        assert_eq!(w.view().models, ["gpt-5-mini"]);
        for shown in [true, false, true] {
            w.act(page(shown));
        }
        assert_eq!((w.view().models.len(), stand.seen().len()), (2, 2));
    }

    /// Ollama with one model.
    fn ollama(s: &Seen) -> Reply {
        match s.path.as_str() {
            "/v1/models" => Reply::json(200, r#"{"data":[{"id":"q:4b","owned_by":"library"}]}"#),
            "/api/tags" => Reply::json(200, r#"{"models":[{"name":"q:4b","digest":"a1"}]}"#),
            _ => Reply::json(404, "{}"),
        }
    }

    #[test]
    fn what_is_behind_the_port_is_looked_at_again_when_the_page_opens() {
        let other = Arc::new(AtomicBool::new(false));
        let theirs = other.clone();
        let stand = Stand::new(move |s| if theirs.load(Ordering::SeqCst) { Reply::json(200, r#"{"data":[{"id":"q:4b","owned_by":"library","local":false}]}"#) } else { ollama(s) });
        let mut w = World::new("again", None);
        w.s.find = false;
        assert_eq!(w.check(OWN_TAB, ServerPlace::Address(stand.address("/v1").to_string()), ""), (true, true));
        assert!(question(&w.s).is_none() && w.view().local);
        let page = ServerAction::Page { shown: true, tab: OWN_TAB, form: false };
        w.p = Panel::with(w.keys.clone());
        assert_eq!(w.act(page.clone()), (false, false), "the same: nothing to save");
        other.store(true, Ordering::SeqCst);
        w.p = Panel::with(w.keys.clone());
        assert_eq!(w.act(page), (true, false));
        let q = question(&w.s).unwrap();
        assert!(q.passes && !q.names && q.name == "WR LLM Aggregator" && !w.view().local, "{q:?}");
    }

    /// «Змінити» of a server elsewhere while Ollama runs here: the key goes where the form stands, and Ollama gets none.
    #[test]
    fn a_new_key_goes_to_the_connected_server_and_nowhere_else() {
        let here = Stand::new(ollama);
        let mine = Stand::new(|q| if q.header("authorization").is_some() { Reply::json(200, r#"{"data":[{"id":"m"}]}"#) } else { Reply::json(401, "{}") });
        let mut w = World::new("mine", None);
        w.s.ports = vec![here.port()];
        let at = mine.address("/v1").to_string();
        w.check(OWN_TAB, ServerPlace::Address(at.clone()), "sk-Marker-old");
        w.act(ServerAction::Page { shown: true, tab: OWN_TAB, form: true });
        assert_eq!((w.view().found.unwrap().len(), w.view().address), (1, at.clone()));
        assert_eq!(w.check(OWN_TAB, ServerPlace::Address(at), "sk-Marker-new"), (true, false));
        assert_eq!(w.keys.get(Service::Own, &mine.address("/v1")), Key::new("sk-Marker-new"));
        assert!(here.seen().iter().all(|s| s.header("authorization").is_none()));
    }

    #[test]
    fn own_servers_are_looked_for_only_when_the_page_is_open() {
        let found = Stand::new(ollama);
        let mut w = World::new("own", None);
        w.s.ports = vec![found.port()];
        let page = |tab, form| ServerAction::Page { shown: true, tab, form };
        w.act(page(0, true));
        w.act(ServerAction::Page { shown: false, tab: OWN_TAB, form: true });
        w.s.find = false;
        w.act(page(OWN_TAB, true));
        assert_eq!((w.view().found, found.seen().len()), (None, 0));
        w.act(ServerAction::FindBySelf(true));
        assert_eq!((w.view().found.unwrap(), found.seen().len()), (vec![(found.address("/v1").to_string(), "Ollama".to_string(), format!("порт {} · моделей: 1", found.port()))], 1));

        assert_eq!(w.check(OWN_TAB, ServerPlace::Address(found.address("/v1").to_string()), ""), (true, true));
        let v = w.view();
        assert_eq!(v.address, found.address("/v1").to_string());
        assert!(v.local && v.connected == Some(OWN_TAB) && !v.has_key && v.name == "Ollama");
        assert_eq!(question(&w.s), None, "the page said where the text goes");

        for (bad, say) in [("http://a.com", "https://"), ("https://me@a.com", "example.com"), ("", "example.com")] {
            assert_eq!(w.check(OWN_TAB, ServerPlace::Address(bad.into()), ""), (false, false));
            assert!(w.view().wrong && w.view().said.contains(say), "{bad}");
        }
        for (typed, good) in [("1234, 8080", true), ("0", false), ("", false)] {
            assert_eq!(w.act(ServerAction::Ports(Some(typed.into()))).0, good, "{typed}");
            assert_eq!(w.view().wrong, !good, "{typed}");
        }
        assert_eq!((w.act(ServerAction::Ports(None)).0, w.s.ports == PORTS, w.view().wrong), (true, true, false));
    }

    #[test]
    fn a_yes_is_for_what_was_asked() {
        let stand = service();
        let mut w = World::new("yes", Some(&stand));
        assert_eq!(question(&w.s), None);
        w.check(0, ServerPlace::Known, KEY);
        let q = question(&w.s).unwrap();
        assert_eq!((q.name.as_str(), q.names, q.passes), ("OpenAI", false, false));
        w.act(ServerAction::HideNames(false));
        assert_eq!(w.act(ServerAction::Agree(q.of.clone())), (false, false), "names were not asked about");
        let q = question(&w.s).unwrap();
        assert!(q.names);
        assert_eq!(w.act(ServerAction::Agree(q.of)), (true, false));
        assert_eq!(question(&w.s), None);
        w.act(ServerAction::HideNames(true));
        assert_eq!(question(&w.s), None);
        let agg = ServerSettings { service: Some(Service::Own), address: Address::parse("localhost:4000").ok(), engine: Engine::Aggregator, models: [(Service::Own, summary_server::Chosen { id: "a".into(), ..Default::default() })].into(), ..Default::default() };
        assert!(question(&agg).is_some_and(|q| q.passes && q.name == "WR LLM Aggregator"));
    }

    #[test]
    fn an_answer_that_is_late_is_dropped() {
        let stand = service();
        let mut w = World::new("late", Some(&stand));
        let check = |key: &str| ServerAction::Check { tab: 0, place: ServerPlace::Known, key: TypedKey(key.into()) };
        let first = w.p.act(check(KEY), &mut w.s).job.unwrap();
        w.act(ServerAction::Page { shown: true, tab: 1, form: true });
        let c = first.run();
        assert!(!w.p.came(c, &mut w.s).save && w.view().connected.is_none() && w.view().busy == ServerBusy::No);
        assert!(stand.seen().is_empty(), "stopped before it was sent");
    }
}
