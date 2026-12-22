//! The data folder in Система: what the window shows, and a move from the person's choice to the restart that
//! finishes it (`data_move` does the files).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use settings_window::{DataState, DataView};
use texts::tr;

use crate::data_move::{self, Failed, Look};
use crate::models_ui::size_label;

/// Files are being copied: recording, dictation and updates wait.
static COPYING: AtomicBool = AtomicBool::new(false);

pub fn copying() -> bool {
    COPYING.load(Ordering::SeqCst)
}

/// What the window was told last: a window opened later is told the same.
static VIEW: Mutex<Option<DataView>> = Mutex::new(None);

fn tell(v: DataView) {
    if let Ok(mut l) = VIEW.lock() {
        *l = Some(v.clone());
    }
    pill::on_ui(move || settings_window::data_folder(v));
}

/// Tells a window opened just now.
pub fn show_again() {
    if let Some(v) = VIEW.lock().ok().and_then(|v| v.clone()) {
        pill::on_ui(move || settings_window::data_folder(v));
    }
}

/// How a move goes, for one run of Movo.
pub struct Data {
    /// the settings folder
    dir: PathBuf,
    /// the folder asked about
    to: Option<PathBuf>,
    look: Option<Look>,
    waiting: bool,
    stop: Option<Arc<AtomicBool>>,
}

/// What the person's step leads to.
#[derive(Debug, PartialEq)]
pub enum Next {
    Nothing,
    /// save this `data_dir` (and `data_old`) and restart
    Restart { data_dir: String, old: Vec<String> },
}

impl Data {
    pub fn new(dir: &Path) -> Data {
        Data { dir: dir.to_path_buf(), to: None, look: None, waiting: false, stop: None }
    }

    fn base(&self) -> DataView {
        DataView { path: records::place::data().display().to_string(), custom: records::place::chosen().is_some(), ..DataView::default() }
    }

    pub fn show(&self, state: DataState) {
        let mut v = self.base();
        if let Some(to) = &self.to {
            v.to = to.display().to_string();
        }
        v.state = state;
        tell(v);
    }

    /// A folder was chosen (or the usual one, `back`).
    pub fn pick(&mut self, to: PathBuf) {
        if copying() || self.waiting {
            return;
        }
        let parts = data_move::parts(&self.dir);
        let size = data_move::size(&parts);
        let look = data_move::look(&parts, &to, &size);
        let mut v = self.base();
        v.to = to.display().to_string();
        v.records = size.records;
        let free = catalog::download::free_space(&to).map(size_label).unwrap_or_default();
        v.sizes = [size_label(size.bytes[0]), size_label(size.bytes[1]), size_label(size.bytes[2]), size_label(size.total())];
        v.free = free;
        v.state = match &look {
            Look::Same => DataState::Idle,
            Look::Inside => DataState::Inside,
            Look::Found(there) => {
                v.records = there.records;
                v.sizes = [size_label(there.bytes[0]), size_label(there.bytes[1]), String::new(), String::new()];
                DataState::Found
            }
            Look::Short { need, free } => {
                v.sizes[3] = size_label(*need);
                v.free = size_label(*free);
                DataState::Short
            }
            Look::Ready { cloud } => DataState::Ask { cloud: *cloud },
        };
        self.to = Some(to);
        self.look = Some(look);
        tell(v);
    }

    /// «Перенести»: now when Movo is `free`, else as soon as it is.
    pub fn go(&mut self, free: bool, done: impl FnOnce(Result<(), Failed>) + Send + 'static) {
        if !matches!(self.look, Some(Look::Ready { .. })) || copying() {
            return;
        }
        if free {
            self.start(done);
        } else {
            self.waiting = true;
            self.show(DataState::Waiting);
        }
    }

    /// Movo may have become free: a waiting move starts.
    pub fn tick(&mut self, free: bool, done: impl FnOnce(Result<(), Failed>) + Send + 'static) {
        if self.waiting && free {
            self.waiting = false;
            self.start(done);
        }
    }

    fn start(&mut self, done: impl FnOnce(Result<(), Failed>) + Send + 'static) {
        let Some(to) = self.to.clone() else { return };
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        COPYING.store(true, Ordering::SeqCst);
        self.show(DataState::Moving(0.0));
        let parts = data_move::parts(&self.dir);
        let base = self.base();
        let shown_to = to.display().to_string();
        let spawned = std::thread::Builder::new().name("data-move".into()).spawn(move || {
            let mut at = Instant::now();
            let r = data_move::copy(&parts, &to, &stop, |done, total| {
                if at.elapsed() >= Duration::from_millis(200) {
                    at = Instant::now();
                    let p = if total == 0 { 100.0 } else { done as f32 * 100.0 / total as f32 };
                    tell(DataView { to: shown_to.clone(), state: DataState::Moving(p), ..base.clone() });
                }
            });
            done(r);
        });
        if spawned.is_err() {
            self.stop = None;
            COPYING.store(false, Ordering::SeqCst);
            self.show(DataState::Failed(tr("Не вдалося почати перенесення.").into()));
        }
    }

    /// «Скасувати» of the copy, «Не переносити» of the wait.
    pub fn stop(&mut self) {
        if let Some(s) = &self.stop {
            s.store(true, Ordering::SeqCst);
        } else if self.waiting {
            self.waiting = false;
            self.show(DataState::Idle);
        }
    }

    /// The copy ended.
    pub fn copied(&mut self, r: Result<(), Failed>) -> Next {
        self.stop = None;
        COPYING.store(false, Ordering::SeqCst);
        let Some(to) = self.to.clone() else { return Next::Nothing };
        match r {
            Ok(()) => Next::Restart { data_dir: self.data_dir_for(&to), old: data_move::left_behind(&data_move::parts(&self.dir), &to) },
            Err(Failed::Stopped) => {
                self.show(DataState::Idle);
                Next::Nothing
            }
            Err(Failed::Error(e)) => {
                self.show(DataState::Failed(e));
                Next::Nothing
            }
        }
    }

    /// «Працювати з цією папкою».
    pub fn use_there(&mut self) -> Next {
        match (&self.to, &self.look) {
            (Some(to), Some(Look::Found(_))) if !copying() => Next::Restart { data_dir: self.data_dir_for(to), old: Vec::new() },
            _ => Next::Nothing,
        }
    }

    /// The setting for data in `to`: empty for the usual place of an installed copy.
    fn data_dir_for(&self, to: &Path) -> String {
        let usual = records::place::usual();
        if data_move::same(to, &usual) && data_move::same(&self.dir, &usual) { String::new() } else { to.display().to_string() }
    }

    pub fn seen(&mut self) {
        if !copying() && !self.waiting {
            self.to = None;
            self.look = None;
            self.show(DataState::Idle);
        }
    }
}

/// Starts this program again after this process ends (the new one waits for it), with `--moved`.
pub fn restart(exe: &Path) -> Result<(), String> {
    std::process::Command::new(exe).args([MOVED, &std::process::id().to_string()]).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// The argument of a start that finishes a move: the process to wait for follows it.
pub const MOVED: &str = "--moved";

/// Waits (at most half a minute) for process `pid` to end.
pub fn wait_for(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: a handle opened here and closed once.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 30_000);
            let _ = CloseHandle(h);
        }
    }
}
