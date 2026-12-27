//! How a question and its answer look on the way, for both forms.

use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::refusal::Lesson;
use crate::ask::Question;
use crate::service::{Form, Row};
use crate::{Fault, Key, Service};

const CLAUDE_VERSION: &str = "2026-10-21";

pub fn headers(s: Service, key: Option<&Key>) -> Vec<(&'static str, Zeroizing<String>)> {
    let mut out = vec![];
    if s == Service::Claude {
        out.push(("anthropic-version", Zeroizing::new(CLAUDE_VERSION.into())));
    }
    if let Some(k) = key {
        out.push(match s {
            Service::Claude => ("x-api-key", Zeroizing::new(k.expose().into())),
            _ => ("Authorization", Zeroizing::new(format!("Bearer {}", k.expose()))),
        });
    }
    out
}

pub fn body(row: &Row, s: Service, model: &str, q: &Question, limit: usize, learned: &[Lesson]) -> Value {
    let has = |l: Lesson| learned.contains(&l);
    let schema = schema(s, &q.schema);
    let in_words = has(Lesson::SchemaInWords);
    let user = if in_words { format!("{}\n\nAnswer with one JSON object and nothing else, by this JSON schema:\n{schema}", q.user) } else { q.user.clone() };
    let mut b = match row.form {
        Form::Chat => json!({ "model": model, "messages": [{ "role": "system", "content": q.system }, { "role": "user", "content": user }], "stream": true }),
        Form::Messages => json!({ "model": model, "system": q.system, "messages": [{ "role": "user", "content": user }], "stream": true }),
    };
    if !has(Lesson::NoLimit) {
        b[if has(Lesson::OtherLimit) { other_limit(row.limit) } else { row.limit }] = json!(limit);
    }
    for (k, v) in row.extra.iter().filter(|(k, _)| !has(Lesson::Without(k)) && !(in_words && *k == "provider")) {
        b[*k] = serde_json::from_str(v).unwrap_or_default();
    }
    if !in_words {
        match row.form {
            Form::Chat => b["response_format"] = json!({ "type": "json_schema", "json_schema": { "name": "notes", "strict": true, "schema": schema } }),
            Form::Messages => b["output_config"] = json!({ "format": { "type": "json_schema", "schema": schema } }),
        }
    }
    b
}

pub fn other_limit(name: &str) -> &'static str {
    if name == "max_tokens" { "max_completion_tokens" } else { "max_tokens" }
}

/// The schema as this service takes it.
fn schema(s: Service, v: &Value) -> Value {
    let mut v = v.clone();
    fit(s, &mut v);
    v
}

fn fit(s: Service, v: &mut Value) {
    let Value::Object(m) = v else { return };
    if let Some(Value::Array(of)) = m.get_mut("enum") {
        if s == Service::Google {
            // an empty choice is refused there; «-» is nobody's name
            of.iter_mut().filter(|x| **x == "").for_each(|x| *x = json!("-"));
        }
        m.insert("type".into(), json!("string"));
    }
    if s == Service::Claude {
        let most = m.shift_remove("maxItems");
        let least = m.get("minItems").and_then(Value::as_u64).filter(|n| *n > 1);
        if least.is_some() {
            m.shift_remove("minItems");
        }
        let said: Vec<String> = least.map(|n| format!("at least {n}")).into_iter().chain(most.map(|n| format!("at most {n}"))).collect();
        if !said.is_empty() {
            m.insert("description".into(), json!(said.join(", ")));
        }
    }
    if let Some(Value::Object(p)) = m.get_mut("properties") {
        p.values_mut().for_each(|x| fit(s, x));
    }
    if let Some(x) = m.get_mut("items") {
        fit(s, x);
    }
}

/// The JSON in an answer: past the thoughts and the fence some models put before it.
pub fn json_part(text: &str) -> &str {
    let after = text.rfind("</think>").map_or(text, |i| &text[i..]);
    after.find('{').map_or("", |i| &after[i..])
}

#[derive(Debug, PartialEq)]
pub enum Now {
    Reading(u64, u64),
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Whole,
    Bad(Fault),
}

/// An answer as it comes.
pub struct Answer {
    form: Form,
    pub text: String,
    end: Option<End>,
    /// nothing more will come
    closed: bool,
}

impl Answer {
    pub fn new(form: Form) -> Answer {
        Answer { form, text: String::new(), end: None, closed: false }
    }

    pub fn ended(&self) -> bool {
        self.closed
    }

    pub fn line(&mut self, line: &str) -> Result<Option<Now>, Fault> {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else { return Ok(None) };
        if data == "[DONE]" {
            self.closed = true;
            self.end.get_or_insert(End::Whole);
            return Ok(None);
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(None) };
        if v.get("error").is_some_and(|e| !e.is_null()) {
            return Err(in_stream(&v["error"]));
        }
        let text = match self.form {
            Form::Chat => {
                if let Some(p) = v.get("prompt_progress") {
                    return Ok(p["processed"].as_u64().zip(p["total"].as_u64()).map(|(d, t)| Now::Reading(d, t)));
                }
                let c = &v["choices"][0];
                self.finished(&c["finish_reason"]);
                if c["delta"]["refusal"].as_str().is_some_and(|r| !r.is_empty()) {
                    self.end = Some(End::Bad(Fault::Declined));
                }
                c["delta"]["content"].as_str().unwrap_or_default().to_string()
            }
            Form::Messages => match v["type"].as_str() {
                Some("content_block_delta") if v["delta"]["type"] == "text_delta" => v["delta"]["text"].as_str().unwrap_or_default().to_string(),
                Some("message_delta") => {
                    self.finished(&v["delta"]["stop_reason"]);
                    String::new()
                }
                Some("message_stop") => {
                    self.closed = true;
                    String::new()
                }
                _ => String::new(),
            },
        };
        if text.is_empty() {
            return Ok(None);
        }
        self.text += &text;
        Ok(Some(Now::Text))
    }

    fn finished(&mut self, why: &Value) {
        let Some(why) = why.as_str() else { return };
        let end = match why {
            "length" | "max_tokens" | "model_context_window_exceeded" => End::Bad(Fault::TooLong),
            "content_filter" | "refusal" => End::Bad(Fault::Declined),
            "error" => End::Bad(Fault::Cut),
            "schema_enforcement_failed" => End::Bad(Fault::Unreadable),
            _ => End::Whole,
        };
        // a refusal said before stays one
        if !matches!(self.end, Some(End::Bad(_))) {
            self.end = Some(end);
        }
    }

    /// An answer that did not come as a stream.
    pub fn whole(&mut self, body: &str) -> Result<(), Fault> {
        let v: Value = serde_json::from_str(body).map_err(|_| Fault::Unreadable)?;
        if v.get("error").is_some_and(|e| !e.is_null()) {
            return Err(in_stream(&v["error"]));
        }
        match self.form {
            Form::Chat => {
                let c = &v["choices"][0];
                self.finished(&c["finish_reason"]);
                if c["message"]["refusal"].as_str().is_some_and(|r| !r.is_empty()) {
                    self.end = Some(End::Bad(Fault::Declined));
                }
                self.text = c["message"]["content"].as_str().ok_or(Fault::Unreadable)?.into();
            }
            Form::Messages => {
                self.finished(&v["stop_reason"]);
                self.text = v["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect();
            }
        }
        self.end.get_or_insert(End::Whole);
        if self.text.len() > super::LONGEST { Err(Fault::Unreadable) } else { Ok(()) }
    }

    pub fn finish(self) -> Result<String, Fault> {
        match self.end {
            None => return Err(Fault::Cut),
            Some(End::Bad(f)) => return Err(f),
            Some(End::Whole) => {}
        }
        let part = json_part(&self.text);
        let part = part.rfind('}').map_or("", |i| &part[..=i]);
        match serde_json::from_str::<Value>(part) {
            Ok(Value::Object(_)) => Ok(part.into()),
            _ => Err(Fault::Unreadable),
        }
    }
}

/// An error told after a good beginning; its code is a number, a word, or not there.
fn in_stream(e: &Value) -> Fault {
    let status = e["code"].as_u64().and_then(|c| u16::try_from(c).ok()).filter(|c| (400..600).contains(c));
    let status = status.unwrap_or(match e["type"].as_str().unwrap_or_default() {
        "rate_limit_error" | "insufficient_quota" | "billing_error" => 429,
        "authentication_error" => 401,
        "permission_error" => 403,
        "invalid_request_error" => 400,
        _ => 500,
    });
    super::refusal::fault(&super::http::Refusal { status, body: json!({ "error": e }).to_string() })
}
