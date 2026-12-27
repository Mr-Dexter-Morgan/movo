//! The servers that can make summaries, one row each: all that tells one from another is here.

use crate::Address;
use crate::remote::own::CAREFUL;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Service {
    OpenAi,
    Google,
    OpenRouter,
    Claude,
    /// the user's own, on this PC or anywhere
    Own,
}

/// How a question is asked and answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// Chat Completions of OpenAI
    Chat,
    /// Messages of Claude
    Messages,
}

pub(crate) struct Row {
    pub id: &'static str,
    /// "": the server names itself
    pub name: &'static str,
    pub base: &'static str,
    pub form: Form,
    /// the field that limits the answer
    pub limit: &'static str,
    /// tokens, when the list of models does not say
    pub context: usize,
    /// optional fields of a question; each is taken out for good once a model refuses it
    pub extra: &'static [(&'static str, &'static str)],
}

/// What a service that does not say its context is taken to have.
pub const CONTEXT: usize = 32_000;

static ROWS: [Row; 5] = [
    // `store`: not kept in the account's list of answers
    Row { id: "openai", name: "OpenAI", base: "https://api.openai.com/v1", form: Form::Chat, limit: "max_completion_tokens", context: 128_000, extra: &[("store", "false")] },
    Row { id: "google", name: "Google", base: "https://generativelanguage.googleapis.com/v1beta/openai", form: Form::Chat, limit: "max_tokens", context: CONTEXT, extra: &[] },
    Row { id: "openrouter", name: "OpenRouter", base: "https://openrouter.ai/api/v1", form: Form::Chat, limit: "max_tokens", context: CONTEXT, extra: &[("provider", r#"{"require_parameters":true}"#)] },
    Row { id: "claude", name: "Claude", base: "https://api.anthropic.com/v1", form: Form::Messages, limit: "max_tokens", context: 200_000, extra: &[] },
    // without thinking a small model answers sooner and as well; llama.cpp tells how much it has read
    Row { id: "own", name: "", base: "", form: Form::Chat, limit: "max_tokens", context: CAREFUL, extra: &[("temperature", "0"), ("chat_template_kwargs", r#"{"enable_thinking":false}"#), ("return_progress", "true")] },
];

impl Service {
    pub const ALL: [Service; 5] = [Service::OpenAi, Service::Google, Service::OpenRouter, Service::Claude, Service::Own];

    pub(crate) fn row(self) -> &'static Row {
        &ROWS[self as usize]
    }

    pub fn id(self) -> &'static str {
        self.row().id
    }

    pub fn of(id: &str) -> Option<Service> {
        Service::ALL.into_iter().find(|s| s.id() == id)
    }

    /// None: `Own`, it has a name of its own.
    pub fn name(self) -> Option<&'static str> {
        Some(self.row().name).filter(|n| !n.is_empty())
    }

    /// Tokens, when nothing says how many a model takes.
    pub fn usual_context(self) -> usize {
        self.row().context
    }

    /// Questions asked of it at once, when nothing says how many it takes.
    pub fn usual_places(self) -> usize {
        if self == Service::Own { 1 } else { crate::make::TOGETHER }
    }

    /// None: `Own`, the user gives it.
    pub fn address(self) -> Option<Address> {
        Address::parse(self.row().base).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_has_its_row() {
        for s in Service::ALL {
            assert_eq!(Service::of(s.id()), Some(s));
            assert_eq!((s.name().is_none(), s.address().is_none()), (s == Service::Own, s == Service::Own));
            assert!(s.address().is_none_or(|a| a.origin().starts_with("https://") && a.to_string() == s.row().base), "{s:?}");
            for (_, v) in s.row().extra {
                serde_json::from_str::<serde_json::Value>(v).unwrap();
            }
        }
        assert_eq!(Service::of("azure"), None);
    }
}
