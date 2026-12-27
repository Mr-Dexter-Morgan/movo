//! A stand-in for a server, on 127.0.0.1, for tests: keeps what it was asked and answers as it is told.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::Address;

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    /// names in lower case
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
pub struct Reply {
    pub status: u16,
    pub kind: &'static str,
    pub location: Option<String>,
    pub body: Vec<u8>,
    /// the length told is longer than what is sent
    pub cut: bool,
    /// then nothing more, and the connection stays open
    pub hold: bool,
}

impl Reply {
    pub fn json(status: u16, body: &str) -> Reply {
        Reply { status, kind: "application/json", location: None, body: body.into(), cut: false, hold: false }
    }

    pub fn stream(body: String) -> Reply {
        Reply { kind: "text/event-stream", body: body.into(), ..Reply::json(200, "") }
    }
}

type Answer = Arc<dyn Fn(&Seen) -> Reply + Send + Sync>;

pub struct Stand {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    /// connections the other side closed while they were held
    pub left: Arc<Mutex<usize>>,
    end: Arc<AtomicBool>,
}

impl Stand {
    pub fn new(answer: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Stand {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = Stand { port: l.local_addr().unwrap().port(), seen: Arc::default(), left: Arc::default(), end: Arc::default() };
        let (answer, seen, left, end): (Answer, _, _, _) = (Arc::new(answer), s.seen.clone(), s.left.clone(), s.end.clone());
        std::thread::spawn(move || {
            for c in l.incoming().map_while(Result::ok) {
                if end.load(Ordering::SeqCst) {
                    return;
                }
                let (answer, seen, left, end) = (answer.clone(), seen.clone(), left.clone(), end.clone());
                std::thread::spawn(move || serve(c, &answer, &seen, &left, &end));
            }
        });
        s
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn address(&self, path: &str) -> Address {
        Address::parse(&format!("http://127.0.0.1:{}{path}", self.port)).unwrap()
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for Stand {
    fn drop(&mut self) {
        self.end.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve(c: TcpStream, answer: &Answer, seen: &Mutex<Vec<Seen>>, left: &Mutex<usize>, end: &AtomicBool) {
    let mut r = BufReader::new(c);
    let mut line = String::new();
    if r.read_line(&mut line).is_err() || line.is_empty() {
        return;
    }
    let mut first = line.split_whitespace().map(str::to_string);
    let (method, path) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
    let mut headers = vec![];
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.trim().split_once(':') {
            headers.push((k.to_lowercase(), v.trim().to_string()));
        }
    }
    let length = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0; length];
    if r.read_exact(&mut body).is_err() {
        return;
    }
    let s = Seen { method, path, headers, body: String::from_utf8(body).unwrap() };
    seen.lock().unwrap().push(s.clone());
    let a = answer(&s);
    let mut c = r.into_inner();
    let to = a.location.map(|l| format!("Location: {l}\r\n")).unwrap_or_default();
    let length = if a.hold { String::new() } else { format!("Content-Length: {}\r\n", a.body.len() + usize::from(a.cut) * 100) };
    let head = format!("HTTP/1.1 {} Said\r\nContent-Type: {}\r\n{to}{length}Connection: close\r\n\r\n", a.status, a.kind);
    let _ = c.write_all(head.as_bytes()).and_then(|()| c.write_all(&a.body)).and_then(|()| c.flush());
    if a.hold {
        let _ = c.set_read_timeout(Some(Duration::from_millis(20)));
        while !end.load(Ordering::SeqCst) {
            match c.read(&mut [0; 1]) {
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                _ => {
                    *left.lock().unwrap() += 1;
                    return;
                }
            }
        }
    }
}

fn piece(text: &[char]) -> usize {
    (text.len() / 1000).max(7)
}

/// `text` as a stream of Chat Completions, a few letters at a time.
pub fn chat(text: &str, finish: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let part = |c: &[char]| format!("data: {}\n\n", json!({ "choices": [{ "delta": { "content": c.iter().collect::<String>() }, "finish_reason": null }] }));
    chars.chunks(piece(&chars)).map(part).collect::<String>() + ": ping\n\n" + &format!("data: {}\n\ndata: [DONE]\n\n", json!({ "choices": [{ "delta": {}, "finish_reason": finish }] }))
}

/// The same as a stream of Claude's Messages, after an empty thought.
pub fn messages(text: &str, stop: &str) -> String {
    let event = |v: Value| format!("event: {}\ndata: {v}\n\n", v["type"].as_str().unwrap_or_default());
    let chars: Vec<char> = text.chars().collect();
    let mut out = event(json!({ "type": "message_start", "message": {} })) + &event(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "{" } })) + &event(json!({ "type": "ping" }));
    for c in chars.chunks(piece(&chars)) {
        out += &event(json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "text_delta", "text": c.iter().collect::<String>() } }));
    }
    out + &event(json!({ "type": "message_delta", "delta": { "stop_reason": stop } })) + &event(json!({ "type": "message_stop" }))
}
