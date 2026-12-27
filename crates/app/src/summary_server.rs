//! The server that makes summaries, as the user set it up, and the only place that says whether a text may go to it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use summary::remote::find::PORTS;
use summary::remote::models::{Engine, Listed, MODEL, Models};
use summary::remote::{Gate, Target};
use summary::{Address, Fault, Key, Service};

use crate::keys::Keys;

const MOST_PORTS: usize = 20;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chosen {
    pub id: String,
    pub context: Option<usize>,
    pub output: Option<usize>,
    /// it ran in the program itself when it was last looked at (`Listed::stays`)
    pub stays: bool,
}

impl Chosen {
    fn of(m: &Listed) -> Chosen {
        Chosen { id: m.id.clone(), context: m.context, output: m.output, stays: m.stays }
    }
}

/// What the user agreed to: texts of records go to this origin.
#[derive(Clone, Debug, PartialEq)]
pub struct Consent {
    pub origin: String,
    /// with the speakers' names
    pub names: bool,
    /// to a program that keeps them on this PC, no further
    pub local: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServerSettings {
    /// none: nothing is connected
    pub service: Option<Service>,
    /// of `Own`, and the program that answered there
    pub address: Option<Address>,
    pub engine: Engine,
    pub models: BTreeMap<Service, Chosen>,
    pub hide_names: bool,
    /// look for servers on this PC when the page is open
    pub find: bool,
    pub ports: Vec<u16>,
    pub consent: Option<Consent>,
    /// the object as read: what this version does not know stays
    pub(crate) doc: Map<String, Value>,
    /// a stand-in for the service
    #[cfg(test)]
    pub stand: Option<Address>,
}

impl Default for ServerSettings {
    fn default() -> ServerSettings {
        ServerSettings { service: None, address: None, engine: Engine::Unknown, models: BTreeMap::new(), hide_names: true, find: true, ports: PORTS.to_vec(), consent: None, doc: Map::new(), #[cfg(test)] stand: None }
    }
}

/// Repeats dropped, the order kept; none when one is no port, or there are none or too many.
pub fn ports(typed: &str) -> Option<Vec<u16>> {
    let mut out: Vec<u16> = vec![];
    for p in typed.split([',', ' ', ';']).filter(|p| !p.is_empty()) {
        let p = p.parse().ok().filter(|p| *p > 0)?;
        if !out.contains(&p) {
            out.push(p);
        }
    }
    (1..=MOST_PORTS).contains(&out.len()).then_some(out)
}

fn size(v: &Value) -> Option<usize> {
    v.as_u64().filter(|n| *n > 0).and_then(|n| usize::try_from(n).ok())
}

impl ServerSettings {
    /// None: it is no object. A wrong value inside takes its default and the rest stays.
    pub fn parse(v: &Value) -> Option<ServerSettings> {
        let doc = v.as_object()?.clone();
        let mut s = ServerSettings::default();
        let text = |v: &Value| v.as_str().map(str::to_string);
        s.service = v["service"].as_str().and_then(Service::of);
        s.address = v["address"].as_str().and_then(|a| Address::parse(a).ok());
        s.engine = Engine::named(v["engine"].as_str().unwrap_or_default());
        for service in Service::ALL {
            let m = &v["models"][service.id()];
            if let Some(id) = text(&m["id"]).filter(|i| !i.is_empty() && i.chars().count() <= MODEL) {
                s.models.insert(service, Chosen { id, context: size(&m["context"]), output: size(&m["output"]), stays: m["stays"] == true });
            }
        }
        s.hide_names = v["hide_names"].as_bool().unwrap_or(true);
        s.find = v["find"].as_bool().unwrap_or(true);
        let list = v["ports"].as_array().map(|a| a.iter().map(Value::to_string).collect::<Vec<_>>().join(","));
        s.ports = list.and_then(|p| ports(&p)).unwrap_or(PORTS.to_vec());
        let c = &v["consent"];
        s.consent = text(&c["origin"]).map(|origin| Consent { origin, names: c["names"] == true, local: c["local"] != false });
        s.doc = doc;
        Some(s)
    }

    pub fn to_json(&self) -> Value {
        let mut m = self.doc.clone();
        let models: Map<String, Value> = self.models.iter().map(|(s, c)| (s.id().into(), json!({ "id": c.id, "context": c.context, "output": c.output, "stays": c.stays }))).collect();
        let known = [
            ("v", json!(1)),
            ("service", json!(self.service.map(Service::id))),
            ("address", json!(self.address.as_ref().map(Address::to_string))),
            ("engine", json!(self.engine.name())),
            ("models", Value::Object(models)),
            ("hide_names", json!(self.hide_names)),
            ("find", json!(self.find)),
            ("ports", json!(self.ports)),
            ("consent", json!(self.consent.as_ref().map(|c| json!({ "origin": c.origin, "names": c.names, "local": c.local })))),
        ];
        for (k, v) in known {
            m.insert(k.into(), v);
        }
        Value::Object(m)
    }

    /// Nothing was ever changed: the file needs no such field.
    pub fn untouched(&self) -> bool {
        *self == ServerSettings::default()
    }

    /// The address of a service; `Own`: the one the user gave.
    pub fn place(&self, s: Service) -> Option<Address> {
        #[cfg(test)]
        if let Some(a) = &self.stand {
            return Some(a.clone());
        }
        s.address().or_else(|| self.address.clone())
    }

    #[cfg(test)]
    pub fn untouched_but_stand(&self) -> bool {
        ServerSettings { stand: None, ..self.clone() }.untouched()
    }

    /// Where texts would go and to which model; none: not connected.
    pub fn target(&self) -> Option<Target> {
        let service = self.service?;
        let address = self.place(service)?;
        let m = self.models.get(&service)?;
        let name = service.name().or_else(|| self.engine.name()).map_or_else(|| address.host(), str::to_string);
        Some(Target { service, name, address, model: m.id.clone(), context: m.context.unwrap_or(service.usual_context()), output: m.output, places: service.usual_places() })
    }

    /// The server is a program on this PC that sends nothing on.
    pub fn stays(&self) -> bool {
        self.target().is_some_and(|t| t.service == Service::Own && t.address.local()) && self.models.get(&Service::Own).is_some_and(|m| m.stays)
    }

    /// The server gets «Мовець 1» in place of names.
    pub fn hides(&self) -> bool {
        self.hide_names && !self.stays()
    }

    /// The user agreed to what would be sent now.
    pub fn agreed(&self) -> bool {
        let Some(t) = self.target() else { return false };
        self.consent.as_ref().is_some_and(|c| c.origin == t.address.origin() && (c.names || self.hides()) && (!c.local || self.stays()))
    }

    /// The user says yes to what would be sent now.
    pub fn agree(&mut self) {
        self.consent = self.target().map(|t| Consent { origin: t.address.origin(), names: !self.hides(), local: self.stays() });
    }

    /// A server that answered. One that keeps texts on this PC needs no more words: the page said where they go.
    pub fn connect(&mut self, service: Service, address: Option<Address>, found: &Models) {
        self.service = Some(service);
        if service == Service::Own {
            (self.address, self.engine) = (address, found.engine);
        }
        let before = self.models.remove(&service).map(|c| c.id);
        let same = found.models.iter().find(|m| Some(&m.id) == before.as_ref());
        if let Some(m) = same.or_else(|| service.suggested(&found.models)) {
            self.choose(m);
        }
    }

    pub fn choose(&mut self, m: &Listed) {
        let Some(s) = self.service else { return };
        self.models.insert(s, Chosen::of(m));
        if self.stays() && !self.agreed() {
            self.agree();
        }
    }

    /// What the connected own server says of itself now, asked by the page or before a summary; true: it is not what it
    /// was. A yes given because the text stays here ends with that.
    pub fn seen(&mut self, found: &Models) -> bool {
        let before = self.clone();
        if self.service == Some(Service::Own) {
            self.engine = found.engine;
            if let Some(c) = self.models.get_mut(&Service::Own) {
                *c = match found.models.iter().find(|m| m.id == c.id) {
                    Some(m) => Chosen::of(m),
                    None => Chosen { stays: false, ..c.clone() },
                };
            }
            if self.consent.as_ref().is_some_and(|c| c.local) && (self.engine != before.engine || !self.stays()) {
                self.consent = None;
            }
        }
        *self != before
    }

    /// Back to nothing connected; what the user prefers stays.
    pub fn disconnect(&mut self) {
        if let Some(s) = self.service.take() {
            self.models.remove(&s);
        }
        (self.address, self.engine, self.consent) = (None, Engine::Unknown, None);
    }
}

/// What the worker goes by: the settings of this moment, not of when the summary was asked for.
static NOW: Mutex<Option<ServerSettings>> = Mutex::new(None);

pub fn set(s: &ServerSettings) {
    *NOW.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.clone());
}

pub fn now() -> ServerSettings {
    NOW.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

type Seen = Box<dyn Fn(Address, Models) + Send>;

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// `f` hears what an own server turned out to be before a summary, when it is not what it was.
pub fn on_seen(f: impl Fn(Address, Models) + Send + 'static) {
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
}

pub fn tell_seen(t: &Target, m: Models) {
    if let Some(f) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        f(t.address.clone(), m);
    }
}

/// Whether this may be sent to `t`, and the key for it. `hidden`: the names are not in it.
pub fn allow(now: &ServerSettings, keys: &Keys, t: &Target, hidden: bool) -> Result<Option<Key>, Fault> {
    let same = now.target().is_some_and(|n| (n.service, n.address.origin(), &n.model) == (t.service, t.address.origin(), &t.model));
    if !same {
        return Err(Fault::NotConnected);
    }
    if !now.agreed() || now.hides() && !hidden {
        return Err(Fault::NoConsent);
    }
    match keys.get(t.service, &t.address) {
        None if t.service != Service::Own => Err(Fault::NoKey),
        k => Ok(k),
    }
}

pub fn gate(now: impl Fn() -> ServerSettings + Send + Sync + 'static, keys: Keys, hidden: bool) -> Gate {
    Arc::new(move |t| allow(&now(), &keys, t, hidden))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Of a known program; a model whose name ends in «cloud» runs elsewhere.
    fn found(engine: Engine, ids: &[&str]) -> Models {
        let known = !matches!(engine, Engine::Aggregator | Engine::Unknown);
        Models::of(engine, ids.iter().map(|i| Listed { id: i.to_string(), name: i.to_string(), context: Some(1000), output: None, stays: known && !i.ends_with("cloud") }).collect())
    }

    fn own(address: &str, engine: Engine, model: &str) -> ServerSettings {
        let mut s = ServerSettings::default();
        s.connect(Service::Own, Address::parse(address).ok(), &found(engine, &[model]));
        s
    }

    #[test]
    fn ports_are_read_as_a_person_writes_them() {
        assert_eq!(ports(" 1234, 8080;1234 5000 "), Some(vec![1234, 8080, 5000]));
        for bad in ["", " , ", "0", "65536", "12a", "-1", "1.5"] {
            assert_eq!(ports(bad), None, "{bad}");
        }
        assert_eq!(ports(&(1..=21).map(|n| n.to_string()).collect::<Vec<_>>().join(",")), None);
    }

    #[test]
    fn the_settings_come_back_as_they_were_and_a_wrong_value_spoils_nothing_else() {
        let odd = "м \"1\" 'x' \\ <b a=\"1\">";
        let mut s = own("https://a.com/x", Engine::Unknown, odd);
        (s.hide_names, s.find, s.ports) = (false, false, vec![5, 6]);
        s.agree();
        let mut v = s.to_json();
        v["later"] = json!({ "x": odd });
        let back = ServerSettings::parse(&v).unwrap();
        assert_eq!((back.to_json(), back.target(), back.agreed()), (v.clone(), s.target(), true));
        assert_eq!(back.target().unwrap().model, odd);
        for (field, bad, check) in [
            ("service", json!("azure"), (|s| s.target().is_none() && s.address.is_some()) as fn(&ServerSettings) -> bool),
            ("address", json!("https://me@a.com"), |s| s.target().is_none() && !s.find),
            ("ports", json!([1, "x"]), |s| s.ports == PORTS && s.target().is_some()),
            ("hide_names", json!("no"), |s| s.hide_names && s.agreed()),
            ("models", json!([1]), |s| s.target().is_none()),
            ("consent", json!({ "origin": 5 }), |s| !s.agreed() && s.target().is_some()),
        ] {
            let mut v = v.clone();
            v[field] = bad;
            let s = ServerSettings::parse(&v).unwrap();
            assert!(check(&s) && s.to_json()["later"]["x"] == odd, "{field}: {s:?}");
        }
        assert_eq!(ServerSettings::parse(&json!("x")), None);
        assert!(ServerSettings::default().untouched() && ServerSettings::parse(&json!({})).unwrap().untouched());
    }

    /// Every server against what was agreed to before and what is sent now.
    #[test]
    fn a_yes_holds_for_what_was_asked_and_nothing_wider() {
        let mut cloud = own("https://a.com", Engine::Unknown, "m");
        assert!(!cloud.agreed() && cloud.hides());
        cloud.agree();
        assert!(cloud.agreed());
        cloud.hide_names = false;
        assert!(!cloud.agreed(), "names were not agreed to");
        cloud.agree();
        cloud.hide_names = true;
        assert!(cloud.agreed(), "less than agreed to");
        cloud.address = Address::parse("https://a.com/other").ok();
        assert!(cloud.agreed(), "the same origin");
        for other in ["https://b.com", "https://a.com:444", "http://localhost"] {
            cloud.address = Address::parse(other).ok();
            assert!(!cloud.agreed(), "{other}");
        }

        let mut home = own("http://127.0.0.1:11434", Engine::Ollama, "q:4b");
        assert!(home.agreed() && !home.hides(), "it stays here, and the page said so");
        home.choose(&found(Engine::Ollama, &["big:120b-cloud"]).models[0]);
        assert!(!home.agreed() && home.hides(), "this model runs in a cloud");
        for engine in [Engine::Aggregator, Engine::Unknown] {
            assert!(!own("http://127.0.0.1:4000", engine, "m").agreed(), "{engine:?} may send it on");
        }
        assert!(!own("https://a.com", Engine::Ollama, "m").agreed(), "not on this PC");
        home.disconnect();
        assert!(home.target().is_none() && home.consent.is_none() && home.models.is_empty());
    }

    #[test]
    fn a_yes_for_what_stays_here_ends_when_it_does_not() {
        for (what, now, holds, stays) in [
            ("the same", found(Engine::Ollama, &["q", "x"]), true, true),
            ("another program that keeps it", found(Engine::LmStudio, &["q"]), false, true),
            ("an aggregator", found(Engine::Aggregator, &["q"]), false, false),
            ("nobody known", found(Engine::Unknown, &["q"]), false, false),
            ("without the model", found(Engine::Ollama, &["x"]), false, false),
        ] {
            let mut s = own("http://127.0.0.1:11434", Engine::Ollama, "q");
            s.seen(&now);
            assert_eq!((s.agreed(), s.stays(), !s.hides()), (holds, stays, stays), "{what}");
            assert_eq!(s.consent.is_some(), holds, "{what}: it does not come back with the program");
            // asked and agreed to anew, it is a yes for whatever is there
            s.agree();
            assert!(s.agreed() && !s.seen(&now), "{what}");
        }
        let mut wide = own("http://127.0.0.1:4000", Engine::Aggregator, "q");
        wide.agree();
        wide.seen(&found(Engine::Unknown, &["q"]));
        assert!(wide.agreed(), "it was said that the text may go on");
    }

    #[test]
    fn a_model_chosen_before_stays_while_the_server_has_it() {
        let mut s = own("https://a.com", Engine::Unknown, "b");
        s.connect(Service::Own, s.address.clone(), &found(Engine::Unknown, &["a", "b"]));
        assert_eq!(s.target().unwrap().model, "b");
        s.connect(Service::Own, s.address.clone(), &found(Engine::Unknown, &["c"]));
        assert_eq!(s.target().unwrap().model, "c");
        s.connect(Service::OpenRouter, None, &found(Engine::Unknown, &["x/y"]));
        assert!(s.target().is_none(), "of hundreds the user chooses");
    }
}
