//! The models a server has: asked to check a key and to choose one. No text of the user's goes with it.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::{Target, Times, http, refusal, wire};
use crate::{Address, Error, Fault, Key, Service};

#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: String,
    /// as the service calls it; the id when it does not
    pub name: String,
    pub context: Option<usize>,
    pub output: Option<usize>,
}

/// A program that runs models, by what it says of itself in its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    LlamaCpp,
    LmStudio,
    Ollama,
    KoboldCpp,
    Vllm,
    TextGen,
    /// sends questions on to others
    Aggregator,
    Unknown,
}

impl Engine {
    /// None: not known.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Engine::LlamaCpp => "llama.cpp",
            Engine::LmStudio => "LM Studio",
            Engine::Ollama => "Ollama",
            Engine::KoboldCpp => "KoboldCpp",
            Engine::Vllm => "vLLM",
            Engine::TextGen => "text-generation-webui",
            Engine::Aggregator => "WR LLM Aggregator",
            Engine::Unknown => return None,
        })
    }

    /// By its name; anything else is not known.
    pub fn named(name: &str) -> Engine {
        use Engine::*;
        [LlamaCpp, LmStudio, Ollama, KoboldCpp, Vllm, TextGen, Aggregator].into_iter().find(|e| e.name() == Some(name)).unwrap_or(Unknown)
    }

    /// The model runs in the program itself: what it is asked goes no further.
    pub fn keeps(self, model: &str) -> bool {
        match self {
            Engine::Aggregator | Engine::Unknown => false,
            Engine::Ollama => !model.ends_with("cloud"),
            _ => true,
        }
    }

    fn of(rows: &[Value]) -> Engine {
        let named = |r: &Value| match r["owned_by"].as_str()?.to_lowercase().as_str() {
            "llamacpp" => Some(Engine::LlamaCpp),
            "organization_owner" => Some(Engine::LmStudio),
            "library" => Some(Engine::Ollama),
            "koboldcpp" => Some(Engine::KoboldCpp),
            "vllm" => Some(Engine::Vllm),
            "user" => Some(Engine::TextGen),
            _ => None,
        };
        if rows.iter().any(|r| r["local"].is_boolean()) {
            return Engine::Aggregator;
        }
        rows.iter().find_map(named).unwrap_or(Engine::Unknown)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Models {
    pub engine: Engine,
    pub models: Vec<Listed>,
}

const TIMES: Times = Times { connect: Duration::from_secs(10), silence: Duration::from_secs(30) };

pub(super) struct Asker<'a> {
    pub address: &'a Address,
    pub key: Option<&'a Key>,
    pub stop: &'a AtomicBool,
    pub times: Times,
}

impl Asker<'_> {
    pub fn get(&self, url: String, s: Service) -> Result<Value, Error> {
        self.send(url, wire::headers(s, self.key), None)
    }

    fn send(&self, url: String, headers: Vec<(&'static str, Zeroizing<String>)>, body: Option<String>) -> Result<Value, Error> {
        let mut said = None;
        let call = http::Call { url, headers, body, local: self.address.local() };
        let refused = http::run(call, self.times, self.stop, &mut |s| {
            if let http::Said::Whole(b) = s {
                said = Some(serde_json::from_str(&b).map_err(|_| Fault::Unreadable)?);
            }
            Ok(true)
        })?;
        match refused {
            // no model was named here: the address is not the right one
            Some(r) => Err(match refusal::fault(&r) {
                Fault::NoModel => Fault::Refused(r.status),
                f => f,
            }.into()),
            None => said.ok_or(Error::Server(Fault::Unreadable)),
        }
    }
}

fn size(v: &Value) -> Option<usize> {
    v.as_u64().filter(|n| *n > 0).and_then(|n| usize::try_from(n).ok())
}

/// The models of a server that can make a summary, in its order; it takes the key, or the error says why not.
pub fn models(s: Service, address: &Address, key: Option<&Key>, stop: &AtomicBool) -> Result<Models, Error> {
    let a = Asker { address, key, stop, times: TIMES };
    list(s, &a)
}

pub(super) fn list(s: Service, a: &Asker) -> Result<Models, Error> {
    let mut engine = Engine::Unknown;
    let listed = match s {
        Service::OpenAi => chosen(rows(&a.get(a.address.at("/models"), s)?, "data")?, |id| talks(id)),
        Service::Google => google(a)?,
        Service::OpenRouter => {
            // the list is for everybody: only this tells whether the key is taken
            a.get(a.address.at("/key"), s)?;
            let all = rows(&a.get(a.address.at("/models"), s)?, "data")?;
            let can = |r: &Value| r["supported_parameters"].as_array().is_some_and(|p| p.iter().any(|x| x == "structured_outputs"));
            all.iter().filter(|r| can(r)).filter_map(|r| {
                Some(Listed { id: id(r)?, name: r["name"].as_str().or(r["id"].as_str())?.into(), context: size(&r["context_length"]), output: size(&r["top_provider"]["max_completion_tokens"]) })
            }).collect()
        }
        Service::Claude => {
            let all = rows(&a.get(a.address.at("/models?limit=1000"), s)?, "data")?;
            all.iter().filter(|r| r["capabilities"]["structured_outputs"]["supported"] != false).filter_map(|r| {
                Some(Listed { id: id(r)?, name: r["display_name"].as_str().or(r["id"].as_str())?.into(), context: size(&r["max_input_tokens"]), output: size(&r["max_tokens"]) })
            }).collect()
        }
        Service::Own => {
            let all = rows(&a.get(a.address.at("/models"), s)?, "data")?;
            engine = Engine::of(&all);
            chosen(all, |id| !id.to_lowercase().contains("embed"))
        }
    };
    if listed.is_empty() { Err(Fault::NoModel.into()) } else { Ok(Models { engine, models: listed }) }
}

fn rows(v: &Value, field: &str) -> Result<Vec<Value>, Error> {
    v[field].as_array().cloned().ok_or(Error::Server(Fault::Unreadable))
}

fn id(r: &Value) -> Option<String> {
    r["id"].as_str().filter(|i| !i.is_empty() && i.chars().count() <= MODEL).map(str::to_string)
}

/// The longest name of a model, in letters.
pub const MODEL: usize = 200;

/// Those `f` lets through, or all when it knows none of them: names change sooner than this program.
fn chosen(all: Vec<Value>, f: impl Fn(&str) -> bool) -> Vec<Listed> {
    let one = |r: &Value| {
        let id = id(r)?;
        let context = ["context_window", "context_length", "max_model_len"].iter().find_map(|k| size(&r[*k]));
        Some(Listed { name: id.clone(), id, context, output: size(&r["max_output_tokens"]) })
    };
    let all: Vec<Listed> = all.iter().filter_map(one).collect();
    let some: Vec<Listed> = all.iter().filter(|l| f(&l.id)).cloned().collect();
    if some.is_empty() { all } else { some }
}

impl Service {
    /// The model to begin with: of the middle kind, the newest. None: the user has to choose, too many are too unlike.
    pub fn suggested(self, of: &[Listed]) -> Option<&Listed> {
        let kind = match self {
            Service::OpenAi => "-mini",
            Service::Google => "-flash",
            Service::Claude => "sonnet",
            Service::OpenRouter => return None,
            Service::Own => return of.first(),
        };
        const NOT: &[&str] = &["-20", "preview", "exp", "latest", "lite", "-0"];
        let one = |strict: bool| of.iter().filter(|m| m.id.contains(kind) && !(strict && NOT.iter().any(|n| m.id.contains(n)))).max_by_key(|m| natural(&m.id));
        one(true).or_else(|| one(false))
    }
}

/// For ordering: numbers by their size, not letter by letter.
fn natural(s: &str) -> Vec<(u64, char)> {
    let (mut out, mut number) = (vec![], None::<u64>);
    for c in s.chars() {
        if let Some(d) = c.to_digit(10) {
            number = Some(number.unwrap_or(0).saturating_mul(10).saturating_add(d.into()));
        } else {
            out.extend(number.take().map(|n| (n, '0')));
            out.push((0, c));
        }
    }
    out.extend(number.map(|n| (n, '0')));
    out
}

/// A model of OpenAI that answers questions in Chat Completions.
fn talks(id: &str) -> bool {
    const NOT: &[&str] = &["audio", "realtime", "transcribe", "tts", "image", "instruct", "search", "codex", "-pro", "deep-research", "gpt-3.5"];
    let thinks = id.strip_prefix('o').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    (id.starts_with("gpt-") || id.starts_with("chatgpt-") || thinks) && !NOT.iter().any(|n| id.contains(n))
}

/// Google's own list: it alone tells the limits and what a model is for.
fn google(a: &Asker) -> Result<Vec<Listed>, Error> {
    const NOT: &[&str] = &["tts", "image", "audio", "live", "robotics", "computer-use", "embedding", "nano-banana", "omni", "deep-research"];
    let headers = || a.key.map(|k| ("x-goog-api-key", Zeroizing::new(k.expose().to_string()))).into_iter().collect::<Vec<_>>();
    let base = a.address.at("/models?pageSize=1000").replace("/openai/models", "/models");
    let (mut out, mut next) = (vec![], String::new());
    // it fits one page today; an endless list ends all the same
    for _ in 0..5 {
        let v = a.send(format!("{base}{next}"), headers(), None)?;
        for r in rows(&v, "models")? {
            let Some(id) = r["name"].as_str().map(|n| n.trim_start_matches("models/")).filter(|n| !n.is_empty() && n.chars().count() <= MODEL) else { continue };
            let answers = r["supportedGenerationMethods"].as_array().is_none_or(|m| m.iter().any(|x| x == "generateContent"));
            if !answers || !["gemini-", "gemma-"].iter().any(|p| id.starts_with(p)) || NOT.iter().any(|n| id.contains(n)) {
                continue;
            }
            out.push(Listed { id: id.into(), name: r["displayName"].as_str().unwrap_or(id).into(), context: size(&r["inputTokenLimit"]), output: size(&r["outputTokenLimit"]) });
        }
        match v["nextPageToken"].as_str().filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_=.".contains(&b))) {
            Some(t) => next = format!("&pageToken={t}"),
            None => break,
        }
    }
    Ok(out)
}

/// The context an own server has given the model, as it is now; none when it does not say. Ollama is asked to load the
/// model first: it cuts a longer question without a word.
pub fn context(t: &Target, engine: Engine, key: Option<&Key>, stop: &AtomicBool) -> Result<Option<usize>, Error> {
    let a = Asker { address: &t.address, key, stop, times: TIMES };
    let ask = |path: &str| match a.get(t.address.root(path), t.service) {
        Err(Error::Stopped) => Err(Error::Stopped),
        r => Ok(r.unwrap_or_default()),
    };
    let same = |v: &Value| v.as_str().is_some_and(|n| n == t.model || n == format!("{}:latest", t.model));
    Ok(match engine {
        Engine::LlamaCpp => size(&ask("/props")?["default_generation_settings"]["n_ctx"]),
        Engine::KoboldCpp => size(&ask("/api/v1/config/max_context_length")?["value"]),
        Engine::LmStudio => ask("/api/v0/models")?["data"].as_array().into_iter().flatten().find(|r| same(&r["id"])).and_then(|r| size(&r["loaded_context_length"])),
        Engine::Ollama if !engine.keeps(&t.model) => None,
        Engine::Ollama => {
            let loaded = |v: Value| v["models"].as_array().into_iter().flatten().find(|r| same(&r["name"]) || same(&r["model"])).and_then(|r| size(&r["context_length"]));
            match loaded(ask("/api/ps")?) {
                Some(n) => Some(n),
                None => {
                    // a big model takes its time to load
                    let slow = Asker { times: Times { silence: Duration::from_secs(120), ..TIMES }, ..a };
                    let body = json!({ "model": t.model, "stream": false }).to_string();
                    if let Err(Error::Stopped) = slow.send(t.address.root("/api/generate"), wire::headers(t.service, key), Some(body)) {
                        return Err(Error::Stopped);
                    }
                    loaded(ask("/api/ps")?)
                }
            }
        }
        _ => None,
    })
}
