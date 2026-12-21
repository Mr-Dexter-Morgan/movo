//! A language model run on this PC by llama.cpp's `llama-server`: started for the work, on the video card only, on
//! 127.0.0.1 with a key made for that run, ended with the `Server` (also when the program itself ends in any way).

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::Error;
use crate::ask::{Heard, Model, Question};
use crate::make::TOGETHER;

/// The most the list of cards, a start and a silence between two words may take.
const LIST: Duration = Duration::from_secs(20);
const START: Duration = Duration::from_secs(90);
const SILENCE: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
pub struct Setup {
    /// llama-server.exe
    pub exe: PathBuf,
    /// the model's file (GGUF) and its id
    pub model: PathBuf,
    pub id: String,
    /// tokens
    pub context: usize,
    /// free memory of the video card it needs, MB
    pub needs_mb: u64,
}

/// A video card as `llama-server --list-devices` names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub id: String,
    pub name: String,
    pub total_mb: u64,
    pub free_mb: u64,
}

fn failed(what: &Path, e: std::io::Error) -> Error {
    Error::Failed(format!("{}: {e}", what.display()))
}

/// The video cards that can run a model, the one with the most free memory first.
pub fn cards(exe: &Path) -> Result<Vec<Card>, Error> {
    let mut child = command(exe).arg("--list-devices").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| failed(exe, e))?;
    let began = Instant::now();
    // a few lines: they fit the pipe, so it can end before they are read
    while child.try_wait().map_err(|e| failed(exe, e))?.is_none() {
        if began.elapsed() > LIST {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Silent);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut out = vec![];
    if let Some(mut o) = child.stdout.take() {
        o.read_to_end(&mut out).map_err(|e| failed(exe, e))?;
    }
    let mut cards = read_cards(&String::from_utf8_lossy(&out));
    cards.sort_by_key(|c| std::cmp::Reverse(c.free_mb));
    Ok(cards)
}

/// «  Vulkan0: NVIDIA GeForce RTX 3060 (12288 MiB, 11000 MiB free)»
fn read_cards(text: &str) -> Vec<Card> {
    let mb = |s: &str| s.strip_suffix(" MiB")?.trim().parse().ok();
    text.lines()
        .filter_map(|l| {
            let (id, rest) = l.trim().split_once(": ")?;
            let (name, memory) = rest.strip_suffix(" free)")?.rsplit_once(" (")?;
            let (total, free) = memory.split_once(", ")?;
            Some(Card { id: id.into(), name: name.into(), total_mb: mb(total)?, free_mb: mb(free)? })
        })
        .collect()
}

fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    // the settings of the user's own llama.cpp are not for this one
    for (k, _) in std::env::vars_os().filter(|(k, _)| k.to_string_lossy().to_uppercase().starts_with("LLAMA_")) {
        c.env_remove(k);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};
        c.creation_flags((CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS).0);
    }
    c
}

pub struct Server {
    child: Mutex<Child>,
    /// ends the process if this program is killed
    _job: job::Job,
    agent: ureq::Agent,
    url: String,
    key: String,
    id: String,
    context: usize,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let mut c = self.child.lock().unwrap_or_else(|e| e.into_inner());
        let _ = c.kill();
        let _ = c.wait();
    }
}

impl Server {
    /// Starts it and waits until the model is loaded. `stop` set at any time ends the work with `Error::Stopped`.
    pub fn start(s: &Setup, stop: Arc<AtomicBool>) -> Result<Server, Error> {
        let card = match cards(&s.exe)?.into_iter().next() {
            Some(c) if c.free_mb >= s.needs_mb => c,
            c => return Err(Error::NoRoom { needed_mb: s.needs_mb, free_mb: c.map(|c| c.free_mb) }),
        };
        if stop.load(Ordering::SeqCst) {
            return Err(Error::Stopped);
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| Error::Failed(e.to_string()))?.port();
        let key = random_key()?;
        let child = command(&s.exe)
            .arg("-m")
            .arg(&s.model)
            .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--device", &card.id, "-ngl", "99", "-c", &s.context.to_string()])
            .args(["-np", &TOGETHER.to_string(), "-kvu", "--cache-ram", "0", "--jinja", "--no-webui", "--offline"])
            // not in the arguments: every program sees those
            .env("LLAMA_API_KEY", &key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| failed(&s.exe, e))?;
        let job = job::Job::of(&child);
        let agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(5))).http_status_as_error(false).proxy(None).max_redirects(0).build().into();
        let server = Server { child: Mutex::new(child), _job: job, agent, url: format!("http://127.0.0.1:{port}"), key, id: s.id.clone(), context: s.context, stop };
        let began = Instant::now();
        loop {
            server.look()?;
            let health = server.agent.get(format!("{}/health", server.url)).config().timeout_global(Some(Duration::from_secs(5))).build().call();
            if health.is_ok_and(|r| r.status() == 200) {
                return Ok(server);
            }
            if began.elapsed() > START {
                return Err(Error::Silent);
            }
            std::thread::sleep(LOOK);
        }
    }

    pub fn pid(&self) -> u32 {
        self.child.lock().unwrap_or_else(|e| e.into_inner()).id()
    }

    /// Stopped by the user, or ended by itself?
    fn look(&self) -> Result<(), Error> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(Error::Stopped);
        }
        let ended = self.child.lock().unwrap_or_else(|e| e.into_inner()).try_wait();
        if matches!(ended, Ok(None)) { Ok(()) } else { Err(Error::Silent) }
    }
}

fn body(q: &Question) -> Value {
    json!({
        "messages": [{ "role": "system", "content": q.system }, { "role": "user", "content": q.user }],
        "temperature": 0, "max_tokens": q.max_tokens, "stream": true, "return_progress": true,
        "chat_template_kwargs": { "enable_thinking": false },
        "response_format": { "type": "json_schema", "json_schema": { "name": "notes", "strict": true, "schema": q.schema } },
    })
}

/// One `data:` line of the stream.
#[derive(Debug, PartialEq)]
enum Said {
    Reading(u64, u64),
    Text(String),
    End,
    Error(String),
}

fn said(line: &str) -> Option<Said> {
    let data = line.strip_prefix("data:")?.trim();
    if data == "[DONE]" {
        return Some(Said::End);
    }
    let v: Value = serde_json::from_str(data).ok()?;
    if let Some(e) = v.get("error") {
        return Some(Said::Error(e["message"].as_str().unwrap_or("the model's error").into()));
    }
    if let Some(p) = v.get("prompt_progress") {
        return Some(Said::Reading(p["processed"].as_u64()?, p["total"].as_u64()?));
    }
    v["choices"][0]["delta"]["content"].as_str().filter(|s| !s.is_empty()).map(|s| Said::Text(s.into()))
}

impl Model for Server {
    fn id(&self) -> &str {
        &self.id
    }

    fn context(&self) -> usize {
        self.context
    }

    fn ask(&self, q: &Question, heard: &(dyn Fn(Heard) + Sync)) -> Result<String, Error> {
        self.look()?;
        let (tx, rx) = channel();
        let req = self.agent.post(format!("{}/v1/chat/completions", self.url)).header("Authorization", format!("Bearer {}", self.key));
        let body = body(q).to_string();
        // not joined: it ends with the connection, at the latest when the process does
        std::thread::spawn(move || {
            let res = match req.content_type("application/json").send(body.as_bytes()) {
                Ok(r) if r.status() == 200 => r,
                Ok(r) => {
                    let status = r.status().as_u16();
                    let mut text = String::new();
                    let _ = r.into_body().into_reader().take(400).read_to_string(&mut text);
                    let _ = tx.send(Said::Error(format!("HTTP {status}: {text}")));
                    return;
                }
                Err(e) => {
                    let _ = tx.send(Said::Error(e.to_string()));
                    return;
                }
            };
            for line in BufReader::new(res.into_body().into_reader()).lines().map_while(Result::ok) {
                if said(&line).is_some_and(|s| tx.send(s).is_err()) {
                    return; // nobody listens any more: the connection closes and the server drops the question
                }
            }
        });
        let (mut text, mut last) = (String::new(), Instant::now());
        loop {
            match rx.recv_timeout(LOOK) {
                Ok(Said::Reading(done, total)) => heard(Heard::Reading { done, total }),
                Ok(Said::Text(t)) => {
                    text += &t;
                    heard(Heard::Text(&text));
                }
                Ok(Said::End) => return Ok(text),
                Ok(Said::Error(e)) => {
                    self.look()?;
                    return Err(Error::Failed(e));
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.look()?;
                    if last.elapsed() > SILENCE {
                        return Err(Error::Silent);
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.look()?;
                    return Err(Error::Silent);
                }
            }
            last = Instant::now();
            if self.stop.load(Ordering::SeqCst) {
                return Err(Error::Stopped);
            }
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(windows)]
fn random_key() -> Result<String, Error> {
    use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
    let mut b = [0u8; 24];
    // SAFETY: a buffer of ours; this flag needs no algorithm handle
    unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(|e| Error::Failed(e.to_string()))?;
    Ok(hex(&b))
}

#[cfg(not(windows))]
fn random_key() -> Result<String, Error> {
    let mut b = [0u8; 24];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| Error::Failed(e.to_string()))?;
    Ok(hex(&b))
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    /// Windows ends the process when the last handle of its job closes, whatever ended this program.
    pub struct Job(Option<HANDLE>);

    // SAFETY: a handle of the whole process, only closed here
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn of(child: &std::process::Child) -> Job {
            // SAFETY: both handles are open here; the structure is of the size told
            unsafe {
                let Ok(job) = CreateJobObjectW(None, None) else { return Job(None) };
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = std::mem::size_of_val(&limits) as u32;
                let _ = SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size);
                let _ = AssignProcessToJobObject(job, HANDLE(child.as_raw_handle()));
                Job(Some(job))
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            if let Some(h) = self.0 {
                // SAFETY: opened in `of`, closed once
                let _ = unsafe { CloseHandle(h) };
            }
        }
    }
}

#[cfg(not(windows))]
mod job {
    pub struct Job;

    impl Job {
        pub fn of(_: &std::process::Child) -> Job {
            Job
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cards_are_read() {
        let t = "Available devices:\r\n  Vulkan0: NVIDIA GeForce RTX 3060 (LHR) (12288 MiB, 10983 MiB free)\r\n  odd line\r\n";
        assert_eq!(read_cards(t), [Card { id: "Vulkan0".into(), name: "NVIDIA GeForce RTX 3060 (LHR)".into(), total_mb: 12288, free_mb: 10983 }]);
        assert_eq!(read_cards("Available devices:\n  (none)\n"), []);
    }

    #[test]
    fn the_stream_is_read() {
        assert_eq!(said("data: [DONE]"), Some(Said::End));
        assert_eq!(said(r#"data: {"choices":[{"delta":{"content":"C:\\нова \"x\""}}]}"#), Some(Said::Text("C:\\нова \"x\"".into())));
        assert_eq!(said(r#"data: {"choices":[],"prompt_progress":{"total":10,"cache":0,"processed":4,"time_ms":1}}"#), Some(Said::Reading(4, 10)));
        assert_eq!(said(r#"data: {"error":{"code":500,"message":"no room"}}"#), Some(Said::Error("no room".into())));
        assert_eq!((said(""), said(": ping"), said(r#"data: {"choices":[{"delta":{"role":"assistant","content":null}}]}"#)), (None, None, None));
    }
}
