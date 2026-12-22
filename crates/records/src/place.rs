//! Where Movo keeps its files: the settings folder of a copy, and the data folder (records, models, dictations), which
//! the person may move. The app and movo-cli both call `choose` with the `data_dir` of `movo.json` before touching
//! data.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// The settings file's name.
pub const SETTINGS: &str = "movo.json";

static CHOSEN: RwLock<Option<PathBuf>> = RwLock::new(None);

/// The folder above `current` of a copy installed by Setup.exe or unpacked from its portable zip (the exe in
/// `current`, Update.exe beside that folder).
pub fn install_root(exe_dir: &Path) -> Option<&Path> {
    let root = exe_dir.parent()?;
    (exe_dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("current")) && root.join("Update.exe").is_file()).then_some(root)
}

/// The settings folder of a copy installed by Setup.exe: `%AppData%\Movo`, which updates, a new Setup run and an
/// uninstall leave alone (the last two remove the install folder). `MOVO_SETTINGS_DIR` replaces it (checks).
fn user_dir() -> Option<PathBuf> {
    std::env::var_os("MOVO_SETTINGS_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Movo")))
}

/// Where the settings file lives for the exe at `exe_dir`: next to it; for a copy installed by Setup.exe, in the
/// user's own folder (`user_dir`); for one unpacked from the portable zip (`.portable` beside `current`), in the
/// folder above `current`, which updates keep and which travels with the copy; for a build inside a Cargo `target*`
/// folder (dev runs), in the folder that holds that `target*` folder (the repository root).
pub fn settings_dir(exe_dir: &Path) -> PathBuf {
    settings_dir_with(exe_dir, user_dir())
}

pub fn settings_dir_with(exe_dir: &Path, user: Option<PathBuf>) -> PathBuf {
    if let Some(root) = install_root(exe_dir) {
        return match user {
            Some(u) if !root.join(".portable").exists() => u,
            _ => root.to_path_buf(),
        };
    }
    let mut p = exe_dir;
    while let Some(parent) = p.parent() {
        if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("target")) {
            return parent.to_path_buf();
        }
        p = parent;
    }
    exe_dir.to_path_buf()
}

/// The data folder the person chose (None: the usual places).
pub fn choose(dir: Option<PathBuf>) {
    if let Ok(mut c) = CHOSEN.write() {
        *c = dir;
    }
}

pub fn chosen() -> Option<PathBuf> {
    CHOSEN.read().ok().and_then(|c| c.clone())
}

/// `data_dir` of the settings file `file` (None: missing, empty or unreadable).
pub fn chosen_in(file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    v.get("data_dir").and_then(|d| d.as_str()).filter(|d| !d.trim().is_empty()).map(PathBuf::from)
}

/// `%AppData%\Movo`: records and dictations live here unless a data folder is chosen.
pub fn usual() -> PathBuf {
    std::env::var_os("APPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from).join("Movo")
}

/// The folder shown as Movo's data folder.
pub fn data() -> PathBuf {
    chosen().unwrap_or_else(usual)
}

/// Recorded conversations: the chosen folder's `records`, else `MOVO_RECORDS_DIR` (checks), else `usual()\records`.
pub fn records() -> PathBuf {
    if let Some(d) = chosen() {
        return d.join("records");
    }
    if let Some(d) = std::env::var_os("MOVO_RECORDS_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    usual().join("records")
}

/// Downloaded models: the chosen folder's `models`, else `models` beside the settings.
pub fn models(settings_dir: &Path) -> PathBuf {
    chosen().map_or_else(|| settings_dir.join("models"), |d| d.join("models"))
}

/// Kept dictations (a diagnostics setting).
pub fn dictations() -> PathBuf {
    data().join("dictations")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_builds_use_the_repository_root() {
        assert_eq!(settings_dir(Path::new("F:/r/target/release")), Path::new("F:/r"));
        assert_eq!(settings_dir(Path::new("F:/r/target-portable/release")), Path::new("F:/r"));
        assert_eq!(settings_dir(Path::new("D:/apps/dictation")), Path::new("D:/apps/dictation"));
    }

    #[test]
    fn a_chosen_folder_holds_all_data_and_wins_over_the_check_variable() {
        // SAFETY: the only test that sets these.
        unsafe { std::env::set_var("MOVO_RECORDS_DIR", "C:/x/records") };
        choose(None);
        assert_eq!(records(), PathBuf::from("C:/x/records"));
        assert_eq!(models(Path::new("C:/s")), PathBuf::from("C:/s/models"));
        assert_eq!(dictations(), usual().join("dictations"));
        choose(Some(PathBuf::from("D:/Дані Movo")));
        assert_eq!(records(), PathBuf::from("D:/Дані Movo/records"));
        assert_eq!(models(Path::new("C:/s")), PathBuf::from("D:/Дані Movo/models"));
        assert_eq!(dictations(), PathBuf::from("D:/Дані Movo/dictations"));
        choose(None);
        unsafe { std::env::remove_var("MOVO_RECORDS_DIR") };
        assert_eq!(records(), usual().join("records"));
        let f = std::env::temp_dir().join(format!("movo-place-{}.json", std::process::id()));
        std::fs::write(&f, "\u{feff}{\"data_dir\": \"D:\\\\Дані \\\"Movo\\\"\"}").unwrap();
        assert_eq!(chosen_in(&f), Some(PathBuf::from("D:\\Дані \"Movo\"")));
        std::fs::write(&f, "{\"data_dir\": \"  \"}").unwrap();
        assert_eq!(chosen_in(&f), None);
        let _ = std::fs::remove_file(&f);
    }
}
