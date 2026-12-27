//! What other programs play while the user dictates: left alone, made quieter, or paused, and given back afterwards.
//! Windows remembers a program's volume, so what was turned down is written to a file first: a crash of Movo never
//! leaves a program quiet for good. Everything runs on a thread of its own, dictation never waits for it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// Values of the `music` setting.
pub const MODES: [&str; 3] = ["keep", "quiet", "pause"];
pub const FILE: &str = "music.json";
/// The share of its volume a program keeps while the user speaks.
const QUIET: f32 = 0.2;
const SAME: f32 = 0.01;
/// How long a full change of the volume takes, down and back.
const DOWN: Duration = Duration::from_millis(300);
const UP: Duration = Duration::from_millis(600);
const STEP: Duration = Duration::from_millis(16);
/// How often a program that is not there any more is looked for, to give its volume back.
const RETRY: Duration = Duration::from_secs(5);

/// One sound of a program (a program may have several).
trait One {
    /// Its volume; None: it is not there any more.
    fn get(&self) -> Option<f32>;
    /// false: Windows refused.
    fn set(&self, volume: f32) -> bool;
}

struct Heard<O> {
    /// the same for every sound of a program and after it starts again
    id: String,
    /// this very sound
    key: String,
    active: bool,
    one: O,
}

trait Sound {
    type One: One;
    /// A program both holds the microphone and plays sound.
    fn call(&mut self) -> bool;
    /// Pauses every player that plays now; the ones that did stop.
    fn pause(&mut self) -> Vec<String>;
    /// Starts a player again, unless it is not paused any more.
    fn play(&mut self, id: &str);
    fn sounds(&mut self) -> Vec<Heard<Self::One>>;
}

/// What the file holds about one lowered sound. `moving`: a fade runs, so its volume may be anywhere between the two.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    id: String,
    before: f32,
    now: f32,
    moving: bool,
}

struct Low<O> {
    row: Row,
    held: Option<Held<O>>,
    /// every volume it was given: a sound its program starts meanwhile begins with one of them
    given: Vec<f32>,
}

struct Held<O> {
    key: String,
    one: O,
    /// the volume it was last given
    at: f32,
}

impl<O> Low<O> {
    fn fits(&self, v: f32) -> bool {
        let r = &self.row;
        v > 0.0 && ((v - r.now).abs() < SAME || (r.moving && v >= r.now && v < r.before + SAME))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Down,
    Up,
}

struct Rules<S: Sound> {
    sound: S,
    file: PathBuf,
    /// what the file holds
    written: Vec<Row>,
    paused: Vec<String>,
    /// the loudest first
    low: Vec<Low<S::One>>,
    /// sounds whose volume the person moved
    theirs: Vec<String>,
    fade: Option<Way>,
    /// sounds that began during this way up were looked for
    looked: bool,
}

fn load(file: &Path) -> Vec<Row> {
    let Ok(text) = std::fs::read(file) else { return vec![] };
    let read = |v: &Value| {
        let share = |k: &str| v[k].as_f64().filter(|n| (0.0..=1.0).contains(n)).map(|n| n as f32);
        let moving = v.get("moving").map_or(Some(false), Value::as_bool)?;
        Some(Row { id: v["id"].as_str()?.into(), before: share("before")?, now: share("now")?, moving })
    };
    let list = serde_json::from_slice::<Value>(&text).ok().and_then(|v| v.as_array()?.iter().map(read).collect::<Option<Vec<_>>>());
    list.unwrap_or_else(|| {
        eprintln!("music: {} is not readable, deleted", file.display());
        let _ = std::fs::remove_file(file);
        vec![]
    })
}

fn save(file: &Path, rows: &[Row]) -> std::io::Result<()> {
    if rows.is_empty() {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let list: Vec<Value> = rows.iter().map(|r| json!({ "id": r.id, "before": r.before, "now": r.now, "moving": r.moving })).collect();
    let new = file.with_extension("json.new");
    std::fs::write(&new, Value::from(list).to_string())?;
    std::fs::rename(&new, file)
}

impl<S: Sound> Rules<S> {
    fn new(sound: S, file: PathBuf) -> Rules<S> {
        let written = load(&file);
        let low = written.iter().map(|r| Low { row: r.clone(), held: None, given: vec![r.now] }).collect();
        Rules { sound, file, written, paused: vec![], low, theirs: vec![], fade: None, looked: false }
    }

    fn begin(&mut self, mode: &str) {
        if mode != MODES[1] || self.sound.call() {
            self.end();
            if mode == MODES[2] && !self.sound.call() {
                self.paused = self.sound.pause();
            }
            return;
        }
        self.play();
        for (h, v) in self.find() {
            if h.active && v > SAME {
                self.theirs.retain(|k| *k != h.key);
                let row = Row { id: h.id, before: v, now: v * QUIET, moving: true };
                self.low.push(Low { row, held: Some(Held { key: h.key, one: h.one, at: v }), given: vec![] });
            }
        }
        self.held_move();
        if self.write() {
            self.fade = self.holds().then_some(Way::Down);
        } else {
            self.low.retain(|l| !l.given.is_empty());
            self.fade = self.holds().then_some(Way::Up);
        }
    }

    /// Everything comes back: at once what was paused, by a fade what was lowered.
    fn end(&mut self) {
        self.play();
        self.fade = None;
        if self.low.is_empty() {
            return;
        }
        self.find();
        self.held_move();
        if !self.write() {
            // a crash in the middle could not be made good
            self.jump();
        } else if self.holds() {
            (self.fade, self.looked) = (Some(Way::Up), false);
        }
    }

    /// Movo closes: no time for a fade.
    fn finish(&mut self) {
        self.play();
        self.fade = None;
        if !self.low.is_empty() {
            self.find();
            self.jump();
        }
    }

    /// The next step of the fade, `passed` after the one before.
    fn step(&mut self, passed: Duration) {
        let Some(way) = self.fade else { return };
        let full = if way == Way::Down { DOWN } else { UP };
        // the same share each time is an even change to the ear; a late step does not become a jump
        let share = QUIET.powf(passed.min(STEP * 2).as_secs_f32() / full.as_secs_f32());
        let theirs = &mut self.theirs;
        self.low.retain_mut(|l| {
            let Some(h) = &mut l.held else { return true };
            let Some(v) = h.one.get() else {
                l.held = None;
                return true;
            };
            if (v - h.at).abs() >= SAME {
                theirs.push(h.key.clone());
                return false;
            }
            let next = if way == Way::Down { (h.at * share).max(l.row.now) } else { (h.at / share).min(l.row.before) };
            if next == h.at {
                return true;
            }
            if h.one.set(next) {
                h.at = next;
                l.given.push(next);
            } else {
                l.held = None;
            }
            true
        });
        if self.arrived(way) {
            if way == Way::Up && !self.looked {
                self.looked = true;
                self.find();
                if !self.arrived(way) {
                    return;
                }
            }
            self.fade = None;
            if way == Way::Up {
                self.low.retain(|l| l.held.is_none());
            } else {
                self.low.iter_mut().filter(|l| l.held.is_some()).for_each(|l| l.row.moving = false);
            }
        }
        self.write();
    }

    fn arrived(&self, way: Way) -> bool {
        self.low.iter().filter_map(|l| l.held.as_ref().map(|h| h.at == if way == Way::Down { l.row.now } else { l.row.before })).all(|there| there)
    }

    fn holds(&self) -> bool {
        self.low.iter().any(|l| l.held.is_some())
    }

    fn held_move(&mut self) {
        self.low.iter_mut().filter(|l| l.held.is_some()).for_each(|l| l.row.moving = true);
    }

    fn play(&mut self) {
        for id in std::mem::take(&mut self.paused) {
            self.sound.play(&id);
        }
    }

    fn jump(&mut self) {
        self.low.retain(|l| match &l.held {
            Some(h) => !h.one.set(l.row.before),
            None => true,
        });
        self.write();
    }

    /// Matches what is lowered with the sounds there are now; gives the other sounds with their volumes. A sound whose
    /// volume the person moved is let go, a program that is not there stays noted.
    fn find(&mut self) -> Vec<(Heard<S::One>, f32)> {
        let mut there: Vec<_> = self.sound.sounds().into_iter().filter_map(|h| h.one.get().map(|v| (h, v))).collect();
        there.sort_by(|a, b| b.1.total_cmp(&a.1));
        let ids: Vec<String> = there.iter().map(|(h, _)| h.id.clone()).collect();
        let theirs = &mut self.theirs;
        self.low.retain_mut(|l| {
            let Some(h) = &l.held else { return true };
            match there.iter().position(|(t, _)| t.key == h.key) {
                Some(i) if (there[i].1 - h.at).abs() < SAME => drop(there.remove(i)),
                Some(_) => {
                    theirs.push(h.key.clone());
                    return false;
                }
                None => l.held = None,
            }
            true
        });
        // sounds of one program fade together, so the loudest of them is the one that was the loudest
        self.low.sort_by(|a, b| b.row.before.total_cmp(&a.row.before));
        let mut rest = vec![];
        for (h, v) in there {
            if !self.theirs.contains(&h.key) {
                if let Some(l) = self.low.iter_mut().find(|l| l.held.is_none() && l.row.id == h.id && l.fits(v)) {
                    l.held = Some(Held { key: h.key, one: h.one, at: v });
                    continue;
                }
                let started = |l: &&Low<S::One>| l.row.id == h.id && l.given.iter().any(|g| (g - v).abs() < SAME / 100.0) && v < l.row.before;
                if let Some(l) = self.low.iter().find(started) {
                    let (row, given) = (l.row.clone(), l.given.clone());
                    self.low.push(Low { row, held: Some(Held { key: h.key, one: h.one, at: v }), given });
                    continue;
                }
            }
            rest.push((h, v));
        }
        self.low.retain(|l| l.held.is_some() || !ids.contains(&l.row.id));
        if self.low.is_empty() {
            self.theirs.clear();
        }
        rest
    }

    /// Brings the file up to date; false: it could not be written.
    fn write(&mut self) -> bool {
        let rows: Vec<Row> = self.low.iter().map(|l| l.row.clone()).collect();
        if rows == self.written {
            return true;
        }
        match save(&self.file, &rows) {
            Ok(()) => {
                self.written = rows;
                true
            }
            Err(e) => {
                eprintln!("music: {}: {e}", self.file.display());
                false
            }
        }
    }
}

enum Do {
    Begin(String),
    End,
    Finish(Sender<()>),
}

/// The thread that keeps the other programs' sound.
pub struct Music(Sender<Do>);

impl Music {
    /// `dir`: where the file lies. What an earlier run left quiet is given back at once.
    pub fn start(dir: &Path) -> Music {
        let (tx, rx) = channel();
        let file = dir.join(FILE);
        let run = move || {
            let mut r = Rules::new(windows_sound::Windows::new(), file);
            r.end();
            work(&mut r, rx);
        };
        if let Err(e) = std::thread::Builder::new().name("music".into()).spawn(run) {
            eprintln!("music: {e}");
        }
        Music(tx)
    }

    pub fn begin(&self, mode: &str) {
        let _ = self.0.send(Do::Begin(mode.into()));
    }

    pub fn end(&self) {
        let _ = self.0.send(Do::End);
    }
}

impl Drop for Music {
    /// Movo closes: whatever is still quiet or paused is given back first.
    fn drop(&mut self) {
        let (tx, rx) = channel();
        if self.0.send(Do::Finish(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(3));
        }
    }
}

fn work<S: Sound>(r: &mut Rules<S>, rx: Receiver<Do>) {
    let mut speaking = false;
    let mut stepped = Instant::now();
    loop {
        let next = if r.fade.is_some() {
            // the wait of a channel is as coarse as Windows' clock ticks, a sleep is not
            std::thread::sleep(STEP.saturating_sub(stepped.elapsed()));
            rx.try_recv().map_err(|e| if e == TryRecvError::Empty { RecvTimeoutError::Timeout } else { RecvTimeoutError::Disconnected })
        } else if r.low.is_empty() || speaking {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(RETRY)
        };
        match next {
            Ok(Do::Begin(mode)) => {
                speaking = true;
                r.begin(&mode);
                stepped = Instant::now();
            }
            Ok(Do::End) => {
                speaking = false;
                r.end();
                stepped = Instant::now();
            }
            Ok(Do::Finish(done)) => {
                r.finish();
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) if r.fade.is_some() => {
                let passed = stepped.elapsed();
                stepped = Instant::now();
                r.step(passed);
            }
            Err(RecvTimeoutError::Timeout) => {
                r.end();
                stepped = Instant::now();
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

mod windows_sound {
    use std::collections::BTreeSet;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Player, GlobalSystemMediaTransportControlsSessionManager as Players, GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    use windows::Win32::Foundation::{CloseHandle, S_OK};
    use windows::Win32::Media::Audio::{
        AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
        eCapture, eRender,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::core::{Interface, PWSTR, Result};

    use super::{Heard, One, Sound};

    /// A player that does not answer is left alone after this long.
    const ANSWER: Duration = Duration::from_millis(1500);

    pub struct Windows {
        /// the players paused, to start the very same ones again
        paused: Vec<(String, Player)>,
    }

    struct Session {
        id: String,
        key: String,
        pid: u32,
        active: bool,
        one: Volume,
    }

    pub struct Volume {
        control: IAudioSessionControl2,
        volume: ISimpleAudioVolume,
    }

    impl One for Volume {
        fn get(&self) -> Option<f32> {
            // SAFETY: plain queries of interfaces owned here
            unsafe { if self.control.GetState().ok()? == AudioSessionStateExpired { None } else { self.volume.GetMasterVolume().ok() } }
        }

        fn set(&self, volume: f32) -> bool {
            // SAFETY: a plain call on an interface owned here
            unsafe { self.volume.SetMasterVolume(volume, std::ptr::null()) }.inspect_err(|e| eprintln!("music: {e}")).is_ok()
        }
    }

    impl Windows {
        pub fn new() -> Windows {
            // SAFETY: this thread is ours and keeps COM to its end
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Windows { paused: vec![] }
        }

        fn pause_those(&mut self, wanted: impl Fn(&Player) -> bool) -> Vec<String> {
            self.paused.clear();
            let Some(players) = answer(|tx| Players::RequestAsync()?.when(move |r| drop(tx.send(r)))) else { return vec![] };
            let Ok(list) = players.GetSessions() else { return vec![] };
            for p in list {
                if !wanted(&p) || status(&p) != Some(Status::Playing) || answer(|tx| p.TryPauseAsync()?.when(move |r| drop(tx.send(r)))) != Some(true) {
                    continue;
                }
                let id = format!("{} {}", p.SourceAppUserModelId().map(|s| s.to_string()).unwrap_or_default(), self.paused.len());
                self.paused.push((id, p));
            }
            self.paused.iter().map(|(id, _)| id.clone()).collect()
        }
    }

    /// Sound sessions of other programs on every active device; Windows' own sounds are not among them.
    fn sessions(flow: EDataFlow) -> Result<Vec<Session>> {
        let mut out = vec![];
        // SAFETY: COM calls on interfaces owned here; every result is checked
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let devices = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            for i in 0..devices.GetCount()? {
                let Ok(manager) = devices.Item(i).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else { continue };
                let Ok(list) = manager.GetSessionEnumerator() else { continue };
                for j in 0..list.GetCount().unwrap_or(0) {
                    let Ok(c) = list.GetSession(j).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
                    let (Ok(state), Ok(pid), Ok(volume)) = (c.GetState(), c.GetProcessId(), c.cast::<ISimpleAudioVolume>()) else { continue };
                    if state == AudioSessionStateExpired || pid == 0 || pid == std::process::id() || c.IsSystemSoundsSession() == S_OK {
                        continue;
                    }
                    let text = |name: PWSTR| {
                        let s = name.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(name.0 as _));
                        s
                    };
                    let (Ok(id), Ok(key)) = (c.GetSessionIdentifier().map(text), c.GetSessionInstanceIdentifier().map(text)) else { continue };
                    out.push(Session { id, key, pid, active: state == AudioSessionStateActive, one: Volume { control: c, volume } });
                }
            }
        }
        Ok(out)
    }

    fn sessions_or_none(flow: EDataFlow) -> Vec<Session> {
        sessions(flow).unwrap_or_else(|e| {
            eprintln!("music: {e}");
            vec![]
        })
    }

    fn exe(pid: u32) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: the handle is closed here, the buffer outlives the call
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
            let _ = CloseHandle(h);
            r.ok()?;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]).to_lowercase())
    }

    fn answer<T: Send + 'static>(ask: impl FnOnce(std::sync::mpsc::Sender<Result<T>>) -> Result<()>) -> Option<T> {
        let (tx, rx) = channel();
        ask(tx).ok()?;
        rx.recv_timeout(ANSWER).ok()?.ok()
    }

    fn status(p: &Player) -> Option<Status> {
        p.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok()
    }

    impl Sound for Windows {
        type One = Volume;

        fn call(&mut self) -> bool {
            let programs = |flow| sessions_or_none(flow).into_iter().filter(|s| s.active).filter_map(|s| exe(s.pid)).collect::<BTreeSet<_>>();
            let holding = programs(eCapture);
            !holding.is_empty() && !holding.is_disjoint(&programs(eRender))
        }

        fn pause(&mut self) -> Vec<String> {
            self.pause_those(|_| true)
        }

        fn play(&mut self, id: &str) {
            let Some(at) = self.paused.iter().position(|(i, _)| i == id) else { return };
            let (_, p) = self.paused.remove(at);
            // it said yes to the pause, but shows it a moment later
            let until = Instant::now() + ANSWER;
            while status(&p) == Some(Status::Playing) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(30));
            }
            if status(&p) == Some(Status::Paused) {
                answer(|tx| p.TryPlayAsync()?.when(move |r| drop(tx.send(r))));
            }
        }

        fn sounds(&mut self) -> Vec<Heard<Volume>> {
            sessions_or_none(eRender).into_iter().map(|s| Heard { id: s.id, key: s.key, active: s.active, one: s.one }).collect()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::*;
        use super::*;

        /// Needs a player of our own: MUSIC_PID is its process. Others are never touched: what it does not own is hidden.
        #[test]
        #[ignore = "needs a sounding program, see tools/check_music.py"]
        fn a_real_program_fades_and_gets_its_volume_back() {
            struct Only(Windows, String);
            impl Sound for Only {
                type One = Volume;
                fn call(&mut self) -> bool {
                    false
                }
                fn pause(&mut self) -> Vec<String> {
                    vec![]
                }
                fn play(&mut self, _: &str) {}
                fn sounds(&mut self) -> Vec<Heard<Volume>> {
                    self.0.sounds().into_iter().filter(|h| h.id == self.1).collect()
                }
            }
            let pid: u32 = std::env::var("MUSIC_PID").unwrap().parse().unwrap();
            let _com = Windows::new();
            let ours = sessions(eRender).unwrap().into_iter().find(|s| s.pid == pid && s.active).expect("the player sounds");
            let (id, one) = (ours.id, ours.one);
            let before = one.get().unwrap();
            let file = std::env::temp_dir().join(format!("movo-music-real-{}.json", std::process::id()));
            let (tx, rx) = channel();
            let (of, name) = (file.clone(), id.clone());
            let thread = std::thread::spawn(move || work(&mut Rules::new(Only(Windows::new(), name), of), rx));
            // every volume seen until `to`, and how long it took
            let watch = |to: f32| {
                let start = Instant::now();
                let mut seen = vec![one.get().unwrap()];
                while (seen[seen.len() - 1] - to).abs() > 0.0001 {
                    assert!(start.elapsed() < Duration::from_secs(3), "never at {to}: {seen:?}");
                    let v = one.get().unwrap();
                    if v != seen[seen.len() - 1] {
                        seen.push(v);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                let took = start.elapsed();
                let jump = seen.windows(2).map(|w| (w[0] / w[1]).max(w[1] / w[0])).fold(1.0, f32::max);
                println!("to {to}: {} steps in {} ms, the largest {jump:.2} times", seen.len() - 1, took.as_millis());
                (seen.len() - 1, took, jump)
            };
            tx.send(Do::Begin("quiet".into())).unwrap();
            let (steps, took, jump) = watch(before * QUIET);
            assert!(steps >= 9 && jump < 1.25 && (DOWN / 2..DOWN * 2).contains(&took));
            assert!(file.exists());
            tx.send(Do::End).unwrap();
            let (steps, took, jump) = watch(before);
            assert!(steps >= 18 && jump < 1.25 && (UP / 2..UP * 2).contains(&took));
            // Movo closes in the middle of a fade
            tx.send(Do::Begin("quiet".into())).unwrap();
            std::thread::sleep(DOWN / 2);
            assert!(one.get().unwrap() < before);
            let (done, finished) = channel();
            tx.send(Do::Finish(done)).unwrap();
            finished.recv_timeout(Duration::from_secs(2)).unwrap();
            assert_eq!(one.get(), Some(before));
            thread.join().unwrap();
            assert!(!file.exists());
            // Movo dies in the middle of a fade and starts again
            let mut r = Rules::new(Only(Windows::new(), id.clone()), file.clone());
            r.begin("quiet");
            (0..6).for_each(|_| r.step(STEP));
            let between = one.get().unwrap();
            assert!(between < before * 0.9 && between > before * QUIET * 1.1, "in the middle: {between}");
            drop(r);
            let mut r = Rules::new(Only(Windows::new(), id), file.clone());
            r.end();
            while r.fade.is_some() {
                r.step(STEP);
            }
            assert_eq!(one.get(), Some(before));
            assert!(!file.exists());
        }

        /// MUSIC_APP: part of the app id of our own player, registered with Windows' media controls. Others are only looked at.
        #[test]
        #[ignore = "needs a playing media session, see tools/check_music.py"]
        fn a_real_player_is_paused_and_plays_again() {
            let app = std::env::var("MUSIC_APP").unwrap();
            let mut w = Windows::new();
            let ours = |p: &Player| p.SourceAppUserModelId().is_ok_and(|id| id.to_string().contains(&app));
            let find = || {
                let players: Players = answer(|tx| Players::RequestAsync()?.when(move |r| drop(tx.send(r)))).unwrap();
                players.GetSessions().unwrap().into_iter().find(ours).expect("the player is there")
            };
            assert_eq!(status(&find()), Some(Status::Playing));
            let ids = w.pause_those(ours);
            assert_eq!(ids.len(), 1);
            w.play(&ids[0]);
            std::thread::sleep(Duration::from_millis(500));
            assert_eq!(status(&find()), Some(Status::Playing));
            w.pause_those(ours);
            std::thread::sleep(Duration::from_millis(500));
            assert_eq!(status(&find()), Some(Status::Paused));
            assert_eq!(w.pause_those(ours), Vec::<String>::new(), "paused before: not ours to start");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Program {
        id: String,
        key: String,
        volume: f32,
        active: bool,
        /// Windows does not take a new volume
        refuses: bool,
    }

    type Programs = Rc<RefCell<Vec<Program>>>;

    #[derive(Clone, Default)]
    struct Fake {
        call: bool,
        /// (id, plays)
        players: Rc<RefCell<Vec<(String, bool)>>>,
        programs: Programs,
        looks: Rc<Cell<usize>>,
    }

    struct FakeOne(Programs, String);

    impl One for FakeOne {
        fn get(&self) -> Option<f32> {
            self.0.borrow().iter().find(|p| p.key == self.1).map(|p| p.volume)
        }
        fn set(&self, volume: f32) -> bool {
            self.0.borrow_mut().iter_mut().find(|p| p.key == self.1 && !p.refuses).map(|p| p.volume = volume).is_some()
        }
    }

    impl Sound for Fake {
        type One = FakeOne;
        fn call(&mut self) -> bool {
            self.call
        }
        fn pause(&mut self) -> Vec<String> {
            self.players.borrow_mut().iter_mut().filter_map(|p| std::mem::take(&mut p.1).then(|| p.0.clone())).collect()
        }
        fn play(&mut self, id: &str) {
            self.players.borrow_mut().iter_mut().filter(|p| p.0 == id).for_each(|p| p.1 = true);
        }
        fn sounds(&mut self) -> Vec<Heard<FakeOne>> {
            self.looks.set(self.looks.get() + 1);
            let one = |p: &Program| Heard { id: p.id.clone(), key: p.key.clone(), active: p.active, one: FakeOne(self.programs.clone(), p.key.clone()) };
            self.programs.borrow().iter().map(one).collect()
        }
    }

    fn program(id: &str, key: &str, volume: f32) -> Program {
        Program { id: id.into(), key: key.into(), volume, active: true, refuses: false }
    }

    fn fake(volumes: &[(&str, f32)]) -> Fake {
        let programs = volumes.iter().enumerate().map(|(i, (id, v))| program(id, &format!("{id} {i}"), *v)).collect();
        Fake { programs: Rc::new(RefCell::new(programs)), players: Rc::new(RefCell::new(vec![("грає".into(), true), ("стоїть".into(), false)])), ..Fake::default() }
    }

    const PLAYER: &str = "C:\\Музика\\\"гравець\".exe";
    const USUAL: [(&str, f32); 4] = [(PLAYER, 0.8), ("тихий", 0.0), ("браузер", 1.0), ("браузер", 0.2)];

    impl Fake {
        fn volumes(&self) -> Vec<f32> {
            self.programs.borrow().iter().map(|p| p.volume).collect()
        }
        fn turn(&self, i: usize, volume: f32) {
            self.programs.borrow_mut()[i].volume = volume;
        }
    }

    fn file(name: &str) -> PathBuf {
        let f = std::env::temp_dir().join(format!("movo-music-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&f);
        f
    }

    fn run(r: &mut Rules<Fake>, ms: u64) {
        (0..ms / 16).for_each(|_| r.step(STEP));
    }

    fn near(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.001)
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Meanwhile {
        Nothing,
        Moved,
        Closed,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum End {
        Stop,
        StartAndStop,
        Crash,
        Close,
    }

    #[test]
    fn everything_comes_back_whenever_it_ends() {
        let f = file("matrix");
        let was = fake(&USUAL).volumes();
        // milliseconds down, then up (None: still speaking)
        let moments = [(0, None), (16, None), (150, None), (1000, None), (1000, Some(16)), (1000, Some(300)), (150, Some(60))];
        for mode in MODES {
            for call in [false, true] {
                for (down, up) in moments {
                    for meanwhile in [Meanwhile::Nothing, Meanwhile::Moved, Meanwhile::Closed] {
                        for end in [End::Stop, End::StartAndStop, End::Crash, End::Close] {
                            let case = format!("{mode}, call {call}, {down} ms down, {up:?} up, {meanwhile:?}, {end:?}");
                            let sound = Fake { call, ..fake(&USUAL) };
                            let mut r = Rules::new(sound.clone(), f.clone());
                            r.begin(mode);
                            run(&mut r, down);
                            if up.is_none() {
                                assert_eq!(sound.players.borrow()[0].1, call || mode != "pause", "{case}");
                            }
                            if let Some(up) = up {
                                r.end();
                                run(&mut r, up);
                            }
                            let mut want = was.clone();
                            let mut closed = None;
                            match meanwhile {
                                Meanwhile::Nothing => {}
                                Meanwhile::Moved => {
                                    want[0] = 0.55;
                                    sound.turn(0, 0.55);
                                    r.step(STEP);
                                }
                                Meanwhile::Closed => closed = Some(sound.programs.borrow_mut().remove(0)),
                            }
                            match end {
                                End::Stop => r.end(),
                                End::StartAndStop => {
                                    r.begin(mode);
                                    run(&mut r, 100);
                                    r.end();
                                }
                                End::Crash if mode == "pause" => continue,
                                End::Crash => {
                                    r = Rules::new(sound.clone(), f.clone());
                                    r.end();
                                }
                                End::Close => {
                                    r.finish();
                                    let rest = &want[want.len() - sound.volumes().len()..];
                                    assert!(near(&sound.volumes(), rest), "at once: {case}: {:?}", sound.volumes());
                                }
                            }
                            run(&mut r, 1000);
                            if let Some(p) = closed {
                                assert!(f.exists() || p.volume == was[0], "{case}");
                                // the program is back, another sound with the volume Windows kept for it
                                sound.programs.borrow_mut().insert(0, Program { key: "інший".into(), ..p });
                                r.end();
                                run(&mut r, 1000);
                            }
                            assert!(near(&sound.volumes(), &want), "{case}: {:?}", sound.volumes());
                            assert_eq!(*sound.players.borrow(), *fake(&USUAL).players.borrow(), "{case}");
                            assert!(r.fade.is_none() && r.low.is_empty() && !f.exists(), "{case}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_crash_in_the_middle_of_a_fade_is_made_good() {
        let f = file("crash");
        let sound = fake(&[(PLAYER, 0.8)]);
        let mut r = Rules::new(sound.clone(), f.clone());
        r.begin("quiet");
        run(&mut r, 150);
        assert!(sound.volumes()[0] > 0.3 && sound.volumes()[0] < 0.5, "{:?}", sound.volumes());
        let mut r = Rules::new(sound.clone(), f.clone());
        r.end();
        run(&mut r, 1000);
        assert_eq!(sound.volumes(), [0.8]);
        assert!(!f.exists());
    }

    #[test]
    fn the_volume_glides_evenly_both_ways() {
        let f = file("glide");
        let sound = fake(&USUAL);
        let mut r = Rules::new(sound.clone(), f.clone());
        let glide = |r: &mut Rules<Fake>, full: Duration| {
            let mut seen = vec![sound.volumes()];
            while r.fade.is_some() {
                r.step(STEP);
                seen.push(sound.volumes());
            }
            let took = STEP * (seen.len() as u32 - 1);
            assert!(took >= full - STEP && took <= full + STEP * 2, "{took:?}");
            let share = QUIET.powf(STEP.as_secs_f32() / full.as_secs_f32());
            for w in seen.windows(2) {
                for i in [0, 2, 3] {
                    let (low, high) = (w[0][i].min(w[1][i]), w[0][i].max(w[1][i]));
                    assert!(low / high >= share - 0.001, "{w:?}");
                }
            }
        };
        r.begin("quiet");
        // the file waits for the end of the fade
        std::fs::remove_file(&f).unwrap();
        run(&mut r, 100);
        assert!(!f.exists());
        r.begin("quiet");
        run(&mut r, 1000);
        assert!(near(&sound.volumes(), &[0.16, 0.0, 0.2, 0.04]), "{:?}", sound.volumes());
        assert!(load(&f).iter().all(|l| !l.moving) && load(&f).len() == 3);
        r.end();
        assert!(load(&f).iter().all(|l| l.moving));
        glide(&mut r, UP);
        r.begin("quiet");
        glide(&mut r, DOWN);
        sound.looks.set(0);
        r.end();
        run(&mut r, 1000);
        assert_eq!(sound.looks.get(), 2, "looked for at the start and at the end of a fade only");
    }

    #[test]
    fn a_late_step_is_no_jump() {
        let sound = fake(&USUAL);
        let mut r = Rules::new(sound.clone(), file("late"));
        r.begin("quiet");
        r.step(Duration::from_secs(5));
        assert!(sound.volumes()[0] > 0.8 * 0.8, "{:?}", sound.volumes());
        r.finish();
    }

    #[test]
    fn a_fade_turns_round_from_where_it_is() {
        let f = file("turn");
        let sound = fake(&USUAL);
        let mut r = Rules::new(sound.clone(), f.clone());
        for ms in [48, 150, 100] {
            r.begin("quiet");
            run(&mut r, ms);
            let at = sound.volumes()[0];
            r.end();
            assert_eq!(sound.volumes()[0], at);
            r.step(STEP);
            assert!(sound.volumes()[0] > at && sound.volumes()[0] < at * 1.1);
            r.begin("quiet");
            assert_eq!(load(&f).iter().map(|l| l.before).collect::<Vec<_>>(), [1.0, 0.8, 0.2]);
        }
        r.end();
        run(&mut r, 1000);
        assert_eq!(sound.volumes(), fake(&USUAL).volumes());
    }

    #[test]
    fn a_sound_begun_during_the_fade_comes_back_too() {
        for up in [false, true] {
            let f = file("begun");
            let sound = fake(&[(PLAYER, 0.8)]);
            let mut r = Rules::new(sound.clone(), f.clone());
            r.begin("quiet");
            run(&mut r, 150);
            if up {
                r.end();
                run(&mut r, 48);
            }
            // Windows gives a new sound of a program the volume it had last
            let v = sound.volumes()[0];
            sound.programs.borrow_mut().push(program(PLAYER, "другий", v));
            run(&mut r, 1000);
            r.end();
            run(&mut r, 2000);
            assert_eq!(sound.volumes(), [0.8, 0.8], "{up}");
            assert!(!f.exists());
        }
    }

    #[test]
    fn a_silent_sound_of_the_same_program_keeps_its_own_volume() {
        let sound = fake(&[(PLAYER, 1.0), (PLAYER, 0.5)]);
        sound.programs.borrow_mut()[1].active = false;
        let mut r = Rules::new(sound.clone(), file("silent"));
        r.begin("quiet");
        run(&mut r, 150);
        r.end();
        run(&mut r, 48);
        sound.programs.borrow_mut()[1].active = true;
        r.begin("quiet");
        run(&mut r, 1000);
        r.end();
        run(&mut r, 1000);
        assert_eq!(sound.volumes(), [1.0, 0.5]);
    }

    #[test]
    fn a_volume_that_was_not_given_back_is_tried_again() {
        let f = file("refused");
        let sound = fake(&USUAL);
        let mut r = Rules::new(sound.clone(), f.clone());
        r.begin("quiet");
        run(&mut r, 1000);
        sound.programs.borrow_mut()[0].refuses = true;
        r.end();
        run(&mut r, 1000);
        assert!(r.fade.is_none() && f.exists());
        assert_eq!(sound.volumes()[1..], fake(&USUAL).volumes()[1..]);
        sound.programs.borrow_mut()[0].refuses = false;
        r.end();
        run(&mut r, 1000);
        assert_eq!(sound.volumes(), fake(&USUAL).volumes());
        assert!(!f.exists());
    }

    #[test]
    fn nothing_is_turned_down_when_it_cannot_be_written_down() {
        let sound = fake(&USUAL);
        let mut r = Rules::new(sound.clone(), std::env::temp_dir().join("movo-no-such-folder").join(FILE));
        r.begin("quiet");
        run(&mut r, 1000);
        assert_eq!(sound.volumes(), fake(&USUAL).volumes());
    }

    #[test]
    fn a_fade_that_cannot_be_written_down_is_a_jump() {
        let f = file("unwritten");
        let sound = fake(&USUAL);
        let mut r = Rules::new(sound.clone(), f.clone());
        r.begin("quiet");
        run(&mut r, 1000);
        std::fs::remove_file(&f).unwrap();
        r.file = std::env::temp_dir().join("movo-no-such-folder").join(FILE);
        r.end();
        assert_eq!(sound.volumes(), fake(&USUAL).volumes());
    }

    #[test]
    fn a_broken_file_is_deleted() {
        for text in [&b"[{\"id\":"[..], b"{}", b"[{\"id\":\"x\",\"before\":7,\"now\":0.1}]", b"[{\"id\":\"x\",\"before\":1,\"now\":0.1,\"moving\":1}]", b"[1]", b"[\xff]", b""] {
            let f = file("broken");
            std::fs::write(&f, text).unwrap();
            assert_eq!(load(&f), []);
            assert!(!f.exists(), "{text:?}");
        }
    }

    #[test]
    fn a_file_without_the_word_of_a_fade_is_read() {
        let f = file("older");
        std::fs::write(&f, "[{\"id\":\"x\",\"before\":1,\"now\":0.5}]").unwrap();
        assert_eq!(load(&f), [Row { id: "x".into(), before: 1.0, now: 0.5, moving: false }]);
        std::fs::remove_file(&f).unwrap();
    }

    #[test]
    fn the_thread_gives_everything_back_when_movo_closes() {
        let (tx, rx) = channel();
        let f = file("thread");
        let sound = fake(&USUAL);
        let mut r = Rules::new(sound.clone(), f.clone());
        let (done, finished) = channel();
        tx.send(Do::Begin("quiet".into())).unwrap();
        tx.send(Do::Finish(done)).unwrap();
        work(&mut r, rx);
        finished.try_recv().unwrap();
        assert_eq!(sound.volumes(), fake(&USUAL).volumes());
        assert!(!f.exists());
    }
}
