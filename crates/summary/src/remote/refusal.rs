//! What a refusal means: a field to leave out next time, or a reason to tell the user. What is asked (text, schema,
//! model) is never taken back; a schema that is refused as a field goes into the words of the question.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use serde_json::Value;

use super::http::Refusal;
use super::wire::other_limit;
use super::Target;
use crate::Fault;
use crate::service::{Form, Row};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lesson {
    Without(&'static str),
    /// the limit of the answer under its other name
    OtherLimit,
    NoLimit,
    SchemaInWords,
}

/// By origin and model, while the program runs.
static LEARNED: Mutex<BTreeMap<(String, String), Vec<Lesson>>> = Mutex::new(BTreeMap::new());

fn lock() -> MutexGuard<'static, BTreeMap<(String, String), Vec<Lesson>>> {
    LEARNED.lock().unwrap_or_else(|e| e.into_inner())
}

fn of(t: &Target) -> (String, String) {
    (t.address.origin(), t.model.clone())
}

pub fn learned(t: &Target) -> Vec<Lesson> {
    lock().get(&of(t)).cloned().unwrap_or_default()
}

pub fn learn(t: &Target, l: Lesson) {
    let mut all = lock();
    let known = all.entry(of(t)).or_default();
    if !known.contains(&l) {
        known.push(l);
    }
}

fn root(body: &str) -> Value {
    match serde_json::from_str(body) {
        Ok(Value::Array(a)) => a.into_iter().next().unwrap_or_default(),
        Ok(v) => v,
        Err(_) => Value::Null,
    }
}

fn message(v: &Value, body: &str) -> String {
    let said = [&v["error"]["message"], &v["message"], &v["detail"], &v["detail"][0]["msg"], &v["error"]].into_iter().find_map(Value::as_str);
    said.unwrap_or(body).to_lowercase()
}

/// The field the refusal names outright: OpenAI's `param`, FastAPI's `detail[].loc`.
fn place(v: &Value) -> Option<String> {
    let param = v["error"]["param"].as_str().or(v["param"].as_str()).filter(|p| !p.is_empty());
    param.map(str::to_string).or_else(|| {
        let loc = v["detail"][0]["loc"].as_array()?;
        Some(loc.iter().filter_map(Value::as_str).filter(|p| *p != "body").collect::<Vec<_>>().join("."))
    })
}

/// `name` in `text`, not as a part of a longer word.
fn word(text: &str, name: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    text.match_indices(name).any(|(i, _)| !text[..i].ends_with(part) && !text[i + name.len()..].starts_with(part))
}

const OVERFLOW: &[&str] = &["context length", "context window", "context size", "maximum context", "too many tokens", "prompt is too long", "token count"];
const SCHEMA: &[&str] = &["response_format", "output_config", "json_schema", "json schema", "structured output", "response schema", "response_schema", "grammar"];

/// What to do otherwise next time; none when in doubt.
pub fn lesson(row: &Row, sent: &Value, r: &Refusal) -> Option<Lesson> {
    let v = root(&r.body);
    let said = message(&v, &r.body);
    let schema = sent.get("response_format").is_some() || sent.get("output_config").is_some();
    // OpenRouter: nobody who runs the model takes a schema
    if r.status == 404 && said.contains("requested parameters") && schema {
        return Some(Lesson::SchemaInWords);
    }
    if !matches!(r.status, 400 | 422) || OVERFLOW.iter().any(|o| said.contains(o)) {
        return None;
    }
    let place = place(&v);
    let names = |name: &str| match &place {
        Some(p) => p == name || p.strip_prefix(name).is_some_and(|rest| rest.starts_with(['.', '['])),
        None => word(&said, name),
    };
    if let Some((k, _)) = row.extra.iter().find(|(k, _)| sent.get(*k).is_some() && names(k)) {
        return Some(Lesson::Without(k));
    }
    let other = other_limit(row.limit);
    if row.form == Form::Chat && (sent.get(row.limit).is_some() && names(row.limit) || sent.get(other).is_some() && names(other)) {
        let unknown = ["instead", "unsupported", "not supported", "unknown"].iter().any(|w| said.contains(w));
        let another = sent.get(row.limit).is_some() && word(&said, other) && unknown;
        return Some(if another { Lesson::OtherLimit } else { Lesson::NoLimit });
    }
    let about = if place.is_some() { ["response_format", "output_config"].iter().any(|n| names(n)) } else { SCHEMA.iter().any(|n| said.contains(n)) };
    (schema && about).then_some(Lesson::SchemaInWords)
}

pub fn fault(r: &Refusal) -> Fault {
    let v = root(&r.body);
    let said = message(&v, &r.body);
    let has = |of: &[&str]| of.iter().any(|w| said.contains(w));
    match r.status {
        401 => Fault::BadKey,
        402 | 429 => Fault::Limit,
        403 => Fault::Denied,
        404 => Fault::NoModel,
        413 => Fault::TooLong,
        408 | 500.. => Fault::Down,
        300..400 => Fault::Moved,
        400 | 422 if has(OVERFLOW) => Fault::TooLong,
        400 if has(&["api key not valid", "api_key_invalid", "api key expired", "invalid api key"]) || r.body.contains("API_KEY_INVALID") => Fault::BadKey,
        400 if has(&["credit balance", "billing", "quota"]) => Fault::Limit,
        400 if has(&["model_not_found", "not a valid model", "model not found"]) || v["error"]["code"] == "model_not_found" => Fault::NoModel,
        s => Fault::Refused(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Service;
    use serde_json::json;

    fn learns(s: Service, status: u16, body: &str) -> Option<Lesson> {
        let sent = match s {
            Service::Claude => json!({ "max_tokens": 1, "output_config": {} }),
            Service::OpenAi => json!({ "max_completion_tokens": 1, "store": false, "response_format": {} }),
            _ => json!({ "max_tokens": 1, "temperature": 0, "chat_template_kwargs": {}, "return_progress": true, "provider": {}, "response_format": {} }),
        };
        lesson(s.row(), &sent, &Refusal { status, body: body.into() })
    }

    /// The forms of the refusals: `src/proxy/refusals.test.ts` of WR LLM Aggregator, 2026-12-27, and the services' docs.
    #[test]
    fn a_refusal_that_names_an_optional_field_is_a_lesson() {
        use Lesson::*;
        for (s, status, body, want) in [
            (Service::Own, 400, r#"{"error":{"message":"Unsupported parameter: 'temperature' is not supported with this model.","param":"temperature","code":"unsupported_parameter"}}"#, Some(Without("temperature"))),
            (Service::Own, 422, r#"{"detail":[{"type":"extra_forbidden","loc":["body","chat_template_kwargs"],"msg":"Extra inputs are not permitted"}]}"#, Some(Without("chat_template_kwargs"))),
            (Service::Own, 400, r#"{"error":"unknown field return_progress"}"#, Some(Without("return_progress"))),
            (Service::OpenAi, 400, r#"{"error":{"message":"Unknown parameter: 'store'.","param":"store"}}"#, Some(Without("store"))),
            (Service::Own, 400, r#"{"error":{"message":"Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead.","param":"max_tokens"}}"#, Some(OtherLimit)),
            (Service::OpenAi, 400, r#"{"error":{"message":"max_tokens is too large: 19000. This model supports at most 16384 completion tokens","param":"max_completion_tokens"}}"#, Some(NoLimit)),
            (Service::OpenAi, 400, r#"{"error":{"message":"Invalid parameter: 'response_format' of type 'json_schema' is not supported with this model.","param":"response_format"}}"#, Some(SchemaInWords)),
            (Service::OpenRouter, 404, r#"{"error":{"message":"No endpoints found that can handle the requested parameters.","code":404}}"#, Some(SchemaInWords)),
            (Service::Claude, 400, r#"{"type":"error","error":{"type":"invalid_request_error","message":"output_config.format: this model does not support structured outputs"}}"#, Some(SchemaInWords)),
            // no lesson: the text, the model, the key, and what is not said
            (Service::Claude, 400, r#"{"type":"error","error":{"message":"max_tokens: 90000 > 64000"}}"#, None),
            (Service::Own, 400, r#"{"error":{"message":"This model's maximum context length is 4096 tokens, you asked for max_tokens 9000"}}"#, None),
            (Service::Own, 400, r#"{"error":{"message":"messages: text is empty","param":"messages"}}"#, None),
            (Service::Own, 400, r#"{"error":{"message":"the temperatures are odd"}}"#, None),
            (Service::Own, 429, r#"{"error":{"message":"temperature"}}"#, None),
            (Service::Own, 400, "<html>Bad Request</html>", None),
        ] {
            assert_eq!(learns(s, status, body), want, "{body}");
        }
    }

    #[test]
    fn a_refusal_is_told_by_its_kind() {
        for (status, body, want) in [
            (401, "", Fault::BadKey),
            (400, r#"[{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT"}}]"#, Fault::BadKey),
            (400, r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Claude API."}}"#, Fault::Limit),
            (429, r#"{"error":{"type":"insufficient_quota"}}"#, Fault::Limit),
            (402, "", Fault::Limit),
            (403, "", Fault::Denied),
            (404, "", Fault::NoModel),
            (400, r#"{"error":{"message":"x is not a valid model ID","code":400}}"#, Fault::NoModel),
            (400, r#"{"error":{"message":"This model's maximum context length is 8192 tokens"}}"#, Fault::TooLong),
            (529, "", Fault::Down),
            (500, "", Fault::Down),
            (400, "?", Fault::Refused(400)),
        ] {
            assert_eq!(fault(&Refusal { status, body: body.into() }), want, "{status} {body}");
        }
    }
}
