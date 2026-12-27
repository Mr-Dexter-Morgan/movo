//! The model that writes summaries: the one chosen in Моделі, a file of the user's own among them, else the first ready.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use catalog::store::{Status, Store};
use catalog::{Model, Task};
use summary::server::Setup;

/// Summaries are made by models on this PC, chosen in Моделі, and by themselves by the rules. Off: only by the server the
/// user connects; such models and those rules are nowhere to be seen, what is downloaded stays.
pub const BUILT_IN: bool = false;
/// The catalog's id of the user's own file.
pub const OWN: &str = "gguf";

/// (the id chosen, the user's file), from the settings.
static CHOSEN: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

fn chosen() -> (String, String) {
    CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn set(model: &str, file: &str) {
    *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = (model.into(), file.into());
}

pub fn own_file() -> Option<PathBuf> {
    Some(chosen().1).filter(|f| !f.is_empty()).map(PathBuf::from)
}

pub fn is_gguf(file: &Path) -> bool {
    let mut b = [0; 4];
    std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == *b"GGUF"
}

/// The free memory of the video card the user's file needs: its weights, the text it reads and the work, MB; 0: no file.
pub fn needs_mb(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |m| m.len() / (1024 * 1024) * 21 / 20 + 1200)
}

pub struct Pick {
    pub model: &'static Model,
    file: Option<PathBuf>,
}

/// None: there is nothing to write summaries with.
pub fn pick(store: &Store) -> Option<Pick> {
    pick_of(catalog::all(), &chosen(), |m| store.status(m) == Status::Ready)
}

fn pick_of(all: &'static [Model], (id, file): &(String, String), ready: impl Fn(&Model) -> bool) -> Option<Pick> {
    let one = |m: &'static Model| {
        if !m.does(Task::Summaries) || !ready(m) {
            return None;
        }
        let file = m.takes_file().then(|| PathBuf::from(file));
        file.as_ref().is_none_or(|f| is_gguf(f)).then_some(Pick { model: m, file })
    };
    all.iter().find(|m| m.id == *id).and_then(one).or_else(|| all.iter().find_map(one))
}

impl Pick {
    /// `folder`: the model's checked files.
    pub fn setup(&self, folder: &Path) -> std::io::Result<Setup> {
        let m = self.model;
        let exe = catalog::llama::server(m, folder)?;
        let model = self.file.clone().unwrap_or_else(|| folder.join(catalog::llama::MODEL));
        let id = self.file.as_ref().and_then(|f| f.file_stem()).map_or(m.id.clone(), |n| n.to_string_lossy().into_owned());
        let needs_mb = self.file.as_ref().map_or(m.video_mb, |f| needs_mb(f));
        Ok(Setup { exe, model, id, context: m.context, needs_mb })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every choice against what is downloaded and whether the user's file is a model.
    #[test]
    fn the_chosen_one_or_the_first_ready() {
        let dir = std::env::temp_dir().join(format!("movo-summary-model-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("моя модель.gguf"), dir.join("not.gguf"));
        std::fs::write(&good, b"GGUF and more").unwrap();
        std::fs::write(&bad, b"GG").unwrap();
        let (good, bad) = (good.display().to_string(), bad.display().to_string());
        let q = "qwen3.5-4b";
        for (id, file, ready, want) in [
            ("", "", vec![], None),
            ("", "", vec![q], Some(q)),
            (q, "", vec![], None),
            (q, good.as_str(), vec![q, OWN], Some(q)),
            (OWN, good.as_str(), vec![q, OWN], Some(OWN)),
            (OWN, good.as_str(), vec![q], Some(q)),
            (OWN, bad.as_str(), vec![q, OWN], Some(q)),
            (OWN, "", vec![OWN], None),
            (q, good.as_str(), vec![OWN], Some(OWN)),
            ("gone", "", vec![q, OWN], Some(q)),
            ("tinyasr", "", vec!["tinyasr", "parakeet-uk"], None),
        ] {
            let p = pick_of(catalog::all(), &(id.into(), file.into()), |m| ready.contains(&m.id.as_str()));
            assert_eq!(p.as_ref().map(|p| p.model.id.as_str()), want, "{id} {file} {ready:?}");
            assert!(p.is_none_or(|p| p.file.is_some() == (p.model.id == OWN)));
        }
        assert_eq!((needs_mb(Path::new(&good)), needs_mb(&dir.join("none"))), (1200, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
