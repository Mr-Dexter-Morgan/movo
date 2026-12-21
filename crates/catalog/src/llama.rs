//! llama.cpp's server, which comes in an archive with every language model: unpacked beside the model at its first use.

use std::io::{Error, Result};
use std::path::{Path, PathBuf};

use crate::Model;

pub const MODEL: &str = "model.gguf";
pub const ARCHIVE: &str = "llama.zip";
const EXE: &str = "llama-server.exe";
/// The folders this module makes in a model's folder.
const FOLDER: &str = "llama-";
/// More than the server and its libraries take: an archive that unpacks to more is not theirs.
const MOST: u64 = 400 * 1024 * 1024;

/// What of the archive the server needs; its other programs are left there.
fn needed(name: &str) -> bool {
    name == EXE
        || name.starts_with("LICENSE")
        || matches!(name, "llama.dll" | "llama-common.dll" | "llama-server-impl.dll" | "mtmd.dll" | "libomp.dll" | "ggml.dll")
        || name.starts_with("ggml-") && name.ends_with(".dll")
}

fn folder_of(m: &Model) -> Option<String> {
    let f = m.files.iter().find(|f| f.name == ARCHIVE)?;
    Some(format!("{FOLDER}{}", &f.sha256[..12]))
}

/// The server's program for `m`, whose checked files are in `folder` (`Store::lease`).
pub fn server(m: &Model, folder: &Path) -> Result<PathBuf> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let name = folder_of(m).ok_or_else(|| Error::other(format!("{}: no {ARCHIVE}", m.id)))?;
    let to = folder.join(&name);
    if !to.join(EXE).is_file() {
        // whole or not there: under another name until all is written
        let tmp = folder.join(format!("{name}.tmp"));
        remove(folder)?;
        unpack(&folder.join(ARCHIVE), &tmp)?;
        std::fs::rename(&tmp, &to)?;
    }
    Ok(to.join(EXE))
}

fn unpack(archive: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir(to)?;
    let mut z = zip::ZipArchive::new(std::fs::File::open(archive)?).map_err(Error::other)?;
    let mut left = MOST;
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(Error::other)?;
        let name = f.name().to_string();
        if !needed(&name) || !crate::plain_name(&name) {
            continue;
        }
        let mut out = std::fs::File::create(to.join(&name))?;
        let n = std::io::copy(&mut std::io::Read::take(&mut f, left + 1), &mut out)?;
        left = left.checked_sub(n).ok_or_else(|| Error::other("the archive is too big"))?;
        out.sync_all()?;
    }
    if to.join(EXE).is_file() { Ok(()) } else { Err(Error::other(format!("no {EXE} in the archive"))) }
}

fn folders(folder: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(FOLDER) && e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path())
}

/// Deletes what was unpacked in a model's folder.
pub(crate) fn remove(folder: &Path) -> Result<()> {
    for d in folders(folder) {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

pub(crate) fn used_bytes(folder: &Path) -> u64 {
    folders(folder).flat_map(std::fs::read_dir).flatten().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Store, tests as t};
    use std::io::Write;

    fn archive(names: &[&str]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        for n in names {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(n.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    fn model(zip: &[u8]) -> Model {
        let mut m = t::small("lm", &[zip, b"weights"]);
        m.files[0].name = ARCHIVE.into();
        m.files[1].name = MODEL.into();
        m
    }

    #[test]
    fn the_server_is_unpacked_once_and_goes_with_the_model() {
        let dir = t::temp("llama");
        let s = Store::new(&dir);
        let zip = archive(&[EXE, "ggml-vulkan.dll", "llama-cli.exe", "../ggml-evil.dll", "ggml-/../../evil.dll", "LICENSE-X"]);
        let m = model(&zip);
        t::install(&s, &m, &[&zip, b"weights"]);
        let folder = s.folder(&m);
        std::fs::create_dir(folder.join("llama-old")).unwrap();
        let exe = server(&m, &folder).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(exe.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["LICENSE-X", "ggml-vulkan.dll", EXE]);
        assert_eq!(folders(&folder).count(), 1, "an older one is gone");
        assert!(used_bytes(&folder) > 0);
        std::fs::write(&exe, "still here").unwrap();
        server(&m, &folder).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "still here", "not unpacked again");
        s.delete(&m).unwrap();
        assert!(!folder.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_archive_without_the_server_is_an_error_and_leaves_no_server() {
        let dir = t::temp("llama-bad");
        for zip in [archive(&["llama-cli.exe"]), b"not an archive".to_vec()] {
            let m = model(&zip);
            std::fs::write(dir.join(ARCHIVE), &zip).unwrap();
            for _ in 0..2 {
                assert!(server(&m, &dir).is_err());
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
