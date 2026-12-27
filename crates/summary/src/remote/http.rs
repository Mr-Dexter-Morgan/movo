//! One request with an answer read as it comes. Redirects are not followed: the key and the text are for one address.

use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::Times;
use crate::{Error, Fault};

const LOOK: Duration = Duration::from_millis(50);
/// The most that is read of an answer that comes whole, and of a refusal.
const WHOLE: u64 = 8 << 20;
const REFUSAL: u64 = 64 << 10;
/// All lines of a stream together: each word comes in a wrap of its own.
const STREAM: u64 = 256 << 20;

pub struct Call {
    pub url: String,
    pub headers: Vec<(&'static str, Zeroizing<String>)>,
    /// none: GET
    pub body: Option<String>,
    /// to this PC: past any proxy
    pub local: bool,
    /// asked after a silence, with the same headers: whoever answers in any way is only slow. None: silence ends it
    pub alive: Option<String>,
}

/// A status other than 200 and what came with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub status: u16,
    pub body: String,
}

pub enum Said {
    /// of a stream
    Line(String),
    /// an answer that is no stream
    Whole(String),
}

enum Came {
    Said(Said),
    Alive,
    Refused(Refusal),
    End,
    Failed(Fault),
}

/// `on` hears the answer and says when it has all of it. Ends at once when `stop` is set.
pub fn run(call: Call, times: Times, stop: &AtomicBool, on: &mut dyn FnMut(Said) -> Result<bool, Fault>) -> Result<Option<Refusal>, Error> {
    if stop.load(Ordering::SeqCst) {
        return Err(Error::Stopped);
    }
    let config = ureq::Agent::config_builder().timeout_connect(Some(times.connect)).timeout_resolve(Some(times.connect)).http_status_as_error(false).max_redirects(0);
    let agent: ureq::Agent = if call.local { config.proxy(None).build().into() } else { config.build().into() };
    let alive = call.alive.clone().map(|url| (url, call.headers.clone(), call.local));
    let (tx, rx) = sync_channel(64);
    let theirs = agent.clone();
    // not joined: it ends with the connection, which is closed below
    std::thread::spawn(move || {
        let last = send(&theirs, &call, &tx);
        let _ = tx.send(last);
    });
    let _close = Close(agent);
    let (mut last, mut gone) = (Instant::now(), false);
    loop {
        let came = match rx.recv_timeout(LOOK) {
            Err(RecvTimeoutError::Timeout) if stop.load(Ordering::SeqCst) => return Err(Error::Stopped),
            Err(RecvTimeoutError::Timeout) if last.elapsed() > times.silence => {
                let Some((url, headers, local)) = &alive else { return Err(Fault::Slow.into()) };
                let ask = Call { url: url.clone(), headers: headers.clone(), body: None, local: *local, alive: None };
                let lost = match run(ask, Times { silence: times.connect, ..times }, stop, &mut |_| Ok(true)) {
                    Err(Error::Stopped) => return Err(Error::Stopped),
                    r => r == Err(Fault::Offline.into()),
                };
                // twice in a row: one refusal may be a moment's
                if lost && gone {
                    return Err(Fault::Offline.into());
                }
                (gone, last) = (lost, Instant::now());
                continue;
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => Came::Failed(Fault::Offline),
            Ok(c) => c,
        };
        if stop.load(Ordering::SeqCst) {
            return Err(Error::Stopped);
        }
        (gone, last) = (false, Instant::now());
        match came {
            Came::Alive => {}
            Came::Said(s) => {
                if on(s)? {
                    return Ok(None);
                }
            }
            Came::End => return Ok(None),
            Came::Refused(r) => return Ok(Some(r)),
            Came::Failed(f) => return Err(f.into()),
        }
    }
}

struct Close(ureq::Agent);

impl Drop for Close {
    fn drop(&mut self) {
        self.0.clone().shutdown();
    }
}

fn send(agent: &ureq::Agent, call: &Call, tx: &SyncSender<Came>) -> Came {
    let res = match &call.body {
        Some(b) => {
            let req = call.headers.iter().fold(agent.post(&call.url), |r, (k, v)| r.header(*k, v.as_str()));
            req.content_type("application/json").send(b.as_bytes())
        }
        None => call.headers.iter().fold(agent.get(&call.url), |r, (k, v)| r.header(*k, v.as_str())).call(),
    };
    let res = match res {
        Ok(r) => r,
        // its words may hold the address, never the key; still only the kind goes on
        Err(_) => return Came::Failed(Fault::Offline),
    };
    let status = res.status().as_u16();
    if (300..400).contains(&status) {
        return Came::Failed(Fault::Moved);
    }
    let stream = res.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|v| v.trim_start().to_ascii_lowercase().starts_with("text/event-stream"));
    let body = res.into_body().into_reader();
    if status != 200 {
        let mut b = vec![];
        let _ = body.take(REFUSAL).read_to_end(&mut b);
        return Came::Refused(Refusal { status, body: String::from_utf8_lossy(&b).into_owned() });
    }
    if stream { lines(body.take(STREAM), tx) } else { whole(body, tx) }
}

fn lines(body: impl Read, tx: &SyncSender<Came>) -> Came {
    let mut r = BufReader::new(body);
    loop {
        let mut line = vec![];
        match r.by_ref().take(WHOLE).read_until(b'\n', &mut line) {
            Ok(0) => return Came::End,
            Ok(n) if n as u64 == WHOLE => return Came::Failed(Fault::Unreadable),
            Ok(_) => {}
            Err(_) => return Came::Failed(Fault::Cut),
        }
        let line = String::from_utf8_lossy(&line).trim_end().to_string();
        if tx.send(Came::Said(Said::Line(line))).is_err() {
            return Came::End;
        }
    }
}

fn whole(mut body: impl Read, tx: &SyncSender<Came>) -> Came {
    let (mut all, mut part) = (vec![], [0u8; 16 << 10]);
    loop {
        match body.read(&mut part) {
            Ok(0) => return Came::Said(Said::Whole(String::from_utf8_lossy(&all).into_owned())),
            Ok(n) => all.extend_from_slice(&part[..n]),
            Err(_) => return Came::Failed(Fault::Cut),
        }
        if all.len() as u64 > WHOLE {
            return Came::Failed(Fault::Unreadable);
        }
        if tx.send(Came::Alive).is_err() {
            return Came::End;
        }
    }
}
