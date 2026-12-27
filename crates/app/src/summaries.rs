//! The summaries of records: asked one at a time on a thread of their own, after the recording and the records' passes.
//! The model's process lives only while there is something to ask it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use catalog::store::Store;
use summary::compare::{self, Choice, Kept};
use summary::remote::models::Models;
use summary::remote::{Remote, Target, Times, models, own};
use summary::{Edit, Error, Fault, Service, Shown, Summary, Talk, server};

use crate::keys::Keys;
use crate::recording::Tick;
use crate::summary_server::{self, ServerSettings};
use crate::summary_model;

/// How often a summary that waits for a recording or a pass looks again.
const LOOK: Duration = Duration::from_millis(500);
/// Work that ends at once is still seen: a second failure like the first would look as if nothing had been done.
const SEEN: Duration = Duration::from_millis(800);
/// When one made by itself looks again whether the video card has room.
const ROOM: Duration = Duration::from_secs(5 * 60);

/// Where the summary of a record is.
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// behind another summary, a recording or a pass
    Waiting,
    /// the model is loaded into the video card
    Starting,
    Working(Shown),
    /// one made by itself: tried again when the video card has room
    NoRoomYet,
    Failed(Failure),
    /// made again, and it says what the one before said; until the user has seen it
    Same,
}

/// Why there is no summary, and of which server that is said: another may be connected when it is read.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub why: Error,
    /// (its name, on this PC); none: no server was asked
    pub server: Option<(String, bool)>,
}

impl From<Error> for Failure {
    fn from(why: Error) -> Failure {
        Failure { why, server: None }
    }
}

struct Job {
    dir: PathBuf,
    detailed: bool,
    /// nobody asked: the rules did
    auto: bool,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Job>,
    running: Option<Running>,
    /// waits for room in the video card until then
    later: Vec<(Instant, Job)>,
    /// kept until it is asked again or the record goes
    failed: HashMap<PathBuf, Failure>,
    same: HashSet<PathBuf>,
    /// the user stopped it: it does not begin by itself again
    refused: HashSet<PathBuf>,
}

struct Running {
    dir: PathBuf,
    auto: bool,
    stop: Arc<AtomicBool>,
    stage: Stage,
}

impl Running {
    /// Of `dir`, and not told to end.
    fn is(&self, dir: &Path) -> bool {
        self.dir == dir && !self.stop.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    came: Condvar,
}

fn lock(s: &Shared) -> MutexGuard<'_, State> {
    s.state.lock().unwrap_or_else(|e| e.into_inner())
}

type Work = Box<dyn Fn(&Path, bool, Arc<AtomicBool>, &(dyn Fn(Stage) + Sync)) -> Result<Kept, Failure> + Send>;
/// Nothing that must not be disturbed runs now.
pub type Free = Box<dyn Fn() -> bool + Send>;

pub struct Summaries(Arc<Shared>);

/// The user's changes and the worker's results in one file: never at the same time.
static FILES: Mutex<()> = Mutex::new(());

fn files() -> MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Does one correction of the user's; false: the summary is not what they saw any more.
pub fn edit(rec: &records::Record, e: &Edit) -> Result<bool, String> {
    let _one = files();
    let Some(s) = Summary::load(rec)? else { return Ok(false) };
    let mut s = s.named(&Talk::of(rec));
    if !s.edit(e) {
        return Ok(false);
    }
    s.save(rec).map(|()| true)
}

pub fn choose(rec: &records::Record, choice: &Choice) -> Result<(), String> {
    let _one = files();
    compare::choose(rec, &Talk::of(rec), choice)
}

fn text(e: impl std::fmt::Display) -> Error {
    Error::Failed(e.to_string())
}

type Seen = Box<dyn Fn(&Target, Models)>;

/// How a summary by a server is made: what may change meanwhile, and who hears of it.
pub(crate) struct ByServer<N> {
    /// the settings at any moment of the work
    pub now: N,
    pub keys: Keys,
    pub times: Times,
    /// what an own server says of itself, asked before the work
    pub seen: Seen,
}

/// By the server the user connected.
pub(crate) fn write_by_server<N: Fn() -> ServerSettings + Send + Sync + 'static>(by: ByServer<N>, dir: &Path, detailed: bool, stop: Arc<AtomicBool>, tell: &(dyn Fn(Stage) + Sync)) -> Result<Kept, Failure> {
    let begun = (by.now)();
    let target = begun.target().ok_or(Error::from(Fault::NotConnected))?;
    let server = Some((target.name.clone(), target.address.local()));
    asked_of_server(by, &begun, target, dir, detailed, stop, tell).map_err(|why| Failure { why, server })
}

fn asked_of_server<N: Fn() -> ServerSettings + Send + Sync + 'static>(by: ByServer<N>, begun: &ServerSettings, mut target: Target, dir: &Path, detailed: bool, stop: Arc<AtomicBool>, tell: &(dyn Fn(Stage) + Sync)) -> Result<Kept, Error> {
    let rec = records::open(dir, std::time::SystemTime::now()).map_err(text)?;
    let talk = Talk::of(&rec);
    let hidden = begun.hides();
    let gate = summary_server::gate(by.now, by.keys, hidden);
    if target.service == Service::Own {
        let key = gate(&target)?;
        let mut known = None;
        if begun.stays() {
            // the names go and nothing was asked only because of what this program is: is it still the one
            let m = models::models(target.service, &target.address, key.as_ref(), &stop)?;
            let still = own::still(&target, begun.engine, &m);
            if still.is_err() {
                (by.seen)(&target, m);
                still?;
            } else {
                known = Some(m);
            }
        }
        let ready = own::ready(&target, begun.engine, known.as_ref(), key.as_ref(), by.times, &stop)?;
        target.context = ready.context.unwrap_or(target.context);
        target.places = ready.places;
    }
    let sent = if hidden { talk.hidden() } else { talk.clone() };
    let make = |target: &Target| summary::make(&sent, &Remote::new(target.clone(), gate.clone(), stop.clone(), by.times), detailed, &|s| tell(Stage::Working(s)));
    let mut made = make(&target);
    if made == Err(Fault::TooLong.into())
        && let Some(n) = summary::smaller(&sent, target.context)
    {
        target.context = n;
        made = make(&target);
    }
    let s = made?;
    if stop.load(Ordering::SeqCst) {
        return Err(Error::Stopped);
    }
    keep(&rec, &talk, &s)
}

fn write(store: &Store, dir: &Path, detailed: bool, stop: Arc<AtomicBool>, tell: &(dyn Fn(Stage) + Sync)) -> Result<Kept, Failure> {
    if summary_model::BUILT_IN {
        return Ok(write_here(store, dir, detailed, stop, tell)?);
    }
    let by = ByServer { now: summary_server::now, keys: Keys::default(), times: Times::default(), seen: Box::new(summary_server::tell_seen) };
    write_by_server(by, dir, detailed, stop, tell)
}

fn write_here(store: &Store, dir: &Path, detailed: bool, stop: Arc<AtomicBool>, tell: &(dyn Fn(Stage) + Sync)) -> Result<Kept, Error> {
    let rec = records::open(dir, std::time::SystemTime::now()).map_err(text)?;
    let talk = Talk::of(&rec);
    let pick = summary_model::pick(store).ok_or_else(|| text("no model"))?;
    let (folder, _lease) = store.lease(pick.model).map_err(|s| Error::Failed(format!("{}: {s:?}", pick.model.id)))?;
    let setup = pick.setup(&folder).map_err(text)?;
    let server = server::Server::start(&setup, stop)?;
    let s = summary::make(&talk, &server, detailed, &|s| tell(Stage::Working(s)))?;
    keep(&rec, &talk, &s)
}

fn keep(rec: &records::Record, talk: &Talk, s: &Summary) -> Result<Kept, Error> {
    let _one = files();
    if Summary::load(rec).is_err() {
        // it may hold the user's own words
        std::fs::rename(rec.dir.join(summary::FILE), rec.dir.join("summary-unread.json")).map_err(text)?;
    }
    compare::keep(rec, talk, s).map_err(Error::Failed)
}

impl Summaries {
    /// `moved`: the summary of some record got further (see `stage`).
    pub fn start(store: Store, free: Free, moved: Tick) -> Result<Summaries, String> {
        Summaries::with(Box::new(move |dir, detailed, stop, tell| write(&store, dir, detailed, stop, tell)), free, moved, ROOM)
    }

    fn with(work: Work, free: Free, moved: Tick, room: Duration) -> Result<Summaries, String> {
        let shared: Arc<Shared> = Arc::default();
        let mine = shared.clone();
        std::thread::Builder::new()
            .name("summaries".into())
            .spawn(move || {
                loop {
                    let job = next(&mine, &free);
                    let begun = Instant::now();
                    moved();
                    let tell = |stage: Stage| {
                        if let Some(r) = lock(&mine).running.as_mut() {
                            r.stage = stage;
                        }
                        moved();
                    };
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&job.dir, job.detailed, job.stop.clone(), &tell))).unwrap_or_else(|_| Err(text("stopped by an error").into()));
                    if matches!(r, Ok(Kept::Same) | Err(_)) {
                        while begun.elapsed() < SEEN && !job.stop.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    }
                    {
                        let mut s = lock(&mine);
                        s.running = None;
                        match r {
                            // stopped, also when its record was deleted under it
                            _ if job.stop.load(Ordering::SeqCst) => {}
                            Ok(Kept::Same) => {
                                s.same.insert(job.dir);
                            }
                            Ok(_) | Err(Failure { why: Error::Stopped, .. }) => {}
                            Err(Failure { why: Error::NoRoom { .. }, .. }) if job.auto => s.later.push((Instant::now() + room, job)),
                            Err(e) => {
                                s.failed.insert(job.dir, e);
                            }
                        }
                    }
                    moved();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Summaries(shared))
    }

    /// Queues the summary of `dir`; nothing when it is asked already.
    pub fn add(&self, dir: PathBuf, detailed: bool) {
        self.queue(dir, detailed, false);
    }

    /// The same by the rules, for a record without a summary: not after the user stopped it or it failed.
    pub fn add_auto(&self, dir: PathBuf, detailed: bool) {
        self.queue(dir, detailed, true);
    }

    fn queue(&self, dir: PathBuf, detailed: bool, auto: bool) {
        let mut s = lock(&self.0);
        if s.waiting.iter().any(|j| j.dir == dir) || s.running.as_ref().is_some_and(|r| r.is(&dir)) {
            return;
        }
        if auto && (s.refused.contains(&dir) || s.failed.contains_key(&dir) || s.later.iter().any(|(_, j)| j.dir == dir)) {
            return;
        }
        s.forget(&dir);
        s.waiting.push_back(Job { dir, detailed, auto, stop: Arc::default() });
        self.0.came.notify_all();
    }

    /// Those begun by the rules and not finished.
    pub fn autos(&self) -> Vec<PathBuf> {
        let s = lock(&self.0);
        let queued = s.waiting.iter().chain(s.later.iter().map(|(_, j)| j)).filter(|j| j.auto).map(|j| j.dir.clone());
        queued.chain(s.running.iter().filter(|r| r.auto && r.is(&r.dir)).map(|r| r.dir.clone())).collect()
    }

    /// The rules do not want it any more; they may again.
    pub fn drop_auto(&self, dir: &Path) {
        lock(&self.0).end(dir);
    }

    /// Stops the summary of `dir`, running or waiting, and forgets why it failed.
    pub fn stop(&self, dir: &Path) {
        let mut s = lock(&self.0);
        let ended = s.end(dir);
        s.forget(dir);
        if ended {
            s.refused.insert(dir.to_path_buf());
        }
    }

    /// Ends all of them, asked by whomever.
    pub fn stop_all(&self) {
        let mut s = lock(&self.0);
        s.waiting.clear();
        s.later.clear();
        if let Some(r) = &s.running {
            r.stop.store(true, Ordering::SeqCst);
        }
    }

    pub fn busy(&self) -> bool {
        let s = lock(&self.0);
        s.running.is_some() || !s.waiting.is_empty()
    }

    /// None: nothing asked, stopped or done.
    pub fn stage(&self, dir: &Path) -> Option<Stage> {
        let s = lock(&self.0);
        // one stopped may take a moment to end, and be asked again meanwhile
        if let Some(r) = s.running.as_ref().filter(|r| r.is(dir)) {
            return Some(r.stage.clone());
        }
        if s.waiting.iter().any(|j| j.dir == dir) {
            return Some(Stage::Waiting);
        }
        if s.later.iter().any(|(_, j)| j.dir == dir) {
            return Some(Stage::NoRoomYet);
        }
        if s.same.contains(dir) {
            return Some(Stage::Same);
        }
        s.failed.get(dir).cloned().map(Stage::Failed)
    }
}

impl State {
    /// How the last one of `dir` ended, told or not.
    fn forget(&mut self, dir: &Path) {
        self.failed.remove(dir);
        self.same.remove(dir);
        self.refused.remove(dir);
        self.later.retain(|(_, j)| j.dir != dir);
    }

    /// Ends the one of `dir`, wherever it is; true: there was one.
    fn end(&mut self, dir: &Path) -> bool {
        let before = self.waiting.len() + self.later.len();
        self.waiting.retain(|j| j.dir != dir);
        self.later.retain(|(_, j)| j.dir != dir);
        if let Some(r) = self.running.as_ref().filter(|r| r.is(dir)) {
            r.stop.store(true, Ordering::SeqCst);
            return true;
        }
        self.waiting.len() + self.later.len() < before
    }
}

/// Waits for a summary to be asked and for its time; it is the running one from then on.
fn next(shared: &Shared, free: &Free) -> Job {
    let mut s = lock(shared);
    loop {
        let now = Instant::now();
        while let Some(i) = s.later.iter().position(|(t, _)| *t <= now) {
            let (_, job) = s.later.remove(i);
            s.waiting.push_back(job);
        }
        if s.waiting.is_empty() {
            s = match s.later.iter().map(|(t, _)| *t).min() {
                Some(t) => shared.came.wait_timeout(s, t - now).unwrap_or_else(|e| e.into_inner()).0,
                None => shared.came.wait(s).unwrap_or_else(|e| e.into_inner()),
            };
            continue;
        }
        // asked without the lock: `free` takes locks of its own
        drop(s);
        let now = free();
        s = lock(shared);
        if !now {
            s = shared.came.wait_timeout(s, LOOK).unwrap_or_else(|e| e.into_inner()).0;
            continue;
        }
        if let Some(j) = s.waiting.pop_front() {
            s.running = Some(Running { dir: j.dir.clone(), auto: j.auto, stop: j.stop.clone(), stage: Stage::Starting });
            return j;
        }
    }
}

/// The record's summary with the names of now; an unreadable file is told, never taken for none.
pub fn of(rec: &records::Record) -> Result<Option<(Summary, Talk)>, String> {
    Ok(Summary::load(rec)?.map(|s| {
        let talk = Talk::of(rec);
        (s.named(&talk), talk)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    /// Tells each record it begins; works until the record's name says how it ends, or it is stopped.
    fn worker(free: Arc<AtomicBool>) -> (Summaries, Receiver<PathBuf>) {
        let (tx, rx) = channel();
        let work: Work = Box::new(move |dir, _, stop, tell| {
            tx.send(dir.to_path_buf()).unwrap();
            tell(Stage::Working(Shown { step: summary::Step::Writing, percent: None, so_far: Summary::default() }));
            match dir.to_str() {
                Some("fails") => Err(Error::Silent.into()),
                Some("panics") => panic!("on purpose"),
                Some("long") => {
                    while !stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(text("the record is gone").into())
                }
                Some("same") => Ok(Kept::Same),
                Some("full") => Err(Error::NoRoom { needed_mb: 2, free_mb: Some(1) }.into()),
                _ => Ok(Kept::First),
            }
        });
        let s = Summaries::with(work, Box::new(move || free.load(Ordering::SeqCst)), Arc::new(|| {}), Duration::from_millis(300)).unwrap();
        (s, rx)
    }

    fn until(what: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !what() {
            assert!(t.elapsed() < Duration::from_secs(5), "it never came");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn one_at_a_time_and_only_when_nothing_else_runs() {
        let free = Arc::new(AtomicBool::new(false));
        let (s, began) = worker(free.clone());
        let (long, b) = (PathBuf::from("long"), PathBuf::from("b"));
        for _ in 0..2 {
            s.add(long.clone(), false);
            s.add(b.clone(), false);
        }
        assert!(began.recv_timeout(Duration::from_millis(100)).is_err(), "a recording is not disturbed");
        assert_eq!(s.stage(&long), Some(Stage::Waiting));
        free.store(true, Ordering::SeqCst);
        assert_eq!(began.recv_timeout(Duration::from_secs(5)).unwrap(), long);
        until(|| matches!(s.stage(&long), Some(Stage::Working(_))));
        assert_eq!(s.stage(&b), Some(Stage::Waiting));
        s.stop(&long);
        assert_eq!(s.stage(&long), None, "at once, and what it ends with is no failure");
        assert_eq!(began.recv_timeout(Duration::from_secs(5)).unwrap(), b);
        until(|| s.stage(&b).is_none());
        assert_eq!(s.stage(&long), None);
        assert!(began.try_recv().is_err(), "each asked once");
    }

    #[test]
    fn a_failure_stays_until_it_is_asked_again_and_a_panic_ends_nothing_else() {
        let (s, began) = worker(Arc::new(AtomicBool::new(true)));
        for name in ["fails", "panics"] {
            let d = PathBuf::from(name);
            s.add(d.clone(), false);
            until(|| matches!(s.stage(&d), Some(Stage::Failed(_))));
            s.add(d.clone(), false);
            std::thread::sleep(SEEN / 2);
            assert!(matches!(s.stage(&d), Some(Stage::Starting | Stage::Working(_))), "a failure at once: the work is seen first");
            until(|| matches!(s.stage(&d), Some(Stage::Failed(_))));
            s.stop(&d);
            assert_eq!(s.stage(&d), None);
        }
        assert_eq!(began.iter().take(4).count(), 4);
    }

    #[test]
    fn one_stopped_can_be_asked_again_at_once() {
        let (s, began) = worker(Arc::new(AtomicBool::new(true)));
        let long = PathBuf::from("long");
        s.add(long.clone(), false);
        began.recv_timeout(Duration::from_secs(5)).unwrap();
        s.stop(&long);
        s.add(long.clone(), false);
        assert!(s.stage(&long).is_some());
        began.recv_timeout(Duration::from_secs(5)).unwrap();
        until(|| matches!(s.stage(&long), Some(Stage::Working(_))));
        s.stop(&long);
    }

    #[test]
    fn one_made_by_itself_waits_for_room_and_the_users_stop_holds() {
        let (s, began) = worker(Arc::new(AtomicBool::new(true)));
        let (full, long) = (PathBuf::from("full"), PathBuf::from("long"));
        let next = || began.recv_timeout(Duration::from_secs(5)).unwrap();
        s.add_auto(full.clone(), false);
        assert_eq!((next(), next()), (full.clone(), full.clone()), "tried again");
        until(|| s.stage(&full) == Some(Stage::NoRoomYet));
        assert!(!s.busy(), "a wait of minutes holds nothing up");
        assert_eq!(s.autos(), std::slice::from_ref(&full));
        s.drop_auto(&full);
        assert_eq!((s.stage(&full), s.autos().len()), (None, 0));
        s.add(full.clone(), false);
        assert_eq!(next(), full);
        until(|| matches!(s.stage(&full), Some(Stage::Failed(_))));
        s.add_auto(full.clone(), false);
        assert!(began.recv_timeout(Duration::from_millis(100)).is_err(), "one that failed is not repeated by itself");
        s.add_auto(long.clone(), false);
        assert_eq!(next(), long);
        s.stop(&long);
        s.add_auto(long.clone(), false);
        assert!(began.recv_timeout(Duration::from_millis(100)).is_err() && s.stage(&long).is_none(), "the user stopped it");
        s.add(long.clone(), false);
        assert_eq!(next(), long);
        assert!(s.autos().is_empty(), "asked by the user: the rules do not end it");
        s.stop(&long);
    }

    #[test]
    fn the_same_again_is_told_until_it_is_seen() {
        let (s, _began) = worker(Arc::new(AtomicBool::new(true)));
        let same = PathBuf::from("same");
        s.add(same.clone(), false);
        until(|| s.stage(&same) == Some(Stage::Same));
        s.stop(&same);
        assert_eq!(s.stage(&same), None);
        s.add_auto(same.clone(), false);
        until(|| s.stage(&same) == Some(Stage::Same));
    }

    #[test]
    fn a_waiting_one_stopped_is_never_begun() {
        let free = Arc::new(AtomicBool::new(false));
        let (s, began) = worker(free.clone());
        s.add("a".into(), false);
        s.add("b".into(), false);
        s.stop(Path::new("a"));
        free.store(true, Ordering::SeqCst);
        assert_eq!(began.recv_timeout(Duration::from_secs(5)).unwrap(), PathBuf::from("b"));
        assert_eq!(s.stage(Path::new("a")), None);
    }
}
