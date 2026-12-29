//! Turns translations/<lang>/LC_MESSAGES/texts.po into a sorted table compiled into the crate.

use std::fmt::Write as _;
use std::path::Path;

#[path = "src/po.rs"]
mod po;

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../translations");
    for lang in ["en", "ru"] {
        let catalog = root.join(format!("{lang}/LC_MESSAGES/texts.po"));
        // relative: worktrees that share a build cache each watch their own file
        println!("cargo:rerun-if-changed=../../translations/{lang}/LC_MESSAGES/texts.po");
        let text = std::fs::read_to_string(&catalog).unwrap_or_else(|e| panic!("{}: {e}", catalog.display()));
        let mut pairs = po::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", catalog.display()));
        pairs.retain(|(id, s)| !id.is_empty() && !s.is_empty());
        pairs.sort();
        let mut out = format!("pub static {}: &[(&str, &str)] = &[\n", lang.to_uppercase());
        for (id, s) in &pairs {
            let _ = writeln!(out, "    ({id:?}, {s:?}),");
        }
        out.push_str("];\n");
        let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join(format!("{lang}.rs"));
        std::fs::write(dest, out).unwrap();
    }
}
