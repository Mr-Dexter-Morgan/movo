//! What each version changed, from changelog/ (English) and changelog/uk/, a file per version: `## 1.1.0 — 2026-12-07`,
//! then `### New` / `### Fixed` (`### Нове` / `### Виправлено`), then `- item` lines; indented lines continue an item.
//! The files are compiled in (build.rs) for the window after an update; a downloaded release carries both languages in
//! its notes, each after a line `<!-- lang: en -->` / `<!-- lang: uk -->`. The marks `★` and `⚠` of an item and other
//! comments are for the release tools: left out here.

use texts::Lang;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub version: String,
    /// as written, ISO (2026-12-07); may be empty
    pub date: String,
    pub new: Vec<String>,
    pub fixed: Vec<String>,
}

const FIXED: [&str; 3] = ["Fixed", "Виправлено", "Исправлено"];
const BREAKING: char = '⚠';
const NOTABLE: char = '★';

/// The releases of a changelog in the order written (newest first).
pub fn parse(md: &str) -> Vec<Release> {
    let md = without_comments(md);
    let mut out: Vec<Release> = vec![];
    let mut fixed = false;
    // the item lines go on
    let mut open = false;
    for line in md.lines() {
        let t = line.trim_end();
        if let Some(h) = t.strip_prefix("## ") {
            let (version, date) = match h.split_once([' ', '\t']) {
                Some((v, rest)) => (v, rest.trim_start_matches([' ', '—', '–', '-']).trim()),
                None => (h.trim(), ""),
            };
            out.push(Release { version: version.trim_start_matches('v').to_string(), date: date.to_string(), ..Default::default() });
            fixed = false;
            open = false;
        } else if let Some(h) = t.strip_prefix("### ") {
            fixed = FIXED.contains(&h.trim());
            open = false;
        } else if let Some(r) = out.last_mut() {
            let list = if fixed { &mut r.fixed } else { &mut r.new };
            if let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                list.push(item.trim_start_matches([BREAKING, NOTABLE, '\u{fe0f}', ' ']).trim().to_string());
                open = true;
            } else if open && t.starts_with([' ', '\t']) && !t.trim().is_empty() {
                if let Some(last) = list.last_mut() {
                    last.push(' ');
                    last.push_str(t.trim());
                }
            } else {
                open = false;
            }
        }
    }
    out
}

fn without_comments(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut rest = md;
    while let Some((before, comment)) = rest.split_once("<!--") {
        out.push_str(before);
        rest = comment.split_once("-->").map_or("", |(_, after)| after);
    }
    out + rest
}

/// The part of release notes in `lang`: after its marker line up to the next marker; notes without markers whole.
pub fn pick_lang(notes: &str, lang: Lang) -> String {
    let want = match lang {
        Lang::En => "en",
        Lang::Uk => "uk",
        Lang::Ru => "ru",
    };
    let mut has_markers = false;
    let mut part: Option<String> = None;
    let mut inside = false;
    for line in notes.lines() {
        if let Some(code) = line.trim().strip_prefix("<!-- lang:").and_then(|s| s.strip_suffix("-->")) {
            has_markers = true;
            inside = code.trim() == want;
            continue;
        }
        if inside {
            let p = part.get_or_insert_with(String::new);
            p.push_str(line);
            p.push('\n');
        }
    }
    if has_markers {
        if lang == Lang::Ru && part.is_none() { return pick_lang(notes, Lang::En); }
        part.unwrap_or_default()
    } else { notes.to_string() }
}

/// The numbers of a version: `1.10.0-beta` → [1, 10, 0] (a suffix ignored, missing parts 0).
fn numbers(v: &str) -> [u64; 3] {
    let core = v.trim().trim_start_matches('v').split(['-', '+']).next().unwrap_or("");
    let mut n = [0; 3];
    for (i, p) in core.split('.').take(3).enumerate() {
        n[i] = p.parse().unwrap_or(0);
    }
    n
}

/// Whether version `a` is newer than `b`.
pub fn newer(a: &str, b: &str) -> bool {
    numbers(a) > numbers(b)
}

/// The releases newer than `after` and not newer than `upto`, newest first.
pub fn between(rs: &[Release], after: &str, upto: &str) -> Vec<Release> {
    let mut out: Vec<Release> = rs.iter().filter(|r| newer(&r.version, after) && !newer(&r.version, upto)).cloned().collect();
    out.sort_by_key(|r| std::cmp::Reverse(numbers(&r.version)));
    out
}

/// The files of the released versions compiled into this build, newest first.
pub fn released(lang: Lang) -> &'static str {
    match lang {
        Lang::En => include_str!(concat!(env!("OUT_DIR"), "/en.md")),
        Lang::Uk => include_str!(concat!(env!("OUT_DIR"), "/uk.md")),
        Lang::Ru => include_str!(concat!(env!("OUT_DIR"), "/ru.md")),
    }
}

fn unreleased(lang: Lang) -> &'static str {
    match lang {
        Lang::En => include_str!(concat!(env!("OUT_DIR"), "/en-unreleased.md")),
        Lang::Uk => include_str!(concat!(env!("OUT_DIR"), "/uk-unreleased.md")),
        Lang::Ru => include_str!(concat!(env!("OUT_DIR"), "/ru-unreleased.md")),
    }
}

/// The changelog compiled into the build of version `current`. What is not released yet comes first, without a date.
pub fn embedded(lang: Lang, current: &str) -> Vec<Release> {
    with_unreleased(parse(released(lang)), unreleased(lang), current)
}

/// `released` with the items written for the next version on top, under its number: `current` when that has no release
/// yet, else the one the marks of the items ask for.
fn with_unreleased(mut released: Vec<Release>, unreleased: &str, current: &str) -> Vec<Release> {
    let last = released.first().map_or("", |r| r.version.as_str());
    let version = if newer(current, last) { current.to_string() } else { next_version(last, unreleased) };
    if let Some(r) = parse(unreleased).pop().filter(|r| !r.new.is_empty() || !r.fixed.is_empty()) {
        released.insert(0, Release { version, date: String::new(), ..r });
    }
    released
}

/// The version after `last` as the changelog tool counts it: a breaking item takes the major (the minor while 0.x), a
/// notable one the minor, else the patch, which rolls into the minor after 99.
fn next_version(last: &str, unreleased: &str) -> String {
    let marked = |mark: char| unreleased.lines().any(|l| l.strip_prefix("- ").is_some_and(|i| i.starts_with(mark)));
    let [major, minor, patch] = numbers(last);
    if marked(BREAKING) && major > 0 {
        format!("{}.0.0", major + 1)
    } else if marked(BREAKING) || marked(NOTABLE) || patch >= 99 {
        format!("{major}.{}.0", minor + 1)
    } else {
        format!("{major}.{minor}.{}", patch + 1)
    }
}

/// «7 грудня 2026» / «December 7, 2026»; a date not in the ISO form as written.
pub fn date_label(iso: &str, lang: Lang) -> String {
    const UK_MONTHS: [&str; 12] = ["січня", "лютого", "березня", "квітня", "травня", "червня", "липня", "серпня", "вересня", "жовтня", "листопада", "грудня"];
    const RU_MONTHS: [&str; 12] = ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];
    const EN_MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut p = iso.split('-').map(|s| s.parse::<u32>().ok());
    let (Some(Some(y)), Some(Some(m @ 1..=12)), Some(Some(d @ 1..=31)), None) = (p.next(), p.next(), p.next(), p.next()) else {
        return iso.to_string();
    };
    let m = m as usize - 1;
    match lang {
        Lang::Uk => format!("{d} {} {y}", UK_MONTHS[m]),
        Lang::Ru => format!("{d} {} {y}", RU_MONTHS[m]),
        Lang::En => format!("{} {d}, {y}", EN_MONTHS[m]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW: [&str; 3] = ["New", "Нове", "Новое"];

    const SAMPLE: &str = "# What's new\n\nIntro text.\n\n## 1.2.0 — 2026-12-07\r\n\r\n### New\r\n- One\r\n  more line\r\n- Two\r\n\r\n### Fixed\r\n- Three\r\n\r\n## v1.1.0 - 2026-12-01\n- Plain item\n\n## 1.0.0\n";

    #[test]
    fn parses_versions_groups_and_continued_items() {
        let r = parse(SAMPLE);
        assert_eq!(r.len(), 3);
        assert_eq!((r[0].version.as_str(), r[0].date.as_str()), ("1.2.0", "2026-12-07"));
        assert_eq!(r[0].new, ["One more line", "Two"]);
        assert_eq!(r[0].fixed, ["Three"]);
        assert_eq!((r[1].version.as_str(), r[1].date.as_str()), ("1.1.0", "2026-12-01"));
        assert_eq!(r[1].new, ["Plain item"], "items before any group are new");
        assert_eq!((r[2].version.as_str(), r[2].date.as_str(), r[2].new.len()), ("1.0.0", "", 0));
    }

    #[test]
    fn version_order() {
        assert!(newer("1.10.0", "1.9.0"));
        assert!(!newer("1.1", "1.1.0"));
        assert!(!newer("1.1.0-beta", "1.1.0"));
        assert!(newer("2.0.0", "1.99.99"));
        assert!(!newer("", "0.0.1"));
    }

    #[test]
    fn range_after_upto_newest_first() {
        let r = parse(SAMPLE);
        let v = |rs: Vec<Release>| rs.into_iter().map(|r| r.version).collect::<Vec<_>>();
        assert_eq!(v(between(&r, "1.0.0", "1.2.0")), ["1.2.0", "1.1.0"]);
        assert_eq!(v(between(&r, "1.1.0", "1.1.0")), Vec::<String>::new());
        assert_eq!(v(between(&r, "1.0.0", "1.1.5")), ["1.1.0"], "a version missing from the file: what is there up to it");
        assert_eq!(v(between(&r, "0.9.0", "1.0.0")), ["1.0.0"]);
    }

    #[test]
    fn notes_pick_their_language() {
        let notes = "<!-- lang: en -->\r\n## 1.2.0\r\n- One\r\n<!-- lang: uk -->\r\n## 1.2.0\r\n- Один\r\n";
        assert_eq!(parse(&pick_lang(notes, Lang::Uk))[0].new, ["Один"]);
        assert_eq!(parse(&pick_lang(notes, Lang::En))[0].new, ["One"]);
        assert_eq!(pick_lang("## 1.2.0\n- One\n", Lang::Uk), "## 1.2.0\n- One\n", "no markers: the whole notes");
        assert_eq!(pick_lang("<!-- lang: en -->\n- One\n", Lang::Uk), "", "marked, but not in this language");
    }

    #[test]
    fn dates_in_each_language() {
        assert_eq!(date_label("2026-12-07", Lang::Uk), "7 грудня 2026");
        assert_eq!(date_label("2026-12-07", Lang::Ru), "7 декабря 2026");
        assert_eq!(date_label("2026-01-31", Lang::En), "January 31, 2026");
        assert_eq!(date_label("soon", Lang::En), "soon");
        assert_eq!(date_label("", Lang::Uk), "");
    }

    #[test]
    fn marks_and_comments_stay_out() {
        let r = parse("## 1.2.0 — 2026-12-07\n### New\n- ★ One «★» and <b>\n- ⚠️ Two\n  more\n\n<!-- compatible: `x` — why\n- not an item -->\n### Fixed\n- Three\n");
        assert_eq!((r[0].new.clone(), r[0].fixed.clone()), (vec!["One «★» and <b>".to_string(), "Two more".to_string()], vec!["Three".to_string()]));
    }

    #[test]
    fn unreleased_items_come_first_under_the_next_version() {
        let first = |items: &str, current: &str| {
            let r = with_unreleased(parse(SAMPLE), &format!("## Не випущено\n\n{items}"), current);
            (r.len(), r[0].version.clone(), r[0].date.clone())
        };
        let is = |n: usize, v: &str, d: &str| (n, v.to_string(), d.to_string());
        assert_eq!(first("### Нове\n- a\n", "1.2.0"), is(4, "1.2.1", ""));
        assert_eq!(first("### Нове\n- a\n- ★ b\n", "1.2.0"), is(4, "1.3.0", ""));
        assert_eq!(first("- ★ a\n- ⚠ b\n", "1.2.0"), is(4, "2.0.0", ""));
        assert_eq!(first("- ★ a\n", "1.5.0"), is(4, "1.5.0", ""), "the build already has its number");
        assert_eq!(first("", "1.2.0"), is(3, "1.2.0", "2026-12-07"), "nothing written yet");
        assert_eq!((next_version("0.4.2", "- ⚠ a").as_str(), next_version("1.4.99", "- a").as_str()), ("0.5.0", "1.5.0"));
    }

    #[test]
    fn embedded_files_agree_and_use_known_groups() {
        let (en, uk) = (parse(released(Lang::En)), parse(released(Lang::Uk)));
        let heads = |rs: &[Release]| rs.iter().map(|r| (r.version.clone(), r.date.clone())).collect::<Vec<_>>();
        assert_eq!(heads(&en), heads(&uk), "both languages have the same versions and dates");
        let ru = parse(released(Lang::Ru));
        assert_eq!(heads(&en), heads(&ru), "Russian has every version and date");
        for (a, b) in en.iter().zip(&ru) {
            assert_eq!((a.new.len(), a.fixed.len()), (b.new.len(), b.fixed.len()), "{}: Russian item count", a.version);
        }
        for (a, b) in en.iter().zip(&uk) {
            assert_eq!((a.new.len(), a.fixed.len()), (b.new.len(), b.fixed.len()), "{}: as many items in each language", a.version);
            assert!(!a.new.is_empty() || !a.fixed.is_empty(), "{}: has items", a.version);
            assert_ne!(date_label(&a.date, Lang::En), a.date, "{}: an ISO date", a.version);
        }
        let next = |lang| parse(unreleased(lang)).pop().map(|r| (r.new.len(), r.fixed.len()));
        assert_eq!(next(Lang::En), next(Lang::Uk), "unreleased: as many items in each language");
        assert_eq!(next(Lang::En), next(Lang::Ru));
        for md in [released(Lang::En), released(Lang::Uk), unreleased(Lang::En), unreleased(Lang::Uk), released(Lang::Ru), unreleased(Lang::Ru)] {
            for h in md.lines().filter_map(|l| l.strip_prefix("### ")) {
                assert!(NEW.contains(&h.trim()) || FIXED.contains(&h.trim()), "unknown group «{h}»");
            }
        }
        let versions: Vec<_> = en.iter().map(|r| r.version.clone()).collect();
        let mut sorted = versions.clone();
        sorted.sort_by_key(|v| std::cmp::Reverse(numbers(v)));
        assert_eq!(versions, sorted, "newest first");
    }

    /// Every version file is in the build, with all of its items, in both languages.
    #[test]
    fn every_file_is_compiled_in() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../changelog");
        for (lang, dir) in [(Lang::En, root.clone()), (Lang::Uk, root.join("uk")), (Lang::Ru, root.join("ru"))] {
            let all = embedded(lang, "0.0.0");
            let mut files = 0;
            for path in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).filter(|p| p.is_file()) {
                let name = path.file_stem().unwrap().to_str().unwrap();
                let items = std::fs::read_to_string(&path).unwrap().lines().filter(|l| l.starts_with("- ")).count();
                let shown = if name == "unreleased" { all.iter().find(|r| r.date.is_empty()) } else { all.iter().find(|r| r.version == name) };
                assert_eq!(shown.map_or(0, |r| r.new.len() + r.fixed.len()), items, "{name}");
                files += usize::from(items > 0);
            }
            assert_eq!(all.len(), files);
            assert!(all.iter().any(|r| r.version == "1.0.0") && all.iter().any(|r| r.version == "1.5.0"));
        }
    }
}
