//! What a server of the user's own is: whether the texts it gets stay in it, and what its model takes. Decided here for
//! connecting, for the settings page and before each summary. No text of the user's goes with these requests.
//!
//! The words of a list may be copied by any program, so «stays» also needs the answer only that program gives.

use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::models::{Asker, Engine, Models, size};
use super::{Target, Times, wire};
use crate::{Error, Fault, Key};

/// What is counted on when nothing tells: Ollama and LM Studio begin with it, and Ollama cuts a longer question
/// without a word.
pub const CAREFUL: usize = 4096;
/// The most questions at once, however many places there are.
const PLACES: u64 = 4;

/// How a server takes the questions, as it is now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ready {
    /// none: it does not tell
    pub context: Option<usize>,
    pub places: usize,
}

/// The program all rows speak of; `true`: all of them do.
pub(super) fn engine(rows: &[Value]) -> (Engine, bool) {
    let named = |r: &Value| match r["owned_by"].as_str()?.to_lowercase().as_str() {
        "llamacpp" => Some(Engine::LlamaCpp),
        "organization_owner" => Some(Engine::LmStudio),
        "library" => Some(Engine::Ollama),
        "koboldcpp" => Some(Engine::KoboldCpp),
        "vllm" => Some(Engine::Vllm),
        "user" => Some(Engine::TextGen),
        _ => None,
    };
    if rows.iter().any(|r| !r["local"].is_null()) {
        return (Engine::Aggregator, true);
    }
    let first = rows.iter().find_map(named).unwrap_or(Engine::Unknown);
    (first, rows.iter().all(|r| named(r) == Some(first)))
}

fn asked(r: Result<Value, Error>) -> Result<Value, Error> {
    match r {
        Err(Error::Stopped) => Err(Error::Stopped),
        r => Ok(r.unwrap_or_default()),
    }
}

/// `n` is the model `id`, as Ollama writes it too.
fn same(n: &Value, id: &str) -> bool {
    n.as_str().is_some_and(|n| n == id || n.strip_suffix(":latest") == Some(id))
}

fn row<'a>(v: &'a Value, list: &str, names: &[&str], id: &str) -> Option<&'a Value> {
    v[list].as_array()?.iter().find(|r| names.iter().any(|k| same(&r[*k], id)))
}

/// Asks for what only `m.engine` answers, keeps the answer and marks the models that stay in it.
pub(super) fn confirm(m: &mut Models, a: &Asker) -> Result<(), Error> {
    let path = match m.engine {
        Engine::LlamaCpp => "/props",
        Engine::LmStudio => "/api/v0/models",
        Engine::Ollama => "/api/tags",
        Engine::KoboldCpp => "/api/extra/version",
        Engine::Vllm => "/version",
        Engine::TextGen => "/v1/internal/model/info",
        Engine::Aggregator | Engine::Unknown => return Ok(()),
    };
    m.sign = asked(a.get(a.address.root(path), crate::Service::Own))?;
    for l in &mut m.models {
        l.stays = stays(m.engine, &m.sign, &l.id);
    }
    Ok(())
}

fn stays(engine: Engine, sign: &Value, id: &str) -> bool {
    match engine {
        Engine::LlamaCpp => sign["default_generation_settings"].is_object() && (sign["total_slots"].is_u64() || sign["role"] == "router"),
        Engine::LmStudio => row(sign, "data", &["id"], id).is_some_and(|r| r["state"].is_string()),
        // a model that runs in its cloud, or on another server of Ollama, has the address of it
        Engine::Ollama => !id.ends_with("cloud") && row(sign, "models", &["name", "model"], id).is_some_and(|r| r["digest"].is_string() && r["remote_host"].as_str().is_none_or(str::is_empty)),
        Engine::KoboldCpp => sign["result"].as_str().is_some_and(|r| r.eq_ignore_ascii_case("koboldcpp")),
        Engine::Vllm => sign["version"].is_string(),
        Engine::TextGen => sign["model_name"].is_string(),
        Engine::Aggregator | Engine::Unknown => false,
    }
}

/// A name inside a query.
fn quoted(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// What the model takes now; one that is not loaded is loaded first. `known`: what `models` has just found.
pub fn ready(t: &Target, engine: Engine, known: Option<&Models>, key: Option<&Key>, times: Times, stop: &AtomicBool) -> Result<Ready, Error> {
    // a big model takes its time to load
    let a = Asker { address: &t.address, key, stop, times, patient: true };
    let get = |path: &str| asked(a.get(t.address.root(path), t.service));
    let send = |url: String, body: Value| asked(a.send(url, wire::headers(t.service, key), Some(body.to_string())));
    let sign = known.map(|k| &k.sign);
    let one = |context| Ready { context, places: 1 };
    Ok(match engine {
        Engine::LlamaCpp => {
            let of = |v: &Value| Ready { context: size(&v["default_generation_settings"]["n_ctx"]), places: v["total_slots"].as_u64().unwrap_or(1).clamp(1, PLACES) as usize };
            match sign.map(of).filter(|r| r.context.is_some()) {
                Some(r) => r,
                // one that has many models loads the one it is asked about
                None => of(&get(&format!("/props?model={}", quoted(&t.model)))?),
            }
        }
        Engine::KoboldCpp => one(size(&get("/api/v1/config/max_context_length")?["value"])),
        Engine::LmStudio => {
            let of = |v: &Value| row(v, "data", &["id"], &t.model).and_then(|r| size(&r["loaded_context_length"]));
            let mut n = match sign.and_then(of) {
                Some(n) => Some(n),
                None => of(&get("/api/v0/models")?),
            };
            if n.is_none() {
                // it loads a model for its first question, and lets it go later by its own settings
                send(t.address.at("/chat/completions"), json!({ "model": t.model, "messages": [{ "role": "user", "content": "1" }], "max_tokens": 1 }))?;
                n = of(&get("/api/v0/models")?);
            }
            if n.is_none() {
                // the same in its newer form
                let v = get("/api/v1/models")?;
                let loaded = |r: &Value| r["loaded_instances"].as_array().into_iter().flatten().filter_map(|i| size(&i["config"]["context_length"])).min();
                n = row(&v, "models", &["key"], &t.model).and_then(loaded);
            }
            one(n)
        }
        // a cloud has its own size, and nothing is to be loaded here
        Engine::Ollama if t.model.ends_with("cloud") => one(None),
        Engine::Ollama => {
            let of = |v: Value| row(&v, "models", &["name", "model"], &t.model).and_then(|r| size(&r["context_length"]));
            match of(get("/api/ps")?) {
                Some(n) => one(Some(n)),
                None => {
                    send(t.address.root("/api/generate"), json!({ "model": t.model, "stream": false }))?;
                    one(of(get("/api/ps")?))
                }
            }
        }
        Engine::Vllm | Engine::TextGen | Engine::Aggregator | Engine::Unknown => one(None),
    })
}

/// Whether a server that kept `t` to itself still does, by what it says now.
pub fn still(t: &Target, before: Engine, now: &Models) -> Result<(), Fault> {
    match now.models.iter().find(|m| m.id == t.model) {
        Some(m) if m.stays && now.engine == before => Ok(()),
        None if now.engine == before => Err(Fault::NoModel),
        _ => Err(Fault::Changed),
    }
}
