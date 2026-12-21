//! The summaries of records: asked one at a time on a thread of their own, after the recording and the records' passes.
//! The model's process lives only while there is something to ask it.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use catalog::Task;
use catalog::store::Store;
use summary::{Error, Shown, Summary, Talk, server};

use crate::recording::Tick;

/// How often a summary that waits for a recording or a pass looks again.
const LOOK: Duration = Duration::from_millis(500);

/// Where the summary of a record is.
#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    /// behind another summary, a recording or a pass
    Waiting,
    /// the model is loaded into the video card
    Starting,
    Working(Shown),
    Failed(Error),
}

struct Job {
    dir: PathBuf,
    detailed: bool,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Job>,
    running: Option<(PathBuf, Arc<AtomicBool>, Stage)>,
    /// kept until it is asked again or the record goes
    failed: HashMap<PathBuf, Error>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    came: Condvar,
}

fn lock(s: &Shared) -> MutexGuard<'_, State> {
    s.state.lock().unwrap_or_else(|e| e.into_inner())
}

type Work = Box<dyn Fn(&Path, bool, Arc<AtomicBool>, &(dyn Fn(Stage) + Sync)) -> Result<(), Error> + Send>;
/// Nothing that must not be disturbed runs now.
pub type Free = Box<dyn Fn() -> bool + Send>;

pub struct Summaries(Arc<Shared>);

/// The model that writes summaries: the first of the catalog that is downloaded.
pub fn model(store: &Store) -> Option<&'static catalog::Model> {
    catalog::all().iter().find(|m| m.does(Task::Summaries) && store.status(m) == catalog::store::Status::Ready)
}

fn text(e: impl std::fmt::Display) -> Error {
    Error::Failed(e.to_string())
}

fn write(store: &Store, dir: &Path, detailed: bool, stop: Arc<AtomicBool>, tell: &(dyn Fn(Stage) + Sync)) -> Result<(), Error> {
    let rec = records::open(dir, std::time::SystemTime::now()).map_err(text)?;
    let talk = Talk::of(&rec);
    let m = model(store).ok_or_else(|| text("no model"))?;
    let (folder, _lease) = store.lease(m).map_err(|s| Error::Failed(format!("{}: {s:?}", m.id)))?;
    let setup = server::Setup {
        exe: catalog::llama::server(m, &folder).map_err(text)?,
        model: folder.join(catalog::llama::MODEL),
        id: m.id.clone(),
        context: m.context,
        needs_mb: m.video_mb,
    };
    let server = server::Server::start(&setup, stop)?;
    let s = summary::make(&talk, &server, detailed, &|s| tell(Stage::Working(s)))?;
    if Summary::load(&rec).is_err() {
        // it may hold the user's own words
        std::fs::rename(dir.join(summary::FILE), dir.join("summary-unread.json")).map_err(text)?;
    }
    s.save(&rec).map_err(Error::Failed)
}

impl Summaries {
    /// `moved`: the summary of some record got further (see `stage`).
    pub fn start(store: Store, free: Free, moved: Tick) -> Result<Summaries, String> {
        Summaries::with(Box::new(move |dir, detailed, stop, tell| write(&store, dir, detailed, stop, tell)), free, moved)
    }

    fn with(work: Work, free: Free, moved: Tick) -> Result<Summaries, String> {
        let shared: Arc<Shared> = Arc::default();
        let mine = shared.clone();
        std::thread::Builder::new()
            .name("summaries".into())
            .spawn(move || {
                loop {
                    let job = next(&mine, &free);
                    moved();
                    let tell = |stage: Stage| {
                        if let Some(r) = lock(&mine).running.as_mut() {
                            r.2 = stage;
                        }
                        moved();
                    };
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&job.dir, job.detailed, job.stop.clone(), &tell))).unwrap_or_else(|_| Err(text("stopped by an error")));
                    {
                        let mut s = lock(&mine);
                        s.running = None;
                        match r {
                            // also when its record was deleted under it
                            Err(e) if e != Error::Stopped && !job.stop.load(Ordering::SeqCst) => {
                                s.failed.insert(job.dir, e);
                            }
                            _ => {}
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
        let mut s = lock(&self.0);
        if s.waiting.iter().any(|j| j.dir == dir) || s.running.as_ref().is_some_and(|r| r.0 == dir && !r.1.load(Ordering::SeqCst)) {
            return;
        }
        s.failed.remove(&dir);
        s.waiting.push_back(Job { dir, detailed, stop: Arc::default() });
        self.0.came.notify_all();
    }

    /// Stops the summary of `dir`, running or waiting, and forgets why it failed.
    pub fn stop(&self, dir: &Path) {
        let mut s = lock(&self.0);
        s.waiting.retain(|j| j.dir != dir);
        s.failed.remove(dir);
        if let Some((d, stop, _)) = &s.running
            && d == dir
        {
            stop.store(true, Ordering::SeqCst);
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
        if let Some((_, _, stage)) = s.running.as_ref().filter(|r| r.0 == dir && !r.1.load(Ordering::SeqCst)) {
            return Some(stage.clone());
        }
        if s.waiting.iter().any(|j| j.dir == dir) {
            return Some(Stage::Waiting);
        }
        s.failed.get(dir).cloned().map(Stage::Failed)
    }
}

/// Waits for a summary to be asked and for its time; it is the running one from then on.
fn next(shared: &Shared, free: &Free) -> Job {
    let mut s = lock(shared);
    loop {
        if s.waiting.is_empty() {
            s = shared.came.wait(s).unwrap_or_else(|e| e.into_inner());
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
            s.running = Some((j.dir.clone(), j.stop.clone(), Stage::Starting));
            return j;
        }
    }
}

/// The record's summary as its page needs it; an unreadable file is told, never taken for none.
pub fn of(rec: &records::Record) -> Result<Option<(Summary, Talk)>, String> {
    Ok(Summary::load(rec)?.map(|s| (s, Talk::of(rec))))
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
                Some("fails") => Err(Error::Silent),
                Some("panics") => panic!("on purpose"),
                Some("long") => {
                    while !stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(text("the record is gone"))
                }
                _ => Ok(()),
            }
        });
        let s = Summaries::with(work, Box::new(move || free.load(Ordering::SeqCst)), Arc::new(|| {})).unwrap();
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
