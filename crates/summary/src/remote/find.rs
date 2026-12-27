//! Servers on this PC: the listed ports are asked for their models all at once. No key goes with it.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::Times;
use super::models::{Asker, Engine, Listed, list};
use crate::{Address, Error, Fault, Service};

pub const PORTS: [u16; 9] = [11434, 1234, 8080, 9931, 4000, 8000, 5000, 5001, 7860];
/// The port of WR LLM Aggregator.
const PASSES_ON: u16 = 4000;
const WAIT: Duration = Duration::from_millis(1200);

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub address: Address,
    pub engine: Engine,
    /// none: it wants a key first
    pub models: Vec<Listed>,
}

/// In the order of the ports.
pub fn find(ports: &[u16]) -> Vec<Found> {
    find_in(ports, WAIT)
}

fn find_in(ports: &[u16], wait: Duration) -> Vec<Found> {
    let one = |port: u16| {
        let address = Address::parse(&format!("http://127.0.0.1:{port}/v1")).ok()?;
        let stop = AtomicBool::new(false);
        let a = Asker { address: &address, key: None, stop: &stop, times: Times { connect: wait, silence: wait } };
        let (engine, models) = match list(Service::Own, &a) {
            Ok(m) => (m.engine, m.models),
            Err(Error::Server(Fault::BadKey)) => (Engine::Unknown, vec![]),
            Err(_) => return None,
        };
        let engine = if engine == Engine::Unknown && port == PASSES_ON { Engine::Aggregator } else { engine };
        Some(Found { address, engine, models })
    };
    std::thread::scope(|s| {
        let all: Vec<_> = ports.iter().map(|p| s.spawn(move || one(*p))).collect();
        all.into_iter().filter_map(|t| t.join().ok().flatten()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::super::stand::{Reply, Stand};
    use super::*;
    use std::time::Instant;

    #[test]
    fn servers_on_this_pc_are_found_and_told_apart() {
        let own = |body: &'static str| Stand::new(move |_| Reply::json(200, body));
        let lm = own(r#"{"data":[{"id":"q \"x\" \\ї","owned_by":"organization_owner"},{"id":"text-embed","owned_by":"organization_owner"}]}"#);
        let agg = own(r#"{"data":[{"id":"a","owned_by":"api.b.com","local":false,"context_window":9000}]}"#);
        let odd = own(r#"{"data":[{"id":"b"}]}"#);
        let page = own("<html></html>");
        let locked = Stand::new(|_| Reply::json(401, "{}"));
        let silent = Stand::new(|_| Reply { hold: true, ..Reply::stream(String::new()) });
        let ports = [&silent, &lm, &page, &agg, &odd, &locked].map(Stand::port);
        let began = Instant::now();
        let found = find_in(&ports, Duration::from_millis(600));
        assert!(began.elapsed() < Duration::from_millis(1500), "all at once: {:?}", began.elapsed());
        let told: Vec<_> = found.iter().map(|f| (f.address.port(), f.engine, f.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(told, [(ports[1], Engine::LmStudio, vec!["q \"x\" \\ї"]), (ports[3], Engine::Aggregator, vec!["a"]), (ports[4], Engine::Unknown, vec!["b"]), (ports[5], Engine::Unknown, vec![])]);
        assert_eq!(found[1].models[0].context, Some(9000));
        assert!([&lm, &agg, &odd, &page, &locked, &silent].iter().all(|s| s.seen().len() == 1 && s.seen()[0].header("authorization").is_none()), "asked once, without a key");
        assert!(Engine::LmStudio.keeps("x") && !Engine::Unknown.keeps("x") && !Engine::Aggregator.keeps("x") && !Engine::Ollama.keeps("big:120b-cloud") && Engine::Ollama.keeps("q:4b"));
    }
}
