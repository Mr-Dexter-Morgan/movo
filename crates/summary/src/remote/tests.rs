use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use serde_json::json;

use super::models::{Engine, models};
use super::stand::{Reply, Seen, Stand, chat, messages};
use super::*;

const ODD: &str = "Ціна «5» \"six\" C:\\нова\\тека <b class=\"x\">\u{426}</b>";
const KEY: &str = "sk-Marker-1";

fn path(s: Service) -> &'static str {
    if s == Service::Google { "/v1beta/openai" } else { "/v1" }
}

fn target(s: Service, stand: &Stand, model: &str) -> Target {
    Target { service: s, name: s.name().unwrap_or("LM Studio").into(), address: stand.address(path(s)), model: model.into(), context: 100_000, output: None, places: 4 }
}

fn question() -> Question {
    Question {
        system: "s".into(),
        user: ODD.into(),
        schema: json!({ "type": "object", "properties": { "who": { "enum": ["Я", ""] }, "all": { "type": "array", "minItems": 2, "maxItems": 4, "items": { "type": "array", "maxItems": 3, "items": { "type": "string" } } } } }),
        max_tokens: 3000,
    }
}

fn quick() -> Times {
    Times { connect: Duration::from_secs(30), silence: Duration::from_secs(3) }
}

fn ask(t: Target, stop: &Arc<AtomicBool>) -> Result<String, Error> {
    Remote::new(t, Arc::new(|_| Ok(Key::new(KEY))), stop.clone(), quick()).ask(&question(), &|_| {})
}

fn stream(s: Service, text: &str) -> Reply {
    Reply::stream(if s == Service::Claude { messages(text, "end_turn") } else { chat(text, "stop") })
}

fn good() -> String {
    json!({ "about": ODD }).to_string()
}

#[test]
fn each_service_is_asked_in_its_own_form() {
    for s in Service::ALL {
        let stand = Stand::new(move |_| stream(s, &good()));
        let (parts, last) = (AtomicUsize::new(0), Mutex::new(String::new()));
        let r = Remote::new(target(s, &stand, "м/\"1\"\\"), Arc::new(|_| Ok(Key::new(KEY))), Arc::default(), quick());
        let answer = r.ask(&question(), &|h| {
            if let Heard::Text(t) = h {
                parts.fetch_add(1, Ordering::SeqCst);
                *last.lock().unwrap() = t.into();
            }
        });
        assert_eq!(answer, Ok(good()), "{s:?}");
        assert!(parts.into_inner() > 5 && last.into_inner().unwrap() == good(), "{s:?}: word by word");
        let seen = stand.seen();
        assert_eq!(seen.len(), 1);
        let (q, b) = (&seen[0], seen[0].json());
        assert_eq!((b["model"].as_str(), b["stream"].as_bool()), (Some("м/\"1\"\\"), Some(true)));
        let own_key = q.header("x-api-key").is_some();
        if s == Service::Claude {
            assert_eq!((q.path.as_str(), q.header("x-api-key"), q.header("authorization")), ("/v1/messages", Some(KEY), None));
            assert_eq!((b["system"].as_str(), b["messages"][0]["content"].as_str()), (Some("s"), Some(ODD)));
            let all = &b["output_config"]["format"]["schema"]["properties"]["all"];
            assert_eq!(all, &json!({ "type": "array", "items": { "type": "array", "items": { "type": "string" }, "description": "at most 3" }, "description": "at least 2, at most 4" }));
            assert_eq!(b["max_tokens"], 19000);
            assert!(b.get("temperature").is_none() && b.get("response_format").is_none());
        } else {
            assert_eq!((q.path.clone(), q.header("authorization"), own_key), (format!("{}/chat/completions", path(s)), Some(format!("Bearer {KEY}").as_str()), false));
            assert_eq!(b["messages"][1]["content"], ODD);
            assert_eq!(b["response_format"]["json_schema"]["strict"], true);
            let who = &b["response_format"]["json_schema"]["schema"]["properties"]["who"];
            assert_eq!(who, &json!({ "enum": ["Я", if s == Service::Google { "-" } else { "" }], "type": "string" }));
            assert_eq!(b[if s == Service::OpenAi { "max_completion_tokens" } else { "max_tokens" }], 19000);
            assert_eq!((b.get("temperature").is_some(), b.get("provider").is_some(), b.get("store").is_some()), (s == Service::Own, s == Service::OpenRouter, s == Service::OpenAi));
        }
    }
}

#[test]
fn an_answer_is_read_in_any_wrap() {
    let whole = |s: Service, text: &str| match s {
        Service::Claude => json!({ "content": [{ "type": "thinking", "thinking": "{" }, { "type": "text", "text": text }], "stop_reason": "end_turn" }),
        _ => json!({ "choices": [{ "message": { "content": text }, "finish_reason": "stop" }] }),
    };
    for s in [Service::Own, Service::Claude] {
        for text in [good(), format!("```json\n{}\n```\n", good()), format!("<think>{{\"about\": 1}}</think>\n{}", good())] {
            let body = whole(s, &text).to_string();
            let t = text.clone();
            let (a, b) = (Stand::new(move |_| Reply::json(200, &body)), Stand::new(move |_| stream(s, &t)));
            for stand in [&a, &b] {
                assert_eq!(ask(target(s, stand, "m"), &Arc::default()), Ok(good()), "{text}");
            }
        }
    }
    // some never say [DONE]
    let stand = Stand::new(|_| Reply::stream(chat(&good(), "stop").replace("data: [DONE]\n\n", "")));
    assert_eq!(ask(target(Service::Own, &stand, "m"), &Arc::default()), Ok(good()));
}

#[test]
fn a_bad_answer_is_a_failure_and_never_asked_for_again() {
    let half = |s: Service| {
        let all = if s == Service::Claude { messages(&good(), "end_turn") } else { chat(&good(), "stop") };
        all[..all.find("ціна").or(all.len().checked_div(3)).unwrap()].to_string()
    };
    let elsewhere = Stand::new(|_| Reply::json(200, "{}"));
    let to = elsewhere.address("/v1").to_string();
    for s in [Service::OpenAi, Service::Claude] {
        let end = move |why: &str| Reply::stream(if s == Service::Claude { messages(&good(), why) } else { chat(&good(), why) });
        let echo = format!(r#"{{"error":{{"message":"Incorrect API key provided: {KEY}"}}}}"#);
        let cut = half(s);
        let cases: Vec<(Reply, Fault)> = vec![
            (Reply::json(401, &echo), Fault::BadKey),
            (Reply::json(403, "{}"), Fault::Denied),
            (Reply::json(404, "{}"), Fault::NoModel),
            (Reply::json(429, "{}"), Fault::Limit),
            (Reply::json(500, "oh"), Fault::Down),
            (Reply { location: Some(to.clone()), ..Reply::json(307, "") }, Fault::Moved),
            (Reply { cut: true, ..Reply::stream(cut.clone()) }, Fault::Cut),
            (Reply::stream(cut.clone()), Fault::Cut),
            (Reply { hold: true, ..Reply::stream(cut) }, Fault::Slow),
            (Reply::json(200, "<html>"), Fault::Unreadable),
            (stream(s, "sorry, no"), Fault::Unreadable),
            (stream(s, &json!({ "about": "x".repeat(2 << 20) }).to_string()), Fault::Unreadable),
            (end(if s == Service::Claude { "max_tokens" } else { "length" }), Fault::TooLong),
            (end(if s == Service::Claude { "refusal" } else { "content_filter" }), Fault::Declined),
            (Reply::stream(format!("data: {}\n\n", json!({ "type": "error", "error": { "type": "overloaded_error", "message": KEY } }))), Fault::Down),
        ];
        for (i, (reply, want)) in cases.into_iter().enumerate() {
            let stand = Stand::new(move |_| reply.clone());
            let r = ask(target(s, &stand, "m"), &Arc::default());
            assert_eq!(r, Err(want.into()), "{s:?} {i}");
            assert!(!format!("{r:?}").contains("Marker"));
            assert_eq!(stand.seen().len(), 1, "{s:?} {i}: a repeat may cost money");
        }
    }
    assert!(elsewhere.seen().is_empty(), "a redirect is not followed");
    let gone = Stand::new(|_| Reply::json(200, "")).address("/v1");
    let t = Target { service: Service::Own, name: String::new(), address: gone, model: "m".into(), context: 1, output: None, places: 1 };
    assert_eq!(ask(t, &Arc::default()), Err(Fault::Offline.into()));
}

#[test]
fn a_refused_field_is_left_out_once_and_for_good() {
    let refuses = |s: &Seen| {
        let b = s.json();
        for (name, body) in [
            ("temperature", r#"{"error":{"message":"Unsupported parameter: 'temperature'","param":"temperature"}}"#),
            ("chat_template_kwargs", r#"{"detail":[{"loc":["body","chat_template_kwargs"],"msg":"Extra inputs are not permitted"}]}"#),
            ("max_tokens", r#"{"error":{"message":"Use 'max_completion_tokens' instead of max_tokens.","param":"max_tokens"}}"#),
            ("response_format", r#"{"error":{"message":"response_format is not supported"}}"#),
        ] {
            if b.get(name).is_some() {
                return Reply::json(if name == "chat_template_kwargs" { 422 } else { 400 }, body);
            }
        }
        stream(Service::Own, &good())
    };
    let stand = Stand::new(refuses);
    let t = target(Service::Own, &stand, "вередлива");
    assert_eq!(ask(t.clone(), &Arc::default()), Ok(good()));
    assert_eq!(stand.seen().len(), 5, "once per field");
    let last = stand.seen()[4].json();
    assert!(last["messages"][1]["content"].as_str().is_some_and(|c| c.starts_with(ODD) && c.contains("\"minItems\":2")), "the schema went into the words");
    assert_eq!((last["max_completion_tokens"].as_u64(), last["model"].as_str(), last["return_progress"].as_bool()), (Some(19000), Some("вередлива"), Some(true)));
    assert_eq!(ask(t.clone(), &Arc::default()), Ok(good()));
    assert_eq!(stand.seen().len(), 6, "remembered");
    let _ = ask(Target { model: "інша".into(), ..t }, &Arc::default());
    assert_eq!(stand.seen().len(), 11, "another model is not blamed");

    let stubborn = Stand::new(|_| Reply::json(400, r#"{"error":{"message":"no temperature","param":"temperature"}}"#));
    assert_eq!(ask(target(Service::Own, &stubborn, "m"), &Arc::default()), Err(Fault::Refused(400).into()));
    assert_eq!(stubborn.seen().len(), 2);
}

#[test]
fn stopping_closes_the_connection_at_once() {
    let stand = Stand::new(|_| Reply { hold: true, ..Reply::stream(": ping\n\n".into()) });
    let stop: Arc<AtomicBool> = Arc::default();
    let (theirs, began) = (stop.clone(), Instant::now());
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        theirs.store(true, Ordering::SeqCst);
    });
    let t = target(Service::OpenAi, &stand, "m");
    let r = Remote::new(t, Arc::new(|_| Ok(None)), stop.clone(), Times::default()).ask(&question(), &|_| {});
    assert_eq!(r, Err(Error::Stopped));
    assert!(began.elapsed() < Duration::from_millis(600), "{:?}", began.elapsed());
    while *stand.left.lock().unwrap() == 0 {
        assert!(began.elapsed() < Duration::from_secs(3), "the server still works on it");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(ask(target(Service::OpenAi, &stand, "m"), &stop), Err(Error::Stopped));
    assert_eq!(stand.seen().len(), 1);
}

#[test]
fn the_gate_is_asked_before_every_request() {
    let stand = Stand::new(|_| Reply::json(400, r#"{"error":{"message":"no temperature","param":"temperature"}}"#));
    let times = AtomicUsize::new(0);
    let gate: Gate = Arc::new(move |_| if times.fetch_add(1, Ordering::SeqCst) == 0 { Ok(None) } else { Err(Fault::NoConsent) });
    let r = Remote::new(target(Service::Own, &stand, "gate"), gate, Arc::default(), quick()).ask(&question(), &|_| {});
    assert_eq!((r, stand.seen().len()), (Err(Fault::NoConsent.into()), 1));
    assert_eq!(stand.seen()[0].header("authorization"), None, "no key, no header");
}

#[test]
fn the_answer_has_room_but_not_more_than_the_model_has() {
    let of = |context, output| Remote::new(Target { service: Service::Own, name: String::new(), address: Address::parse("localhost:1").unwrap(), model: String::new(), context, output, places: 1 }, Arc::new(|_| Ok(None)), Arc::default(), quick()).limit(&Question { system: "x".repeat(8000), user: "y".repeat(8000), schema: Value::Null, max_tokens: 3000 });
    assert_eq!([of(100_000, None), of(100_000, Some(16_384)), of(20_000, None), of(9_000, None)], [19_000, 16_384, 12_000, 3_000]);
}

#[test]
fn the_models_of_each_service_are_listed() {
    let answers = |s: &Seen| {
        let key = s.header("authorization").is_some_and(|k| k == format!("Bearer {KEY}")) || [s.header("x-api-key"), s.header("x-goog-api-key")].contains(&Some(KEY));
        Reply::json(if key || s.path == "/v1/models" && s.header("authorization").is_some() { 200 } else { 401 }, match s.path.as_str() {
            "/v1beta/models?pageSize=1000" => r#"{"models":[{"name":"models/gemini-9","displayName":"Gemini 9","inputTokenLimit":1000,"outputTokenLimit":50,"supportedGenerationMethods":["generateContent"]},{"name":"models/gemini-9-tts","supportedGenerationMethods":["generateContent"]},{"name":"models/embedding-1","supportedGenerationMethods":["embedContent"]}],"nextPageToken":"a_1"}"#,
            "/v1beta/models?pageSize=1000&pageToken=a_1" => r#"{"models":[{"name":"models/gemma-9"}]}"#,
            "/v1/models?limit=1000" => r#"{"data":[{"id":"claude-x","display_name":"Claude X","max_input_tokens":200000,"max_tokens":64000,"capabilities":{"structured_outputs":{"supported":true}}},{"id":"claude-old","capabilities":{"structured_outputs":{"supported":false}}}]}"#,
            "/v1/key" => "{}",
            _ => r#"{"data":[{"id":"gpt-9"},{"id":"gpt-9-audio"},{"id":"o9-mini","owned_by":"library"},{"id":"text-embedding-1"},{"id":"a/b","name":"B","context_length":7,"supported_parameters":["structured_outputs"],"top_provider":{"max_completion_tokens":3}}]}"#,
        })
    };
    let one = |id: &str, name: &str, context, output| models::Listed { id: id.into(), name: name.into(), context, output, stays: false };
    for (s, want, asked) in [
        (Service::OpenAi, vec![one("gpt-9", "gpt-9", None, None), one("o9-mini", "o9-mini", None, None)], 1),
        (Service::Google, vec![one("gemini-9", "Gemini 9", Some(1000), Some(50)), one("gemma-9", "gemma-9", None, None)], 2),
        (Service::OpenRouter, vec![one("a/b", "B", Some(7), Some(3))], 2),
        (Service::Claude, vec![one("claude-x", "Claude X", Some(200_000), Some(64_000))], 1),
    ] {
        let stand = Stand::new(answers);
        let get = |key: &str| models(s, &stand.address(path(s)), Key::new(key).as_ref(), &AtomicBool::new(false));
        assert_eq!(get(KEY).map(|m| m.models), Ok(want), "{s:?}");
        assert_eq!(stand.seen().len(), asked, "{s:?}");
        if s != Service::OpenAi {
            assert_eq!(get("wrong"), Err(Fault::BadKey.into()), "{s:?}");
        }
    }
    let own = Stand::new(answers);
    let m = models(Service::Own, &own.address("/v1"), Key::new(KEY).as_ref(), &AtomicBool::new(false)).unwrap();
    assert_eq!((m.engine, m.models.len()), (Engine::Ollama, 4));
}

/// Own servers told apart: the words of the list, the answer only the program gives, and what it says of the model.
#[test]
fn only_a_program_that_proves_itself_keeps_the_text() {
    const OURS: &str = "м \"1\"\\:4b";
    let rows = |owner: &str| json!({ "data": [{ "id": OURS, "owned_by": owner }, { "id": "other", "owned_by": owner }] });
    let with = |second: Value| json!({ "data": [{ "id": OURS, "owned_by": "library" }, second] });
    let (llama, tags) = (json!({ "default_generation_settings": { "n_ctx": 9 }, "total_slots": 1 }), |more: Value| {
        let mut m = json!({ "name": OURS, "digest": "a1" });
        m.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!({ "models": [m] })
    });
    let lm = json!({ "data": [{ "id": OURS, "state": "not-loaded" }] });
    /// (what, its list, the path only it answers, the answer, (the program, whether the model stays))
    type Case = (&'static str, Value, &'static str, Value, (Engine, bool));
    let cases: Vec<Case> = vec![
        ("llama.cpp", rows("llamacpp"), "/props", llama.clone(), (Engine::LlamaCpp, true)),
        ("llama.cpp with many models", rows("llamacpp"), "/props", json!({ "role": "router", "default_generation_settings": { "n_ctx": 0 } }), (Engine::LlamaCpp, true)),
        ("LM Studio", rows("organization_owner"), "/api/v0/models", lm.clone(), (Engine::LmStudio, true)),
        ("Ollama", rows("library"), "/api/tags", tags(json!({})), (Engine::Ollama, true)),
        ("KoboldCpp", rows("koboldcpp"), "/api/extra/version", json!({ "result": "KoboldCpp" }), (Engine::KoboldCpp, true)),
        ("vLLM", rows("vllm"), "/version", json!({ "version": "1" }), (Engine::Vllm, true)),
        ("text-generation-webui", rows("user"), "/v1/internal/model/info", json!({ "model_name": "x" }), (Engine::TextGen, true)),
        ("words of llama.cpp copied", rows("llamacpp"), "/", llama, (Engine::LlamaCpp, false)),
        ("words of LM Studio copied", rows("organization_owner"), "/", lm, (Engine::LmStudio, false)),
        ("words of Ollama copied", rows("library"), "/api/version", json!({ "version": "0.7.0" }), (Engine::Ollama, false)),
        ("words of KoboldCpp copied", rows("koboldcpp"), "/api/extra/version", json!({ "result": "Other" }), (Engine::KoboldCpp, false)),
        ("words of vLLM copied", rows("vllm"), "/", json!({}), (Engine::Vllm, false)),
        ("words of text-generation-webui copied", rows("user"), "/", json!({}), (Engine::TextGen, false)),
        ("Ollama without this model", rows("library"), "/api/tags", json!({ "models": [{ "name": "other", "digest": "b" }] }), (Engine::Ollama, false)),
        ("LM Studio without this model", rows("organization_owner"), "/api/v0/models", json!({ "data": [] }), (Engine::LmStudio, false)),
        ("Ollama, the model of a cloud", rows("library"), "/api/tags", tags(json!({ "remote_host": "https://a.com:443" })), (Engine::Ollama, false)),
        ("a row of another owner", with(json!({ "id": "x", "owned_by": "api.b.com" })), "/api/tags", tags(json!({})), (Engine::Ollama, false)),
        ("a row of another program", with(json!({ "id": "x", "owned_by": "vllm" })), "/api/tags", tags(json!({})), (Engine::Ollama, false)),
        ("a row of nobody", with(json!({ "id": "x" })), "/api/tags", tags(json!({})), (Engine::Ollama, false)),
        ("an aggregator's row", with(json!({ "id": "x", "owned_by": "library", "local": true })), "/api/tags", tags(json!({})), (Engine::Aggregator, false)),
        ("nobody known", rows("me"), "/", json!({}), (Engine::Unknown, false)),
    ];
    for (what, list, path, sign, want) in cases {
        let stand = Stand::new(move |s| match s.path.as_str() {
            "/v1/models" => Reply::json(200, &list.to_string()),
            p if p == path => Reply::json(200, &sign.to_string()),
            _ => Reply::json(404, "{}"),
        });
        let m = models(Service::Own, &stand.address("/v1"), None, &AtomicBool::new(false)).unwrap();
        assert_eq!((m.engine, m.models[0].stays), want, "{what}");
        assert!(stand.seen().len() <= 2 && stand.seen().iter().all(|s| s.method == "GET"), "{what}");
    }
}

/// What each program says of the model's size: loaded, loaded only when asked, never.
#[test]
fn an_own_server_tells_the_context_it_has_now() {
    for loads in [true, false] {
        let loaded = AtomicBool::new(false);
        let stand = Stand::new(move |s| {
            let there = loaded.load(Ordering::SeqCst);
            let load = |s: &Seen| {
                assert!(s.body.len() < 100 && s.json()["model"] == "м/1", "{}", s.body);
                loaded.store(loads, Ordering::SeqCst);
                "{}"
            };
            Reply::json(200, match s.path.as_str() {
                "/props?model=%D0%BC%2F1" => r#"{"default_generation_settings":{"n_ctx":4096},"total_slots":9}"#,
                "/api/v0/models" if there => r#"{"data":[{"id":"x","loaded_context_length":1},{"id":"м/1","loaded_context_length":8192}]}"#,
                "/api/v0/models" => r#"{"data":[{"id":"м/1","max_context_length":99999}]}"#,
                "/api/v1/models" => r#"{"models":[{"key":"м/1","max_context_length":99999,"loaded_instances":[]}]}"#,
                "/api/v1/config/max_context_length" => r#"{"value":2048}"#,
                "/api/generate" | "/v1/chat/completions" => load(s),
                "/api/ps" if there => r#"{"models":[{"name":"м/1:latest","context_length":6000}]}"#,
                _ => r#"{"models":[]}"#,
            })
        });
        let t = target(Service::Own, &stand, "м/1");
        let get = |e| own::ready(&t, e, None, None, quick(), &AtomicBool::new(false)).map(|r| (r.context, r.places)).unwrap();
        assert_eq!([Engine::LlamaCpp, Engine::KoboldCpp, Engine::Vllm].map(get), [(Some(4096), 4), (Some(2048), 1), (None, 1)]);
        assert_eq!(get(Engine::LmStudio), (loads.then_some(8192), 1), "loads {loads}");
        let ollama = Stand::new({
            let loaded = AtomicBool::new(false);
            move |s| match s.path.as_str() {
                "/api/generate" => {
                    // longer than the silence below
                    std::thread::sleep(Duration::from_millis(1500));
                    loaded.store(loads, Ordering::SeqCst);
                    Reply::json(200, "{}")
                }
                _ if loaded.load(Ordering::SeqCst) => Reply::json(200, r#"{"models":[{"name":"м/1:latest","context_length":6000}]}"#),
                _ => Reply::json(200, r#"{"models":[]}"#),
            }
        });
        let r = own::ready(&target(Service::Own, &ollama, "м/1"), Engine::Ollama, None, None, Times { silence: Duration::from_millis(400), ..quick() }, &AtomicBool::new(false)).unwrap();
        let asked = ollama.seen().iter().filter(|q| q.path != "/v1/models").count();
        assert_eq!((r.context, r.places, asked), (loads.then_some(6000), 1, 3), "loads {loads}");
    }
}

/// Silent for long: a service has failed, an own server that is still there works on; one that is gone does not.
#[test]
fn silence_ends_a_service_and_an_own_server_only_when_it_is_gone() {
    let ended = |s: Service, gone: bool| {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = Address::parse(&format!("http://{}/v1", l.local_addr().unwrap())).unwrap();
        // takes the question and says nothing; then it is there or not
        let held = std::thread::spawn(move || {
            let mut held = vec![l.accept().unwrap()];
            if gone {
                drop(l);
            } else {
                l.set_nonblocking(true).unwrap();
                let until = Instant::now() + Duration::from_secs(6);
                while Instant::now() < until {
                    held.extend(l.accept());
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            std::thread::sleep(Duration::from_secs(4));
            held.len()
        });
        let stop: Arc<AtomicBool> = Arc::default();
        let theirs = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            theirs.store(true, Ordering::SeqCst);
        });
        let t = Target { service: s, name: String::new(), address, model: "m".into(), context: 9000, output: None, places: 1 };
        let r = Remote::new(t, Arc::new(|_| Ok(None)), stop, Times { connect: Duration::from_millis(500), silence: Duration::from_millis(500) }).ask(&question(), &|_| {});
        (r, held.join().unwrap())
    };
    assert_eq!(ended(Service::OpenAi, false).0, Err(Fault::Slow.into()));
    let (r, asked) = ended(Service::Own, false);
    assert_eq!(r, Err(Error::Stopped), "only the user ends it");
    assert!(asked > 2, "it is asked whether it is there");
    assert_eq!(ended(Service::Own, true).0, Err(Fault::Offline.into()));
}

#[test]
fn the_model_to_begin_with_is_a_middle_one_and_the_newest() {
    let of = |ids: &[&str]| ids.iter().map(|i| models::Listed { id: i.to_string(), name: String::new(), context: None, output: None, stays: false }).collect::<Vec<_>>();
    for (s, ids, want) in [
        (Service::OpenAi, &["gpt-4o-mini", "gpt-10.4", "gpt-5-mini", "gpt-10.4-mini", "gpt-10.4-mini-2026-08-07", "gpt-9.9-mini"][..], Some("gpt-10.4-mini")),
        (Service::Google, &["gemini-3-pro", "gemini-3-flash", "gemini-3.5-flash-lite", "gemini-3.5-flash", "gemini-4-flash-preview", "gemini-flash-latest"], Some("gemini-3.5-flash")),
        (Service::Claude, &["claude-opus-5-6", "claude-sonnet-5", "claude-sonnet-5-6", "claude-sonnet-4-5-20250929"], Some("claude-sonnet-5-6")),
        (Service::Claude, &["claude-sonnet-4-5-20250929", "claude-x"], Some("claude-sonnet-4-5-20250929")),
        (Service::Claude, &["claude-x"], None),
        (Service::OpenRouter, &["a/b"], None),
        (Service::Own, &["z", "a"], Some("z")),
    ] {
        assert_eq!(s.suggested(&of(ids)).map(|m| m.id.as_str()), want, "{ids:?}");
    }
}
