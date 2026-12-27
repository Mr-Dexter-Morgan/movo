//! A service, or a server of the user's, as the model. One question is one request: a text goes out, an answer held to
//! a JSON schema comes back. The program's gate is asked before every request, so nothing leaves without its yes.

pub mod find;
mod http;
pub mod models;
pub mod own;
mod refusal;
#[cfg(any(test, feature = "stand"))]
pub mod stand;
mod wire;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::Value;

use crate::ask::{Heard, Model, Question};
use crate::service::Row;
use crate::{Address, Error, Fault, Key, Service};

/// What the user chose.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub service: Service,
    /// the server as the user knows it
    pub name: String,
    pub address: Address,
    pub model: String,
    /// tokens a question and its answer may take together
    pub context: usize,
    /// the longest answer the model gives, in tokens, when it is known
    pub output: Option<usize>,
    /// questions it takes at once
    pub places: usize,
}

/// Asked right before each request: may this go to that server now, and with what key (none: it needs none).
pub type Gate = Arc<dyn Fn(&Target) -> Result<Option<Key>, Fault> + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub struct Times {
    pub connect: Duration,
    /// between two words of an answer; an own server is asked after it whether it is still there
    pub silence: Duration,
}

impl Default for Times {
    fn default() -> Times {
        Times { connect: Duration::from_secs(10), silence: Duration::from_secs(120) }
    }
}

/// Room for a model that thinks before it answers: its thoughts count as the answer.
const THOUGHTS: usize = 16_000;
/// Shown word by word up to here, bytes: it is read anew at each word.
const SHOWN: usize = 100 << 10;
/// The longest answer that is read, bytes.
const LONGEST: usize = 1 << 20;

pub struct Remote {
    target: Target,
    id: String,
    gate: Gate,
    stop: Arc<AtomicBool>,
    times: Times,
}

impl Remote {
    pub fn new(target: Target, gate: Gate, stop: Arc<AtomicBool>, times: Times) -> Remote {
        Remote { id: format!("{}/{}", target.address.host(), target.model), target, gate, stop, times }
    }

    fn row(&self) -> &'static Row {
        self.target.service.row()
    }

    /// Tokens the answer may take.
    fn limit(&self, q: &Question) -> usize {
        let least = q.max_tokens as usize;
        let asked = (q.system.chars().count() + q.user.chars().count()) / 2;
        (least + THOUGHTS).min(self.target.context.saturating_sub(asked)).max(least).min(self.target.output.unwrap_or(usize::MAX))
    }

    fn once(&self, body: &Value, heard: &(dyn Fn(Heard) + Sync)) -> Result<Result<String, http::Refusal>, Error> {
        let key = (self.gate)(&self.target)?;
        let path = match self.row().form {
            crate::service::Form::Chat => "/chat/completions",
            crate::service::Form::Messages => "/messages",
        };
        let call = http::Call { url: self.target.address.at(path), headers: wire::headers(self.target.service, key.as_ref()), body: Some(body.to_string()), local: self.target.address.local(), alive: (self.target.service == Service::Own).then(|| self.target.address.at("/models")) };
        let mut answer = wire::Answer::new(self.row().form);
        let refusal = http::run(call, self.times, &self.stop, &mut |said| match said {
            http::Said::Line(l) => {
                let now = answer.line(&l)?;
                if answer.text.len() > LONGEST {
                    return Err(Fault::Unreadable);
                }
                match now {
                    Some(wire::Now::Reading(done, total)) => heard(Heard::Reading { done, total }),
                    Some(wire::Now::Text) if answer.text.len() <= SHOWN => heard(Heard::Text(wire::json_part(&answer.text))),
                    _ => {}
                }
                Ok(answer.ended())
            }
            http::Said::Whole(b) => answer.whole(&b).map(|()| true),
        })?;
        if let Some(r) = refusal {
            return Ok(Err(r));
        }
        Ok(Ok(answer.finish()?))
    }
}

impl Model for Remote {
    fn id(&self) -> &str {
        &self.id
    }

    fn by(&self) -> &str {
        &self.target.name
    }

    fn context(&self) -> usize {
        self.target.context
    }

    fn places(&self) -> usize {
        self.target.places
    }

    fn apart(&self) -> bool {
        self.target.service == Service::Own
    }

    fn ask(&self, q: &Question, heard: &(dyn Fn(Heard) + Sync)) -> Result<String, Error> {
        loop {
            let learned = refusal::learned(&self.target);
            let body = wire::body(self.row(), self.target.service, &self.target.model, q, self.limit(q), &learned);
            match self.once(&body, heard)? {
                Ok(text) => return Ok(text),
                // a lesson is new each time, and there are only so many of them
                Err(r) => match refusal::lesson(self.row(), &body, &r).filter(|l| !learned.contains(l)) {
                    Some(l) => refusal::learn(&self.target, l),
                    None => return Err(refusal::fault(&r).into()),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests;
