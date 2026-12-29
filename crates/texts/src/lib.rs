//! The interface language and the program's texts outside the Slint windows. Texts are written in Ukrainian in the
//! code (`tr("…")`, `trf("… {} …", &[…])`); their English is in translations/en/LC_MESSAGES/texts.po. The Slint
//! windows translate their own `@tr` texts from the .po file named after their crate in the same folder.

use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(test)]
mod po;
pub mod swap;

mod table {
    include!(concat!(env!("OUT_DIR"), "/en.rs"));
    include!(concat!(env!("OUT_DIR"), "/ru.rs"));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Uk,
    En,
    Ru,
}

static LANG: AtomicU8 = AtomicU8::new(0);

/// The language every text is shown in from now on.
pub fn set(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn current() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        x if x == Lang::En as u8 => Lang::En,
        x if x == Lang::Ru as u8 => Lang::Ru,
        _ => Lang::Uk,
    }
}

/// The language a setting asks for: "uk", "en", "ru", anything else as Windows.
pub fn from_setting(value: &str) -> Lang {
    match value {
        "uk" => Lang::Uk,
        "en" => Lang::En,
        "ru" => Lang::Ru,
        _ => windows(),
    }
}

/// Ukrainian or Russian when selected in Windows, English otherwise.
pub fn windows() -> Lang {
    // SAFETY: plain query.
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    from_langid(id)
}

fn from_langid(id: u16) -> Lang {
    // the primary language is the low 10 bits; 0x22 is Ukrainian, 0x19 is Russian
    match id & 0x3ff {
        0x22 => Lang::Uk,
        0x19 => Lang::Ru,
        _ => Lang::En,
    }
}

/// `s` as a search compares it: lower case, and ’ ʼ ‘ as '.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if matches!(c, '\u{2019}' | '\u{02BC}' | '\u{2018}') { '\'' } else { c })
        .collect()
}

/// What the Slint windows' bundled translations call the language ("" is the Ukrainian they are written in).
pub fn slint_code(lang: Lang) -> &'static str {
    match lang {
        Lang::Uk => "",
        Lang::En => "en",
        Lang::Ru => "ru",
    }
}

/// `uk` in the current language.
pub fn tr(uk: &'static str) -> &'static str {
    match current() {
        Lang::Uk => uk,
        Lang::En => english(uk).unwrap_or(uk),
        Lang::Ru => russian(uk).unwrap_or(uk),
    }
}

/// `uk` in the current language with each `{}` replaced by the next of `args`.
pub fn trf(uk: &'static str, args: &[&dyn Display]) -> String {
    let mut out = String::new();
    let mut args = args.iter();
    let mut parts = tr(uk).split("{}");
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for p in parts {
        if let Some(a) = args.next() {
            out.push_str(&a.to_string());
        }
        out.push_str(p);
    }
    out
}

fn english(uk: &str) -> Option<&'static str> {
    table::EN.binary_search_by(|(id, _)| (*id).cmp(uk)).ok().map(|i| table::EN[i].1)
}

fn russian(uk: &str) -> Option<&'static str> {
    table::RU.binary_search_by(|(id, _)| (*id).cmp(uk)).ok().map(|i| table::RU[i].1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                if !matches!(p.file_name().and_then(|n| n.to_str()), Some("target" | ".git")) {
                    files(&p, ext, out);
                }
            } else if p.extension().is_some_and(|x| x == ext) {
                out.push(p);
            }
        }
    }

    /// The string literals that follow each `call` in `text` (the call's first argument).
    fn literals(text: &str, call: &str) -> Vec<String> {
        let mut out = vec![];
        let mut rest = text;
        while let Some(i) = rest.find(call) {
            // `tr(` itself, not the end of another name such as `push_str(`
            let whole = !rest[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_');
            rest = &rest[i + call.len()..];
            if !whole {
                continue;
            }
            let mut s = String::new();
            let mut chars = rest.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => match chars.next() {
                        Some('n') => s.push('\n'),
                        Some(o) => s.push(o),
                        None => break,
                    },
                    '"' => break,
                    _ => s.push(c),
                }
            }
            out.push(s);
        }
        out
    }

    fn po_file(domain: &str) -> Vec<(String, String)> {
        let p = root().join(format!("translations/en/LC_MESSAGES/{domain}.po"));
        po::parse(&std::fs::read_to_string(&p).unwrap()).unwrap().into_iter().filter(|(id, _)| !id.is_empty()).collect()
    }

    /// Every text the code shows has its English, and the English keeps every `{}`; nothing in the file is unused.
    fn check(domain: &str, used: BTreeSet<String>) {
        let po = po_file(domain);
        let known: BTreeSet<String> = po.iter().map(|(id, _)| id.clone()).collect();
        let missing: Vec<_> = used.difference(&known).collect();
        assert!(missing.is_empty(), "{domain}.po has no English for {missing:#?}");
        let unused: Vec<_> = known.difference(&used).collect();
        assert!(unused.is_empty(), "{domain}.po has texts the code no longer shows: {unused:#?}");
        for (id, s) in &po {
            assert!(!s.is_empty(), "{domain}.po: no English for {id:?}");
            assert_eq!(id.matches("{}").count(), s.matches("{}").count(), "{domain}.po: placeholders differ in {id:?}");
        }
    }

    #[test]
    fn every_rust_text_has_its_english() {
        let mut rs = vec![];
        files(&root().join("crates"), "rs", &mut rs);
        let mut used = BTreeSet::new();
        for f in rs.iter().filter(|f| !f.ends_with("texts/src/lib.rs")) {
            let text = std::fs::read_to_string(f).unwrap();
            for call in ["tr(\"", "trf(\""] {
                used.extend(literals(&text, call));
            }
        }
        assert!(used.len() > 20, "the scan found the texts ({})", used.len());
        check("texts", used);
    }

    #[test]
    fn russian_catalogues_match_english_and_keep_placeholders() {
        for domain in ["texts", "settings-window"] {
            let en: std::collections::BTreeMap<_, _> = po_file(domain).into_iter().collect();
            let path = root().join(format!("translations/ru/LC_MESSAGES/{domain}.po"));
            let ru: std::collections::BTreeMap<_, _> = po::parse(&std::fs::read_to_string(path).unwrap()).unwrap().into_iter().filter(|(id, _)| !id.is_empty()).collect();
            assert_eq!(en.keys().collect::<Vec<_>>(), ru.keys().collect::<Vec<_>>());
            for (id, translated) in ru {
                assert!(!translated.trim().is_empty(), "{domain}: {id}");
                assert_eq!(id.matches("{}").count(), translated.matches("{}").count(), "{domain}: {id}");
                if domain == "texts" { assert_eq!(russian(&id), Some(translated.as_str())); }
            }
        }
    }

    #[test]
    fn the_compiled_table_is_the_file_s() {
        for (id, s) in po_file("texts") {
            assert_eq!(english(&id), Some(s.as_str()), "{id}");
        }
    }

    #[test]
    fn every_window_text_has_its_english() {
        let mut slint = vec![];
        files(&root().join("crates/settings-window/ui"), "slint", &mut slint);
        let used: BTreeSet<String> = slint.iter().flat_map(|f| literals(&std::fs::read_to_string(f).unwrap(), "@tr(\"")).collect();
        assert!(used.len() > 20, "the scan found the texts ({})", used.len());
        check("settings-window", used);
    }

    #[test]
    fn language_from_windows_and_settings() {
        assert_eq!(from_langid(0x0422), Lang::Uk, "Ukrainian (Ukraine)");
        assert_eq!(from_langid(0x0409), Lang::En, "English (US)");
        assert_eq!(from_langid(0x0415), Lang::En, "Polish: English");
        assert_eq!(from_setting("uk"), Lang::Uk);
        assert_eq!(from_setting("en"), Lang::En);
        assert_eq!(from_setting("ru"), Lang::Ru);
        assert_eq!(from_langid(0x0419), Lang::Ru);
        assert_eq!(slint_code(Lang::Ru), "ru");
    }

    #[test]
    fn texts_follow_the_language() {
        // the only test that changes the language
        assert_eq!(tr("Вийти"), "Вийти");
        set(Lang::En);
        assert_eq!(tr("Вийти"), "Quit");
        assert_eq!(trf("Мікрофон не відкрився: {}", &[&"busy"]), "Microphone did not open: busy");
        assert_eq!(tr("не з таблиці"), "не з таблиці", "a text with no English stays as it is");
        set(Lang::Ru);
        assert_eq!(tr("Вийти"), "Выход");
        assert_eq!(trf("Мікрофон не відкрився: {}", &[&"busy"]), "Не удалось открыть микрофон: busy");
        set(Lang::Uk);
        assert_eq!(trf("Мікрофон не відкрився: {}", &[&"busy"]), "Мікрофон не відкрився: busy");
    }
}
