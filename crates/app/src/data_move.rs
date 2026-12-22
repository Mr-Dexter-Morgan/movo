//! Moving Movo's data (records, models, kept dictations) to a folder the person chose: what is there now, whether the
//! folder suits, the copy with its check, and the old folders' removal after the restart.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use texts::{tr, trf};

/// Lies in the new folder while files are copied there: a copy cut short is never taken for Movo's data.
const MARK: &str = "movo-moving.tmp";

/// One folder to move and its place inside the data folder: `records`, `dictations`, `models/<id>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub from: PathBuf,
}

impl Part {
    fn there(&self, to: &Path) -> PathBuf {
        clean(&to.join(&self.name))
    }

    fn moves(&self, to: &Path) -> bool {
        !same(&self.from, &self.there(to))
    }
}

/// Where each part is now, for the settings folder `settings_dir`. Of the models only those the catalog downloads:
/// the models folder beside a program also holds what the program came with.
pub fn parts(settings_dir: &Path) -> Vec<Part> {
    let mut all = vec![
        Part { name: "records".into(), from: records::place::records() },
        Part { name: "dictations".into(), from: records::place::dictations() },
    ];
    let models = records::place::models(settings_dir);
    all.extend(ids().map(|id| Part { name: format!("models/{id}"), from: models.join(id) }));
    all
}

/// The parts as they lie in the data folder `dir`.
pub fn parts_in(dir: &Path) -> Vec<Part> {
    let names = ["records".to_string(), "dictations".into()].into_iter().chain(ids().map(|id| format!("models/{id}")));
    names.map(|name| Part { from: dir.join(&name), name }).collect()
}

fn ids() -> impl Iterator<Item = &'static str> {
    catalog::all().iter().filter(|m| !m.built_in).map(|m| m.id.as_str())
}

/// How much there is to move.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub records: usize,
    /// bytes of records, models, dictations
    pub bytes: [u64; 3],
}

impl Size {
    pub fn total(&self) -> u64 {
        self.bytes.iter().sum()
    }
}

pub fn size(parts: &[Part]) -> Size {
    let mut s = Size::default();
    for p in parts {
        let i = if p.name == "records" { 0 } else if p.name == "dictations" { 2 } else { 1 };
        s.bytes[i] += files(&p.from).unwrap_or_default().iter().map(|f| f.size).sum::<u64>();
        if p.name == "records" {
            s.records = count_records(&p.from);
        }
    }
    s
}

fn count_records(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |r| r.flatten().filter(|e| e.path().join("meta.json").is_file()).count())
}

/// What the chosen folder means.
#[derive(Clone, Debug, PartialEq)]
pub enum Look {
    /// the data is there already
    Same,
    /// inside the data now: a copy into itself
    Inside,
    /// Movo's data is there
    Found(Size),
    /// not enough room: bytes needed, free
    Short { need: u64, free: u64 },
    /// it can be moved there; true: a folder OneDrive syncs
    Ready { cloud: bool },
}

pub fn look(parts: &[Part], to: &Path, size: &Size) -> Look {
    let to = clean(to);
    if parts.iter().all(|p| !p.moves(&to)) {
        return Look::Same;
    }
    if parts.iter().any(|p| p.from.exists() && inside(&to, &p.from)) {
        return Look::Inside;
    }
    let there = parts_in(&to);
    if !to.join(MARK).exists() && there.iter().any(|p| files(&p.from).map_or(true, |f| !f.is_empty())) {
        return Look::Found(self::size(&there));
    }
    let need = size.total();
    match catalog::download::free_space(&to) {
        Some(free) if free < need + need / 50 + (64 << 20) => Look::Short { need, free },
        _ => Look::Ready { cloud: synced(&to) },
    }
}

/// A folder OneDrive keeps in sync.
pub fn synced(dir: &Path) -> bool {
    ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .iter()
        .filter_map(std::env::var_os)
        .any(|d| !d.is_empty() && inside(dir, Path::new(&d)))
}

/// `a` is `b` or lies in it, as Windows compares paths.
fn inside(a: &Path, b: &Path) -> bool {
    let low = |p: &Path| PathBuf::from(clean(p).to_string_lossy().to_lowercase());
    low(a).starts_with(low(b))
}

pub fn same(a: &Path, b: &Path) -> bool {
    inside(a, b) && inside(b, a)
}

/// The path with `/` as `\` and no trailing separator, for comparing.
fn clean(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().replace('/', "\\");
    let t = s.trim_end_matches('\\');
    PathBuf::from(if t.ends_with(':') { format!("{t}\\") } else { t.to_string() })
}

#[derive(Clone, Debug, PartialEq)]
struct File {
    path: PathBuf,
    size: u64,
    changed: Option<std::time::SystemTime>,
}

/// Every file under `dir` (none: missing). An error when something there cannot be read or is a link: a move must
/// not leave it out and then delete it.
fn files(dir: &Path) -> Result<Vec<File>, String> {
    let mut out = Vec::new();
    if !dir.exists() {
        return Ok(out);
    }
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let err = |e: std::io::Error| format!("{}: {e}", d.display());
        for e in std::fs::read_dir(&d).map_err(err)? {
            let e = e.map_err(err)?;
            let m = e.metadata().map_err(err)?;
            if m.is_dir() {
                todo.push(e.path());
            } else if m.is_file() {
                out.push(File { path: e.path(), size: m.len(), changed: m.modified().ok() });
            } else {
                return Err(trf("{}: це посилання, його не можна перенести", &[&e.path().display()]));
            }
        }
    }
    Ok(out)
}

/// Why a copy ended early.
#[derive(Debug, PartialEq)]
pub enum Failed {
    Stopped,
    /// a file that could not be copied, in the user's words
    Error(String),
}

/// Copies every part into `to`, calling `progress(done, total)` in bytes, and checks each copy's size. What changed
/// meanwhile (an agent renamed a record) is copied again. Stopped or failed, it removes what it made.
pub fn copy(parts: &[Part], to: &Path, stop: &AtomicBool, progress: impl FnMut(u64, u64)) -> Result<(), Failed> {
    let to = clean(to);
    let mut made = Made::default();
    // files of an earlier copy cut short may be here: only a whole copy takes the mark away then
    let marked = to.join(MARK).exists();
    let r = copy_all(parts, &to, stop, progress, &mut made);
    if r.is_ok() || !marked {
        let _ = std::fs::remove_file(to.join(MARK));
    }
    if r.is_err() {
        made.undo();
    }
    r
}

fn copy_all(parts: &[Part], to: &Path, stop: &AtomicBool, mut progress: impl FnMut(u64, u64), made: &mut Made) -> Result<(), Failed> {
    made.folder(to).map_err(Failed::Error)?;
    std::fs::write(to.join(MARK), b"").map_err(|e| Failed::Error(format!("{}: {e}", to.display())))?;
    let mut copied: HashMap<PathBuf, File> = HashMap::new();
    let mut done = 0;
    for _ in 0..5 {
        let mut list = Vec::new();
        for p in parts.iter().filter(|p| p.moves(to)) {
            for f in files(&p.from).map_err(Failed::Error)? {
                if copied.get(&f.path) != Some(&f)
                    && let Ok(rel) = f.path.strip_prefix(&p.from)
                {
                    list.push((p.there(to).join(rel), f));
                }
            }
        }
        if list.is_empty() {
            return Ok(());
        }
        let total = done + list.iter().map(|(_, f)| f.size).sum::<u64>();
        progress(done, total);
        for (dest, f) in list {
            if stop.load(Ordering::SeqCst) {
                return Err(Failed::Stopped);
            }
            let n = made.copy(&f.path, &dest).map_err(Failed::Error)?;
            if n != f.size && std::fs::metadata(&f.path).is_ok_and(|m| m.len() == f.size) {
                return Err(Failed::Error(format!("{}: {}", dest.display(), tr("копія не збігається з файлом"))));
            }
            done += f.size;
            progress(done, total);
            copied.insert(f.path.clone(), f);
        }
    }
    Err(Failed::Error(tr("файли весь час змінюються, спробуйте пізніше").into()))
}

#[derive(Default)]
struct Made {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

impl Made {
    fn folder(&mut self, dir: &Path) -> Result<(), String> {
        let missing: Vec<PathBuf> = dir.ancestors().take_while(|d| !d.exists()).map(Path::to_path_buf).collect();
        self.dirs.extend(missing.into_iter().rev());
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
    }

    /// The bytes the copy has.
    fn copy(&mut self, from: &Path, dest: &Path) -> Result<u64, String> {
        if let Some(parent) = dest.parent() {
            self.folder(parent)?;
        }
        self.files.push(dest.to_path_buf());
        let err = |e: std::io::Error| format!("{}: {e}", dest.display());
        std::fs::copy(from, dest).map_err(err)?;
        std::fs::metadata(dest).map(|m| m.len()).map_err(err)
    }

    fn undo(&mut self) {
        for f in self.files.drain(..).rev() {
            let _ = std::fs::remove_file(f);
        }
        // a folder something else wrote into stays
        for d in self.dirs.drain(..).rev() {
            let _ = std::fs::remove_dir(d);
        }
    }
}

/// The folders a finished move leaves, to be removed at the next start.
pub fn left_behind(parts: &[Part], to: &Path) -> Vec<String> {
    parts.iter().filter(|p| p.from.exists() && p.moves(to)).map(|p| p.from.to_string_lossy().into_owned()).collect()
}

/// Removes the folders a move left; returns those that could not be removed yet. Skipped for good: a folder in use
/// now (`now`), one whose part is not in the data folder, and any path that is not a part's (a setting edited by
/// hand cannot delete anything else).
pub fn remove_old(old: &[String], now: &[Part]) -> Vec<String> {
    old.iter()
        .filter(|o| {
            let p = Path::new(o.as_str());
            let Some(part) = now.iter().find(|n| clean(p).ends_with(clean(Path::new(&n.name)))) else { return false };
            if !p.is_absolute() || !part.from.is_dir() || now.iter().any(|n| inside(&n.from, p) || inside(p, &n.from)) {
                return false;
            }
            let gone = std::fs::remove_dir_all(p).is_ok() || !p.exists();
            // the `models` around the last one, when nothing else is in it
            if gone && part.name.starts_with("models/")
                && let Some(around) = p.parent()
            {
                let _ = std::fs::remove_dir(around);
            }
            !gone
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("movo-move-{name}-{}", std::process::id())).join("Дані Movo 'тест' «x»");
        let _ = std::fs::remove_dir_all(d.parent().unwrap());
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn here(base: &Path) -> Vec<Part> {
        parts_in(&base.join("old"))
    }

    fn fill(base: &Path) {
        put(&base.join("old/records/2026-12-01_10-00-00/meta.json"), "{\"title\": \"Ц \\\\ <b class=\\\"x\\\">\"}");
        put(&base.join("old/records/2026-12-01_10-00-00/audio.wav"), &"x".repeat(5000));
        put(&base.join("old/records/2026-12-02_10-00-00/meta.json"), "{}");
        put(&base.join("old/models/qwen3.5-4b/model.gguf"), &"m".repeat(9000));
        put(&base.join("old/dictations/a.txt"), "Привіт, «світ» 'x' C:\\Users");
    }

    #[test]
    fn copies_everything_byte_for_byte_and_leaves_the_old_for_later() {
        let base = temp("copy");
        fill(&base);
        let parts = here(&base);
        let size = size(&parts);
        let on_disk: u64 = files(&base.join("old")).unwrap().iter().map(|f| f.size).sum();
        assert_eq!((size.records, size.total()), (2, on_disk));
        let to = base.join("new");
        assert_eq!(look(&parts, &to, &size), Look::Ready { cloud: false });
        let mut seen = Vec::new();
        copy(&parts, &to, &AtomicBool::new(false), |d, t| seen.push((d, t))).unwrap();
        assert_eq!(seen.last(), Some(&(size.total(), size.total())));
        for (a, b) in [("records/2026-12-01_10-00-00/meta.json", true), ("dictations/a.txt", true), ("models/qwen3.5-4b/model.gguf", true)] {
            assert_eq!(std::fs::read(base.join("old").join(a)).unwrap(), std::fs::read(to.join(a)).unwrap(), "{a}");
            assert_eq!(base.join("old").join(a).exists(), b, "the old copy stays until the restart");
        }
        assert!(!to.join(MARK).exists());
        let old = left_behind(&parts, &to);
        assert_eq!(old.len(), 3);
        assert!(remove_old(&old, &parts_in(&to)).is_empty());
        assert!(!base.join("old/records").exists() && !base.join("old/models").exists());
        assert!(to.join("records/2026-12-01_10-00-00/audio.wav").is_file());
        let _ = std::fs::remove_dir_all(base.parent().unwrap());
    }

    #[test]
    fn a_stop_removes_only_what_the_copy_made() {
        let base = temp("stop");
        fill(&base);
        let parts = here(&base);
        let to = base.join("new");
        put(&to.join("mine.txt"), "моє");
        let stop = AtomicBool::new(false);
        let r = copy(&parts, &to, &stop, |d, _| {
            if d > 0 {
                stop.store(true, Ordering::SeqCst);
            }
        });
        assert_eq!(r, Err(Failed::Stopped));
        let left: Vec<_> = std::fs::read_dir(&to).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["mine.txt"], "the person's own file stays, nothing of the copy does");
        assert!(base.join("old/records/2026-12-01_10-00-00/audio.wav").is_file());
        let _ = std::fs::remove_dir_all(base.parent().unwrap());
    }

    #[test]
    fn looks_at_the_chosen_folder() {
        let base = temp("look");
        fill(&base);
        let parts = here(&base);
        let size = size(&parts);
        assert_eq!(look(&parts, &base.join("old"), &size), Look::Same);
        assert_eq!(look(&parts, &base.join("old/"), &size), Look::Same);
        assert_eq!(look(&parts, &base.join("old/records/inner"), &size), Look::Inside);
        put(&base.join("theirs/records/2026-01-01_00-00-00/meta.json"), "{}");
        assert_eq!(look(&parts, &base.join("theirs"), &size), Look::Found(Size { records: 1, bytes: [2, 0, 0] }));
        std::fs::create_dir_all(base.join("empty/records")).unwrap();
        assert_eq!(look(&parts, &base.join("empty"), &size), Look::Ready { cloud: false }, "empty folders are no data");
        let _ = std::fs::remove_dir_all(base.parent().unwrap());
    }

    #[test]
    fn only_what_a_move_left_is_removed() {
        let base = temp("rm");
        fill(&base);
        let text = |p: &str| base.join(p).to_string_lossy().into_owned();
        put(&base.join("photos/a.jpg"), "x");
        put(&base.join("old/models/shipped.tzf"), "x");
        // the new folder has no records: nothing says they were moved
        put(&base.join("new/models/qwen3.5-4b/model.gguf"), "m");
        let now = parts_in(&base.join("new"));
        assert!(remove_old(&[text("photos"), text("old/records"), text("old/models/qwen3.5-4b"), "records".into()], &now).is_empty());
        assert!(base.join("photos/a.jpg").is_file() && base.join("old/records").is_dir());
        assert!(!base.join("old/models/qwen3.5-4b").exists());
        assert!(base.join("old/models/shipped.tzf").is_file(), "the program's own model stays");
        // moved back meanwhile: the folder is in use again
        assert!(remove_old(&[text("old/records")], &parts_in(&base.join("old"))).is_empty());
        assert!(base.join("old/records").is_dir());
        let _ = std::fs::remove_dir_all(base.parent().unwrap());
    }

    #[test]
    fn a_copy_cut_short_is_no_data_and_is_made_again() {
        let base = temp("cut");
        fill(&base);
        let parts = here(&base);
        let to = base.join("new");
        put(&to.join(MARK), "");
        put(&to.join("records/2026-12-01_10-00-00/audio.wav"), "xx");
        assert_eq!(look(&parts, &to, &size(&parts)), Look::Ready { cloud: false });
        copy(&parts, &to, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert_eq!(std::fs::metadata(to.join("records/2026-12-01_10-00-00/audio.wav")).unwrap().len(), 5000);
        let _ = std::fs::remove_dir_all(base.parent().unwrap());
    }

    #[test]
    fn a_file_changed_during_the_copy_arrives_as_changed() {
        let base = temp("late");
        fill(&base);
        let parts = here(&base);
        let to = base.join("new");
        let meta = base.join("old/records/2026-12-02_10-00-00/meta.json");
        let mut once = false;
        copy(&parts, &to, &AtomicBool::new(false), |done, total| {
            if done == total && !once {
                once = true;
                put(&meta, "{\"title\": \"Нова назва\"}");
                put(&base.join("old/records/2026-12-03_10-00-00/meta.json"), "{}");
            }
        })
        .unwrap();
        assert_eq!(std::fs::read(to.join("records/2026-12-02_10-00-00/meta.json")).unwrap(), std::fs::read(&meta).unwrap());
        assert!(to.join("records/2026-12-03_10-00-00/meta.json").is_file());
        let _ = std::fs::remove_dir_all(base.parent().unwrap());
    }

    #[test]
    fn onedrive_folders_are_told() {
        // SAFETY: the only test that sets this variable.
        unsafe { std::env::set_var("OneDriveCommercial", "C:\\Users\\О\\OneDrive - Фірма") };
        assert!(synced(Path::new("C:/Users/О/OneDrive - Фірма/Movo")));
        assert!(!synced(Path::new("C:/Users/О/OneDrive - Фірма2")));
        unsafe { std::env::remove_var("OneDriveCommercial") };
    }
}
