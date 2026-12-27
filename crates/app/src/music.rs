//! What other programs play while the user dictates: left alone, made quieter, or paused, and given back afterwards.
//! Windows remembers a program's volume, so what was turned down is written to a file first: a crash of Movo never
//! leaves a program quiet for good. Everything runs on a thread of its own, dictation never waits for it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};

/// Values of the `music` setting.
pub const MODES: [&str; 3] = ["keep", "quiet", "pause"];
pub const FILE: &str = "music.json";
/// The share of its volume a program keeps while the user speaks.
const QUIET: f32 = 0.2;
const SAME: f32 = 0.01;
/// How often a program that is not there any more is looked for, to give its volume back.
const RETRY: Duration = Duration::from_secs(5);

trait Sound {
    /// A program both holds the microphone and plays sound.
    fn call(&mut self) -> bool;
    /// Pauses every player that plays now; the ones that did stop.
    fn pause(&mut self) -> Vec<String>;
    /// Starts a player again, unless it is not paused any more.
    fn play(&mut self, id: &str);
    /// The programs sounding now and their volumes.
    fn volumes(&mut self) -> Vec<(String, f32)>;
    /// Sets the volume of a program where it still is `from`; false: the program has no sound now, or Windows refused.
    fn set(&mut self, id: &str, from: f32, to: f32) -> bool;
}

#[derive(Clone, Debug, PartialEq)]
struct Low {
    id: String,
    before: f32,
    now: f32,
}

struct Rules<S> {
    sound: S,
    file: PathBuf,
    paused: Vec<String>,
    low: Vec<Low>,
}

fn load(file: &Path) -> Vec<Low> {
    let Ok(text) = std::fs::read(file) else { return vec![] };
    let read = |v: &Value| {
        let share = |k: &str| v[k].as_f64().filter(|n| (0.0..=1.0).contains(n)).map(|n| n as f32);
        Some(Low { id: v["id"].as_str()?.into(), before: share("before")?, now: share("now")? })
    };
    let list = serde_json::from_slice::<Value>(&text).ok().and_then(|v| v.as_array()?.iter().map(read).collect::<Option<Vec<_>>>());
    list.unwrap_or_else(|| {
        eprintln!("music: {} is not readable, deleted", file.display());
        let _ = std::fs::remove_file(file);
        vec![]
    })
}

fn save(file: &Path, low: &[Low]) -> std::io::Result<()> {
    if low.is_empty() {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let list: Vec<Value> = low.iter().map(|l| json!({ "id": l.id, "before": l.before, "now": l.now })).collect();
    let new = file.with_extension("json.new");
    std::fs::write(&new, Value::from(list).to_string())?;
    std::fs::rename(&new, file)
}

impl<S: Sound> Rules<S> {
    fn new(sound: S, file: PathBuf) -> Rules<S> {
        let low = load(&file);
        Rules { sound, file, paused: vec![], low }
    }

    fn begin(&mut self, mode: &str) {
        self.end();
        if mode == MODES[0] || self.sound.call() {
            return;
        }
        if mode == MODES[2] {
            self.paused = self.sound.pause();
            return;
        }
        let mut new: Vec<Low> = vec![];
        for (id, before) in self.sound.volumes() {
            let l = Low { id, before, now: before * QUIET };
            if before > SAME && !new.contains(&l) && !self.low.contains(&l) {
                new.push(l);
            }
        }
        // a program's sounds share its id: lowered from the quietest up and given back from the loudest down, none
        // reaches a volume another one is still found by
        new.sort_by(|a, b| b.before.total_cmp(&a.before));
        let low = [&self.low[..], &new].concat();
        if let Err(e) = save(&self.file, &low) {
            eprintln!("music: {}: {e}", self.file.display());
            return;
        }
        for l in new.iter().rev() {
            self.sound.set(&l.id, l.before, l.now);
        }
        self.low = low;
    }

    fn end(&mut self) {
        for id in std::mem::take(&mut self.paused) {
            self.sound.play(&id);
        }
        if self.low.is_empty() {
            return;
        }
        let sound = &mut self.sound;
        let count = self.low.len();
        self.low.retain(|l| !sound.set(&l.id, l.now, l.before));
        if self.low.len() != count
            && let Err(e) = save(&self.file, &self.low)
        {
            eprintln!("music: {}: {e}", self.file.display());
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
    loop {
        let next = if r.low.is_empty() || speaking {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(RETRY)
        };
        match next {
            Ok(Do::Begin(mode)) => {
                speaking = true;
                r.begin(&mode);
            }
            Ok(Do::End) => {
                speaking = false;
                r.end();
            }
            Ok(Do::Finish(done)) => {
                r.end();
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => r.end(),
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

    use super::{SAME, Sound};

    /// A player that does not answer is left alone after this long.
    const ANSWER: Duration = Duration::from_millis(1500);

    pub struct Windows {
        /// the players paused, to start the very same ones again
        paused: Vec<(String, Player)>,
    }

    struct Session {
        id: String,
        pid: u32,
        active: bool,
        volume: ISimpleAudioVolume,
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
                    let Ok(name) = c.GetSessionIdentifier() else { continue };
                    let id = name.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(name.0 as _));
                    out.push(Session { id, pid, active: state == AudioSessionStateActive, volume });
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

        fn volumes(&mut self) -> Vec<(String, f32)> {
            // SAFETY: plain query of an interface owned by the session
            sessions_or_none(eRender).into_iter().filter(|s| s.active).filter_map(|s| Some((s.id, unsafe { s.volume.GetMasterVolume() }.ok()?))).collect()
        }

        fn set(&mut self, id: &str, from: f32, to: f32) -> bool {
            let (mut there, mut done) = (false, true);
            for s in sessions_or_none(eRender).iter().filter(|s| s.id == id) {
                there = true;
                // SAFETY: plain calls on an interface owned by the session
                let r = unsafe { s.volume.GetMasterVolume().and_then(|v| if (v - from).abs() < SAME { s.volume.SetMasterVolume(to, std::ptr::null()) } else { Ok(()) }) };
                if let Err(e) = r {
                    eprintln!("music: {e}");
                    done = false;
                }
            }
            there && done
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::*;
        use super::*;

        /// Needs a player of our own: MUSIC_PID is its process. Others are never touched: what it does not own is hidden.
        #[test]
        #[ignore = "needs a sounding program, see tools/check_music.py"]
        fn a_real_program_gets_its_volume_back() {
            struct Only(Windows, String);
            impl Sound for Only {
                fn call(&mut self) -> bool {
                    false
                }
                fn pause(&mut self) -> Vec<String> {
                    vec![]
                }
                fn play(&mut self, _: &str) {}
                fn volumes(&mut self) -> Vec<(String, f32)> {
                    self.0.volumes().into_iter().filter(|(id, _)| *id == self.1).collect()
                }
                fn set(&mut self, id: &str, from: f32, to: f32) -> bool {
                    self.0.set(id, from, to)
                }
            }
            let pid: u32 = std::env::var("MUSIC_PID").unwrap().parse().unwrap();
            let sound = Windows::new();
            let id = sessions(eRender).unwrap().into_iter().find(|s| s.pid == pid && s.active).expect("the player sounds").id;
            let file = std::env::temp_dir().join(format!("movo-music-real-{}.json", std::process::id()));
            let mut r = Rules::new(Only(sound, id.clone()), file.clone());
            let volume = |r: &mut Rules<Only>| r.sound.volumes()[0].1;
            let before = volume(&mut r);
            r.begin("quiet");
            assert!((volume(&mut r) - before * QUIET).abs() < SAME, "quieter: {}", volume(&mut r));
            assert!(file.exists());
            // Movo dies here and starts again
            let mut r = Rules::new(Only(Windows::new(), id), file.clone());
            r.end();
            assert!((volume(&mut r) - before).abs() < SAME, "given back: {}", volume(&mut r));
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
    use super::*;

    #[derive(Default)]
    struct Fake {
        call: bool,
        /// (id, plays)
        players: Vec<(String, bool)>,
        volumes: Vec<(String, f32)>,
        /// Windows does not take a new volume
        refuses: bool,
    }

    impl Sound for Fake {
        fn call(&mut self) -> bool {
            self.call
        }
        fn pause(&mut self) -> Vec<String> {
            self.players.iter_mut().filter_map(|p| std::mem::take(&mut p.1).then(|| p.0.clone())).collect()
        }
        fn play(&mut self, id: &str) {
            self.players.iter_mut().filter(|p| p.0 == id).for_each(|p| p.1 = true);
        }
        fn volumes(&mut self) -> Vec<(String, f32)> {
            self.volumes.clone()
        }
        fn set(&mut self, id: &str, from: f32, to: f32) -> bool {
            if self.refuses {
                return false;
            }
            let mut there = false;
            for v in self.volumes.iter_mut().filter(|v| v.0 == id) {
                there = true;
                if (v.1 - from).abs() < SAME {
                    v.1 = to;
                }
            }
            there
        }
    }

    fn file(name: &str) -> PathBuf {
        let f = std::env::temp_dir().join(format!("movo-music-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&f);
        f
    }

    fn fake(call: bool) -> Fake {
        Fake {
            call,
            players: vec![("грає".into(), true), ("стоїть".into(), false)],
            volumes: vec![("C:\\Музика\\\"гравець\".exe".into(), 0.8), ("тихий".into(), 0.0), ("браузер".into(), 1.0), ("браузер".into(), 0.5)],
            refuses: false,
        }
    }

    #[test]
    fn everything_comes_back_in_every_mode_after_a_stop_and_after_a_crash() {
        for mode in MODES {
            for call in [false, true] {
                for crash in [false, true] {
                    let f = file("matrix");
                    let mut r = Rules::new(fake(call), f.clone());
                    r.begin(mode);
                    let touched = !call && mode != "keep";
                    assert_eq!(r.sound.players[0].1, !(touched && mode == "pause"), "{mode} {call}");
                    let want = if touched && mode == "quiet" { [0.16, 0.0, 0.2, 0.1] } else { [0.8, 0.0, 1.0, 0.5] };
                    for (v, w) in r.sound.volumes.iter().zip(want) {
                        assert!((v.1 - w).abs() < 0.001, "{mode} {call}: {v:?}");
                    }
                    if crash {
                        if mode == "pause" {
                            continue;
                        }
                        let sound = std::mem::take(&mut r.sound);
                        r = Rules::new(sound, f.clone());
                    }
                    r.end();
                    let was = fake(call);
                    assert_eq!((&r.sound.players, &r.sound.volumes), (&was.players, &was.volumes), "{mode} {call} {crash}");
                    assert!(!f.exists());
                }
            }
        }
    }

    #[test]
    fn a_volume_the_person_moved_stays_theirs() {
        let mut r = Rules::new(fake(false), file("moved"));
        r.begin("quiet");
        r.sound.volumes[0].1 = 0.6;
        r.end();
        assert_eq!(r.sound.volumes[0].1, 0.6);
        assert_eq!(r.sound.volumes[2].1, 1.0);
        assert!(!r.file.exists());
    }

    #[test]
    fn two_sounds_of_one_program_stay_apart() {
        for pair in [[1.0, 0.2], [0.2, 1.0]] {
            let f = file("apart");
            let volumes: Vec<(String, f32)> = pair.map(|v| ("браузер".to_string(), v)).into();
            let mut r = Rules::new(Fake { volumes: volumes.clone(), ..Fake::default() }, f.clone());
            r.begin("quiet");
            for (v, (_, was)) in r.sound.volumes.iter().zip(&volumes) {
                assert!((v.1 - was * QUIET).abs() < 0.001, "{v:?}");
            }
            r.end();
            assert_eq!(r.sound.volumes, volumes);
            assert!(!f.exists());
        }
    }

    #[test]
    fn a_volume_that_was_not_given_back_is_tried_again() {
        let f = file("refused");
        let mut r = Rules::new(fake(false), f.clone());
        r.begin("quiet");
        r.sound.refuses = true;
        r.end();
        assert!(f.exists());
        r.sound.refuses = false;
        r.end();
        assert_eq!(r.sound.volumes, fake(false).volumes);
        assert!(!f.exists());
    }

    #[test]
    fn a_program_that_closed_gets_its_volume_when_it_is_back() {
        let f = file("closed");
        let mut r = Rules::new(fake(false), f.clone());
        r.begin("quiet");
        let gone = r.sound.volumes.remove(0);
        r.end();
        assert!(f.exists());
        // the next dictation comes before the program does, then Movo restarts
        r.begin("quiet");
        r.end();
        let sound = std::mem::take(&mut r.sound);
        let mut r = Rules::new(sound, f.clone());
        r.sound.volumes.insert(0, gone);
        r.end();
        assert_eq!(r.sound.volumes, fake(false).volumes);
        assert!(!f.exists());
    }

    #[test]
    fn nothing_is_turned_down_when_it_cannot_be_written_down() {
        let mut r = Rules::new(fake(false), std::env::temp_dir().join("movo-no-such-folder").join(FILE));
        r.begin("quiet");
        assert_eq!(r.sound.volumes, fake(false).volumes);
    }

    #[test]
    fn a_broken_file_is_deleted() {
        for text in [&b"[{\"id\":"[..], b"{}", b"[{\"id\":\"x\",\"before\":7,\"now\":0.1}]", b"[1]", b"[\xff]", b""] {
            let f = file("broken");
            std::fs::write(&f, text).unwrap();
            assert_eq!(load(&f), []);
            assert!(!f.exists(), "{text:?}");
        }
    }

    #[test]
    fn the_thread_gives_everything_back_when_movo_closes() {
        let (tx, rx) = channel();
        let f = file("thread");
        let mut r = Rules::new(fake(false), f.clone());
        let (done, finished) = channel();
        tx.send(Do::Begin("quiet".into())).unwrap();
        tx.send(Do::Finish(done)).unwrap();
        work(&mut r, rx);
        finished.try_recv().unwrap();
        assert_eq!(r.sound.volumes, fake(false).volumes);
        assert!(!f.exists());
    }
}
