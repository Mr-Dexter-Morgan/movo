// Gathers changelog/ (English) and changelog/uk/ into one text per language for lib.rs: `<lang>.md` holds every released
// version, newest first, `<lang>-unreleased.md` what is written for the next one.
use std::path::Path;
use std::{env, fs};

/// `1.10.0.md` → [1, 10, 0]; none for any other file.
fn version_of(name: &str) -> Option<[u64; 3]> {
    let mut parts = name.strip_suffix(".md")?.split('.').map(|p| p.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

fn main() {
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../changelog");
    let out = env::var("OUT_DIR").unwrap();
    // cargo looks at every file inside
    println!("cargo:rerun-if-changed=../../changelog");
    let read = |path: &Path| fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    for (lang, dir) in [("en", root.clone()), ("uk", root.join("uk")), ("ru", root.join("ru"))] {
        let list_dir = if lang == "ru" { &root } else { &dir };
        let mut versions: Vec<_> = fs::read_dir(list_dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .filter_map(|f| {
                let mut path = f.ok()?.path();
                if lang == "ru" {
                    let translated = dir.join(path.file_name()?);
                    if translated.is_file() { path = translated; }
                }
                Some((version_of(path.file_name()?.to_str()?)?, path))
            })
            .collect();
        versions.sort_by(|a, b| b.cmp(a));
        let released: Vec<_> = versions.iter().map(|(_, path)| read(path)).collect();
        fs::write(Path::new(&out).join(format!("{lang}.md")), released.join("\n")).unwrap();
        fs::write(Path::new(&out).join(format!("{lang}-unreleased.md")), read(&if lang == "ru" && !dir.join("unreleased.md").is_file() { root.join("unreleased.md") } else { dir.join("unreleased.md") })).unwrap();
    }
}
