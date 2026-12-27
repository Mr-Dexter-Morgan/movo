//! The matrix of `dev-docs/2026-12-27-summary-server-design.md`: every service against every answer, what was agreed to
//! and what the user does meanwhile. Stand-ins on 127.0.0.1; no real service is asked.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use records::{Line, Record, State, Who};
use serde_json::json;
use summary::compare::Kept;
use summary::remote::Times;
use summary::remote::models::{Engine, Listed, Models};
use summary::remote::stand::{Reply, Seen, Stand, chat, messages};
use summary::{Address, Error, Fault, Key, Service, Summary};

use crate::keys::Keys;
use crate::summaries::{ByServer, Failure, write_by_server};
use crate::summary_server::ServerSettings;

const KEY: &str = "sk-Marker-7f3a";
const NAME: &str = "Олена \"Л\" <b>";
const ODD: &str = "Ціна «5» \"six\" C:\\нова\\тека <b class=\"x\">\u{426}</b>";

static N: AtomicUsize = AtomicUsize::new(0);

/// A user with one record, one server and a settings folder.
struct World {
    dir: PathBuf,
    rec: Record,
    keys: Keys,
    settings: Arc<Mutex<ServerSettings>>,
    stop: Arc<AtomicBool>,
    /// long: a busy PC is no silent server
    silence: Duration,
}

impl Drop for World {
    fn drop(&mut self) {
        self.keys.remove_all();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl World {
    fn new(s: Service, key: bool, hide: bool, stand: &Stand, lines: usize) -> World {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("movo-matrix-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rec = records::create(&dir, std::time::SystemTime::now()).unwrap();
        rec.meta.state = State::Done;
        rec.meta.names = [("speaker:1".into(), NAME.into()), ("me".into(), "Вітя".into())].into();
        rec.save_meta().unwrap();
        let who = |i: usize| if i.is_multiple_of(2) { Who::Speaker(1) } else { Who::Me };
        let said: Vec<Line> = (0..lines).map(|i| Line { start: i as f64, end: None, who: who(i), text: format!("{ODD} {i}") }).collect();
        std::fs::write(rec.dir.join("record.md"), records::to_markdown("T", &said)).unwrap();
        let before = Summary { about: ODD.into(), of: "before".into(), ..Default::default() };
        before.save(&rec).unwrap();
        let mut set = ServerSettings { hide_names: hide, stand: (s != Service::Own).then(|| stand.address(if s == Service::Google { "/v1beta/openai" } else { "/v1" })), ..Default::default() };
        set.connect(s, Some(stand.address("/v1")), &Models::of(Engine::Unknown, vec![listed("м \"1\"")]));
        set.choose(&listed("м \"1\""));
        set.agree();
        let keys = Keys::of(&format!("Movo-test-{}/m{n}", std::process::id()));
        if key {
            keys.put(s, &set.target().unwrap().address, &Key::new(KEY).unwrap()).unwrap();
        }
        World { dir, rec, keys, settings: Arc::new(Mutex::new(set)), stop: Arc::default(), silence: Duration::from_secs(60) }
    }

    fn change(&self, f: impl FnOnce(&mut ServerSettings)) {
        f(&mut self.settings.lock().unwrap());
    }

    fn ask(&self, detailed: bool) -> Result<Kept, Error> {
        self.ask_told(detailed).map_err(|f| f.why)
    }

    fn ask_told(&self, detailed: bool) -> Result<Kept, Failure> {
        let (now, seen) = (self.settings.clone(), self.settings.clone());
        let times = Times { connect: Duration::from_secs(30), silence: self.silence };
        let by = ByServer { now: move || now.lock().unwrap().clone(), keys: self.keys.clone(), times, seen: Box::new(move |_, m| assert!(seen.lock().unwrap().seen(&m), "told only when it is not what it was")) };
        write_by_server(by, &self.rec.dir, detailed, self.stop.clone(), &|_| {})
    }

    fn file(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.rec.dir.join(name)).ok()
    }

    /// The settings are written where the records are, so one look covers all that is kept.
    fn no_key_anywhere(&self, cell: &str) {
        let text = serde_json::to_string_pretty(&self.settings.lock().unwrap().to_json()).unwrap();
        std::fs::write(self.dir.join("movo.json"), text).unwrap();
        let mut seen = 0;
        walk(&self.dir, &mut |p| {
            seen += 1;
            let b = std::fs::read(p).unwrap();
            assert!(!b.windows(6).any(|w| w == b"Marker"), "{cell}: the key is in {}", p.display());
        });
        assert!(seen >= 3, "{cell}: nothing was looked at");
    }
}

fn listed(id: &str) -> Listed {
    Listed { id: id.into(), name: id.into(), context: Some(100_000), output: None, stays: false }
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() { walk(&p, f) } else { f(&p) }
    }
}

/// (service, whether it has a key)
const SERVICES: [(Service, bool); 6] = [(Service::OpenAi, true), (Service::Google, true), (Service::OpenRouter, true), (Service::Claude, true), (Service::Own, true), (Service::Own, false)];

/// A name said by the model as it was told, a line that is there and one that is not.
fn good(who: &str) -> String {
    let point = |text: &str, line: u32| json!({ "text": text, "who": who, "due": "", "lines": [line] });
    json!({ "about": format!("{who}: {ODD}\u{202e}\u{7}"), "decisions": [], "tasks": [point("є", 1), point("немає", 99)], "questions": [] }).to_string()
}

fn stream(s: Service, text: &str) -> Reply {
    Reply::stream(if s == Service::Claude { messages(text, "end_turn") } else { chat(text, "stop") })
}

fn answers(s: Service, who: &str, elsewhere: &str) -> Vec<(&'static str, Reply, Result<(), Error>)> {
    let ok = good(who);
    let whole = match s {
        Service::Claude => json!({ "content": [{ "type": "text", "text": ok }], "stop_reason": "end_turn" }),
        _ => json!({ "choices": [{ "message": { "content": ok }, "finish_reason": "stop" }] }),
    };
    let echo = format!(r#"{{"error":{{"message":"Incorrect API key provided: {KEY}"}}}}"#);
    let part = String::from_utf8(stream(s, &ok).body).unwrap();
    let part = part[..part.len() / 2].rsplit_once("\n\n").unwrap().0.to_string() + "\n\n";
    vec![
        ("a good stream", stream(s, &ok), Ok(())),
        ("good without a stream", Reply::json(200, &whole.to_string()), Ok(())),
        ("401", Reply::json(401, &echo), Err(Fault::BadKey.into())),
        ("403", Reply::json(403, &echo), Err(Fault::Denied.into())),
        ("404", Reply::json(404, &echo), Err(Fault::NoModel.into())),
        ("429", Reply::json(429, &echo), Err(Fault::Limit.into())),
        ("500", Reply::json(500, &echo), Err(Fault::Down.into())),
        ("400 about nothing", Reply::json(400, &echo), Err(Fault::Refused(400).into())),
        ("a redirect", Reply { location: Some(elsewhere.into()), ..Reply::json(307, "") }, Err(Fault::Moved.into())),
        ("cut", Reply { cut: true, ..Reply::stream(part.clone()) }, Err(Fault::Cut.into())),
        ("silence", Reply { hold: true, ..Reply::stream(part) }, Err(if s == Service::Own { Error::Stopped } else { Fault::Slow.into() })),
        ("no JSON", stream(s, "На жаль, ні."), Err(Fault::Unreadable.into())),
        ("nothing in it", stream(s, r#"{"about":"","decisions":[],"tasks":[],"questions":[]}"#), Err(Fault::Unreadable.into())),
        ("2 MB", stream(s, &json!({ "about": "x".repeat(2 << 20) }).to_string()), Err(Fault::Unreadable.into())),
    ]
}

/// The key in its header, once, and nowhere else in what was sent.
fn key_in_its_place(q: &Seen, s: Service, key: bool, cell: &str) {
    let (name, value) = if s == Service::Claude { ("x-api-key", KEY.into()) } else { ("authorization", format!("Bearer {KEY}")) };
    assert_eq!(q.header(name), key.then_some(value.as_str()), "{cell}");
    let others = q.headers.iter().filter(|(k, _)| k != name).any(|(_, v)| v.contains("Marker"));
    assert!(!others && !q.body.contains("Marker") && !q.path.contains("Marker"), "{cell}: the key is where it should not be");
}

#[test]
fn every_service_every_answer_names_hidden_or_sent() {
    let elsewhere = Stand::new(|_| Reply::json(200, "{}"));
    let to = elsewhere.address("/v1").to_string();
    let cells = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for (s, key) in SERVICES {
            for hide in [true, false] {
                let (to, cells) = (&to, cells.clone());
                scope.spawn(move || {
                    let who = if hide { "Мовець 1" } else { NAME };
                    for (what, reply, want) in answers(s, who, to) {
                        let cell = format!("{s:?} key {key} hidden {hide}: {what}");
                        let stand = Stand::new(move |_| reply.clone());
                        let mut w = World::new(s, key, hide, &stand, 4);
                        if what == "silence" {
                            w.silence = Duration::from_secs(3);
                        }
                        let before = w.file("summary.json").unwrap();
                        if want == Err(Error::Stopped) {
                            // only the user ends it
                            let stop = w.stop.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_secs(8));
                                stop.store(true, Ordering::SeqCst);
                            });
                        }
                        let told = w.ask_told(false);
                        let r = told.clone().map_err(|f| f.why);
                        assert_eq!(r, want.clone().map(|()| Kept::Waits), "{cell}");
                        assert_eq!(stand.seen().iter().filter(|q| q.method == "POST").count(), 1, "{cell}: requests");
                        assert!(want == Err(Error::Stopped) || stand.seen().len() == 1, "{cell}: requests");
                        key_in_its_place(&stand.seen()[0], s, key, &cell);
                        let sent = stand.seen()[0].body.clone();
                        assert_eq!(sent.contains("Олена") || sent.contains("Вітя"), !hide, "{cell}: names");
                        assert!(sent.contains("Ціна «5»"), "{cell}");
                        assert_eq!(w.file("summary.json").unwrap(), before, "{cell}: the one before stays");
                        if want.is_ok() {
                            let new: serde_json::Value = serde_json::from_slice(&w.file("summary-new.json").unwrap()).unwrap();
                            assert_eq!(new["about"], format!("{NAME}: {ODD}"), "{cell}: today's name, nothing hidden");
                            assert_eq!((new["tasks"].as_array().unwrap().len(), &new["tasks"][0]["who"]), (1, &json!("speaker:1")), "{cell}");
                            assert_eq!((new["model"].as_str().unwrap().ends_with("/м \"1\""), new["by"].as_str().is_some_and(|b| !b.is_empty())), (true, true), "{cell}");
                        } else {
                            assert_eq!(w.file("summary-new.json"), None, "{cell}");
                            let told = crate::summary_ui::problem(&told.unwrap_err());
                            assert!(told.ends_with('.') && !told.contains("Marker"), "{cell}: {told}");
                        }
                        assert!(!format!("{r:?}").contains("Marker"), "{cell}");
                        w.no_key_anywhere(&cell);
                        cells.fetch_add(1, Ordering::SeqCst);
                    }
                });
            }
        }
    });
    assert!(elsewhere.seen().is_empty(), "nothing followed the redirect");
    assert_eq!(cells.load(Ordering::SeqCst), 6 * 2 * 14);
}

#[test]
fn a_refused_field_costs_one_more_request_and_no_consent_is_asked_twice() {
    for (s, field) in [(Service::OpenAi, "store"), (Service::Google, "response_format"), (Service::OpenRouter, "provider"), (Service::Claude, "output_config"), (Service::Own, "temperature")] {
        let stand = Stand::new(move |q| {
            if q.json().get(field).is_some() {
                return Reply::json(400, &json!({ "error": { "message": format!("{field}: not supported"), "param": field } }).to_string());
            }
            stream(s, &good("Мовець 1"))
        });
        let w = World::new(s, true, true, &stand, 4);
        for asked in [2, 3] {
            assert_eq!(w.ask(false), Ok(Kept::Waits), "{s:?}");
            assert_eq!(stand.seen().len(), asked, "{s:?}: learned once");
        }
        stand.seen().iter().for_each(|q| key_in_its_place(q, s, true, field));
    }
}

/// What was agreed to, before the user pressed the button.
#[test]
fn nothing_leaves_without_a_yes_for_exactly_this() {
    type Change = fn(&mut ServerSettings);
    let cases: [(&str, Change, Result<(), Fault>); 8] = [
        ("agreed", |_| {}, Ok(())),
        ("not asked yet", |s| s.consent = None, Err(Fault::NoConsent)),
        ("another origin", |s| s.consent.as_mut().unwrap().origin = "https://a.com".into(), Err(Fault::NoConsent)),
        ("another port", |s| s.consent.as_mut().unwrap().origin += "1", Err(Fault::NoConsent)),
        ("only for a program that keeps it here", |s| s.consent.as_mut().unwrap().local = true, Err(Fault::NoConsent)),
        ("names switched on after it", |s| (s.hide_names, s.consent.as_mut().unwrap().names) = (false, false), Err(Fault::NoConsent)),
        ("names switched off after it", |s| (s.hide_names, s.consent.as_mut().unwrap().names) = (true, true), Ok(())),
        ("disconnected", ServerSettings::disconnect, Err(Fault::NotConnected)),
    ];
    for (s, key) in SERVICES {
        for (what, change, want) in cases {
            let cell = format!("{s:?} key {key}: {what}");
            let stand = Stand::new(move |_| stream(s, &good("Мовець 1")));
            let w = World::new(s, key, true, &stand, 4);
            w.change(change);
            assert_eq!(w.ask(false), want.map(|()| Kept::Waits).map_err(Error::Server), "{cell}");
            assert_eq!(stand.seen().len(), usize::from(want.is_ok()), "{cell}: requests");
        }
    }
}

#[test]
fn a_key_given_for_another_address_is_no_key() {
    for (s, _) in SERVICES.into_iter().take(5) {
        let stand = Stand::new(move |_| stream(s, &good("Мовець 1")));
        let w = World::new(s, true, true, &stand, 4);
        w.keys.put(s, &Address::parse("https://a.com").unwrap(), &Key::new(KEY).unwrap()).unwrap();
        let r = w.ask(false);
        if s == Service::Own {
            assert_eq!(r, Ok(Kept::Waits));
            assert_eq!(stand.seen()[0].header("authorization"), None);
        } else {
            assert_eq!((r, stand.seen().len()), (Err(Fault::NoKey.into()), 0), "{s:?}");
        }
    }
}

#[test]
fn an_address_that_is_not_safe_is_never_asked() {
    let stand = Stand::new(|_| Reply::json(200, "{}"));
    for bad in ["http://192.168.1.5:1234/v1".to_string(), "http://a.com".into(), format!("http://me:pw@127.0.0.1:{}/v1", stand.port())] {
        let w = World::new(Service::Own, false, true, &stand, 4);
        w.change(|s| {
            let mut v = s.to_json();
            v["address"] = json!(bad);
            *s = ServerSettings::parse(&v).unwrap();
        });
        assert_eq!((w.ask(false), stand.seen().len()), (Err(Fault::NotConnected.into()), 0), "{bad}");
    }
}

#[test]
fn stopped_midway_it_ends_at_once_and_can_be_asked_again() {
    for (s, key) in SERVICES {
        let holds = AtomicBool::new(true);
        let stand = Stand::new(move |_| {
            let whole = stream(s, &good("Мовець 1"));
            if holds.swap(false, Ordering::SeqCst) { Reply { hold: true, ..Reply::stream(": ping\n\n".into()) } } else { whole }
        });
        let w = World::new(s, key, true, &stand, 4);
        let before = w.file("summary.json");
        std::thread::scope(|t| {
            let asked = t.spawn(|| w.ask(false));
            while stand.seen().is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
            w.stop.store(true, Ordering::SeqCst);
            assert_eq!(asked.join().unwrap(), Err(Error::Stopped), "{s:?}");
        });
        assert_eq!((w.file("summary.json"), w.file("summary-new.json"), stand.seen().len()), (before, None, 1), "{s:?}");
        w.stop.store(false, Ordering::SeqCst);
        assert_eq!((w.ask(false), stand.seen().len()), (Ok(Kept::Waits), 2), "{s:?}");
    }
}

/// A long talk in detail is many requests: what the user changes meanwhile holds from the next one on.
#[test]
fn changed_during_the_work_no_further_request_leaves() {
    type Change = fn(&mut ServerSettings);
    let cases: [(&str, Change, Fault); 4] = [
        ("disconnected", ServerSettings::disconnect, Fault::NotConnected),
        ("another model", |s| s.choose(&listed("інша")), Fault::NotConnected),
        ("the yes taken back", |s| s.consent = None, Fault::NoConsent),
        ("names hidden after all", |s| s.hide_names = true, Fault::NoConsent),
    ];
    for (s, key) in SERVICES {
        for (what, change, want) in cases {
            let settings: Arc<Mutex<Option<Arc<Mutex<ServerSettings>>>>> = Arc::default();
            let theirs = settings.clone();
            let stand = Stand::new(move |_| {
                change(&mut theirs.lock().unwrap().as_ref().unwrap().lock().unwrap());
                stream(s, &good(NAME))
            });
            let w = World::new(s, key, false, &stand, 200);
            *settings.lock().unwrap() = Some(w.settings.clone());
            let before = w.file("summary.json");
            assert_eq!(w.ask(true), Err(want.into()), "{s:?} {what}");
            assert_eq!((stand.seen().len(), w.file("summary.json")), (1, before), "{s:?} {what}");
        }
    }
}

/// An own server that kept the text here, as `(path) -> answer`; its settings are of Ollama with this model.
const HERE: &str = "м \"1\"";

fn ollama(tag: serde_json::Value) -> impl Fn(&Seen) -> Reply + Send + Sync + Clone {
    move |s: &Seen| {
        Reply::json(200, &match s.path.as_str() {
            "/v1/models" => json!({ "data": [{ "id": HERE, "owned_by": "library" }] }),
            "/api/tags" => json!({ "models": [tag] }),
            "/api/ps" => json!({ "models": [{ "name": HERE, "context_length": 9000 }] }),
            _ => return stream(Service::Own, &good(NAME)),
        }
        .to_string())
    }
}

fn at_home(stand: &Stand, lines: usize) -> World {
    let w = World::new(Service::Own, false, true, stand, lines);
    w.change(|s| {
        s.disconnect();
        s.connect(Service::Own, Some(stand.address("/v1")), &Models::of(Engine::Ollama, vec![Listed { stays: true, context: None, ..listed(HERE) }]));
        assert!(s.agreed() && s.stays() && !s.hides());
    });
    w
}

fn texts(stand: &Stand) -> usize {
    stand.seen().iter().filter(|q| q.method == "POST" && q.path == "/v1/chat/completions").count()
}

/// Who answers at the port when a summary is asked for, against who did when it was connected.
#[test]
fn before_a_summary_it_is_asked_whether_the_program_is_still_the_one() {
    type Answer = Arc<dyn Fn(&Seen) -> Reply + Send + Sync>;
    let tag = json!({ "name": HERE, "digest": "a1" });
    let list = |rows: serde_json::Value| -> Answer {
        let same = ollama(json!({ "name": HERE, "digest": "a1" }));
        Arc::new(move |s| if s.path == "/v1/models" { Reply::json(200, &json!({ "data": rows }).to_string()) } else { same(s) })
    };
    let same = ollama(tag.clone());
    let cases: Vec<(&str, Answer, Result<(), Fault>)> = vec![
        ("the same", Arc::new(same.clone()), Ok(())),
        ("an aggregator", list(json!([{ "id": HERE, "owned_by": "library", "local": true }])), Err(Fault::Changed)),
        ("another known program", list(json!([{ "id": HERE, "owned_by": "vllm" }])), Err(Fault::Changed)),
        ("nobody known", list(json!([{ "id": HERE }])), Err(Fault::Changed)),
        ("a row of another", list(json!([{ "id": HERE, "owned_by": "library" }, { "id": "x", "owned_by": "api.b.com" }])), Err(Fault::Changed)),
        ("the same words, not the same answer", Arc::new(move |s| if s.path == "/api/tags" { Reply::json(404, "{}") } else { same(s) }), Err(Fault::Changed)),
        ("the model is of a cloud now", Arc::new(ollama(json!({ "name": HERE, "digest": "a1", "remote_host": "https://a.com" }))), Err(Fault::Changed)),
        ("the model is gone", list(json!([{ "id": "x", "owned_by": "library" }])), Err(Fault::NoModel)),
        ("it wants a key now", Arc::new(|_| Reply::json(401, "{}")), Err(Fault::BadKey)),
    ];
    for (what, answer, want) in cases {
        let stand = Stand::new(move |s| answer(s));
        let w = at_home(&stand, 4);
        let before = w.file("summary.json");
        assert_eq!(w.ask(false), want.map(|()| Kept::Waits).map_err(Error::Server), "{what}");
        assert_eq!(texts(&stand), usize::from(want.is_ok()), "{what}: a text went out");
        assert!(want.is_ok() || !stand.seen().iter().any(|q| q.body.contains("Ціна")), "{what}");
        assert_eq!((w.file("summary.json"), w.file("summary-new.json").is_some()), (before, want.is_ok()), "{what}");
        let now = w.settings.lock().unwrap().clone();
        let over = matches!(want, Err(Fault::Changed | Fault::NoModel));
        assert_eq!((now.agreed(), now.consent.is_some(), now.hides()), (!over, !over, over), "{what}");
        assert_eq!(crate::server_ui::question(&now).is_some(), over, "{what}: asked anew");
        if over {
            assert_eq!(w.ask(false), Err(Fault::NoConsent.into()), "{what}: and not sent before the yes");
            assert_eq!(texts(&stand), 0, "{what}");
        }
    }
    let gone = Stand::new(|_| Reply::json(200, "{}"));
    let w = at_home(&gone, 4);
    drop(gone);
    let f = w.ask_told(false).unwrap_err();
    assert_eq!((&f.why, f.server.as_ref().unwrap()), (&Fault::Offline.into(), &("Ollama".to_string(), true)));
    // read after another one was connected
    w.change(|s| s.connect(Service::OpenAi, None, &Models::of(Engine::Unknown, vec![listed("gpt-5-mini")])));
    assert!(crate::summary_ui::problem(&f).starts_with("Ollama не відповідає. Перевірте, чи його запущено"));
    assert!(w.settings.lock().unwrap().target().is_some_and(|t| t.name == "OpenAI"));
}

/// How many questions an own server and a service get at once, and that each fits what the server has.
#[test]
fn an_own_server_gets_no_more_than_it_has_places_and_room_for() {
    let answer = |q: &Seen| {
        let user = q.json()["messages"][1]["content"].as_str().unwrap_or_default().to_string();
        let first: usize = user.split('.').next().and_then(|n| n.parse().ok()).unwrap_or(1);
        let a = if user.contains("into its topics") {
            let topics = [0, 40, 80, 120, 160].map(|n| json!({ "title": "т", "start": first + n }));
            json!({ "topics": topics })
        } else if user.contains("A note from this part") {
            json!({ "proof": "", "yes": 0, "kind": "promised", "note": { "text": "є", "who": "Я", "due": "" } })
        } else if user.contains("noted as open") {
            json!({ "open": [1] })
        } else {
            json!({ "about": "про все", "decisions": [], "tasks": [{ "text": format!("є {first}"), "who": "", "due": "", "lines": [first] }], "questions": [] })
        };
        stream(Service::Own, &a.to_string())
    };
    // (what the server is, tokens of its context, places) -> (questions at once, the context they have to fit)
    for (what, engine, tells, want) in [
        ("Ollama tells its size", Engine::Ollama, Some((9000, 9)), (1, 9000)),
        ("Ollama that does not", Engine::Ollama, None, (1, 4096)),
        ("llama.cpp with one place", Engine::LlamaCpp, Some((9000, 1)), (1, 9000)),
        ("llama.cpp with three", Engine::LlamaCpp, Some((9000, 3)), (3, 9000)),
        ("LM Studio that does not tell", Engine::LmStudio, None, (1, 4096)),
        ("nobody known", Engine::Unknown, None, (1, 4096)),
    ] {
        let now = Arc::new((AtomicUsize::new(0), AtomicUsize::new(0)));
        let count = now.clone();
        let stand = Stand::new(move |q| {
            if q.path != "/v1/chat/completions" || q.body.len() < 100 {
                let v = match (q.path.split('?').next().unwrap(), tells) {
                    ("/props", Some((n, places))) => json!({ "default_generation_settings": { "n_ctx": n }, "total_slots": places }),
                    ("/api/ps", Some((n, _))) => json!({ "models": [{ "name": HERE, "context_length": n }] }),
                    _ => json!({}),
                };
                return Reply::json(200, &v.to_string());
            }
            let n = count.0.fetch_add(1, Ordering::SeqCst) + 1;
            count.1.fetch_max(n, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            count.0.fetch_sub(1, Ordering::SeqCst);
            answer(q)
        });
        let w = World::new(Service::Own, false, true, &stand, 400);
        w.change(|s| {
            s.engine = engine;
            s.choose(&Listed { context: None, ..listed(HERE) });
            s.agree();
        });
        assert_eq!(w.ask(true), Ok(Kept::Waits), "{what}");
        assert_eq!(now.1.load(Ordering::SeqCst), want.0, "{what}: at once");
        let asked: Vec<_> = stand.seen().into_iter().filter(|q| q.body.contains("Ціна")).map(|q| q.json()).collect();
        assert!(asked.len() > 5, "{what}");
        for q in &asked {
            let letters: usize = q["messages"].as_array().unwrap().iter().map(|m| m["content"].as_str().unwrap().chars().count()).sum();
            let takes = letters / 2 + q["max_tokens"].as_u64().unwrap() as usize;
            assert!(takes <= want.1, "{what}: {takes}");
        }
        for n in 1..=400 {
            let line = format!("{n}. ");
            assert!(asked.iter().any(|q| q["messages"][1]["content"].as_str().is_some_and(|c| c.starts_with(&line) || c.contains(&format!("\n{line}")))), "{what}: line {n} was not read");
        }
    }
}

/// Refused as too long: once more in smaller parts, and only once.
#[test]
fn too_long_is_tried_once_more_in_smaller_parts() {
    for (s, key) in SERVICES {
        for always in [false, true] {
            let stand = Stand::new(move |q| {
                if always || q.body.chars().count() > 20_000 {
                    return Reply::json(400, r#"{"error":{"message":"This model's maximum context length is 4096 tokens"}}"#);
                }
                let topics = q.body.contains("into its topics");
                stream(s, &if topics { json!({ "topics": [{ "title": "т", "start": 1 }] }).to_string() } else { good("Мовець 1") })
            });
            let w = World::new(s, key, true, &stand, 400);
            let r = w.ask(false);
            if always {
                assert_eq!((r, stand.seen().len()), (Err(Fault::TooLong.into()), 2), "{s:?}");
            } else {
                assert_eq!(r, Ok(Kept::Waits), "{s:?}");
                assert_eq!(stand.seen().iter().filter(|q| q.body.chars().count() > 20_000).count(), 1, "{s:?}");
            }
        }
    }
}
