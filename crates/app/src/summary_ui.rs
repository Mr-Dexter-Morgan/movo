//! A record's summary in the words its page shows.

use records::{Record, State};
use settings_window::{SummaryLine, SummaryState, SummaryView};
use summary::{Error, Part, Step, Summary, Talk};
use texts::{tr, trf};

use crate::records_ui::key;
use crate::summaries::{self, Stage};

/// `stage`: where the summary asked for is; `model`: one that writes summaries is downloaded.
pub fn view(r: &Record, stage: Option<Stage>, model: bool) -> SummaryView {
    let talk = Talk::of(r);
    let there = r.meta.state == State::Done && !talk.lines.is_empty() && !records::is_waiting(r);
    let (state, lines) = match stage {
        _ if !there => (SummaryState::Hidden, vec![]),
        // the one before stays to be read
        Some(Stage::Failed(e)) => (SummaryState::Failed(problem(&e)), summaries::of(r).ok().flatten().map_or(vec![], |(s, t)| lines(&s, &t))),
        Some(s) => working(s, &talk),
        None => match summaries::of(r) {
            Err(e) => (SummaryState::Failed(trf("Підсумок не читається: {}", &[&e])), vec![]),
            Ok(Some((s, t))) => (SummaryState::Ready { outdated: s.outdated(&t) }, lines(&s, &t)),
            Ok(None) if model => (SummaryState::None, vec![]),
            Ok(None) => (SummaryState::NoModel, vec![]),
        },
    };
    SummaryView { key: key(r), state, lines }
}

fn working(s: Stage, talk: &Talk) -> (SummaryState, Vec<SummaryLine>) {
    let state = |text: &str, percent| SummaryState::Working { text: text.into(), percent };
    match s {
        Stage::Working(s) => {
            let text = match s.step {
                Step::Reading => tr("Читаю розмову…"),
                Step::Writing => tr("Пишу підсумок…"),
                Step::Checking => tr("Перевіряю рішення й завдання…"),
            };
            (state(text, s.percent), lines(&s.so_far, talk))
        }
        Stage::Waiting => (state(tr("Підсумок почнеться, коли закінчиться попередня робота"), None), vec![]),
        _ => (state(tr("Запускаю модель…"), None), vec![]),
    }
}

/// Why there is no summary and what can be done.
fn problem(e: &Error) -> String {
    let gb = |mb: u64| {
        let s = format!("{:.1}", mb as f64 / 1024.0);
        if texts::current() == texts::Lang::Uk { s.replace('.', ",") } else { s }
    };
    match e {
        Error::NoRoom { needed_mb, free_mb: Some(free) } => {
            trf("Замало вільної відеопам’яті: потрібно {} ГБ, вільно {} ГБ. Закрийте гру чи іншу важку програму.", &[&gb(*needed_mb), &gb(*free)])
        }
        Error::NoRoom { needed_mb, free_mb: None } => trf("Для підсумків потрібна відеокарта, у якої вільно {} ГБ пам’яті.", &[&gb(*needed_mb)]),
        _ => tr("Підсумок не вдався. Текст розмови цілий, спробуйте ще раз.").into(),
    }
}

fn lines(s: &Summary, talk: &Talk) -> Vec<SummaryLine> {
    let mut out = vec![];
    if !s.about.is_empty() {
        out.push(SummaryLine::Heading(tr("Головне").into()));
        out.push(SummaryLine::Text(s.about.clone()));
    }
    for p in Part::ALL {
        if s.part(p).is_empty() {
            continue;
        }
        let title = match p {
            Part::Decisions => tr("Рішення"),
            Part::Tasks => tr("Завдання"),
            Part::Questions => tr("Відкриті питання"),
        };
        out.push(SummaryLine::Heading(title.into()));
        for x in s.part(p) {
            let line = x.at.first().and_then(|a| talk.lines.iter().position(|l| l.start == *a));
            // the name of now, not of the day the summary was made
            let who = talk.lines.iter().find(|l| l.key == x.who).map_or("", |l| &l.name);
            let who = if x.text.starts_with(who) { "" } else { who };
            let mut note: Vec<&str> = [who, x.due.as_str()].into_iter().filter(|t| !t.is_empty()).collect();
            if x.doubt {
                note.push(tr("перевірте за розмовою"));
            }
            out.push(SummaryLine::Point { text: x.text.clone(), note: note.join(" · "), time: line.map_or(String::new(), |i| records::clock(talk.lines[i].start)), line });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use summary::{Point, Shown};

    fn record(name: &str, state: State) -> (std::path::PathBuf, Record) {
        let d = std::env::temp_dir().join(format!("movo-summary-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut r = records::create(&d, std::time::SystemTime::now()).unwrap();
        r.meta.state = state;
        r.save_meta().unwrap();
        let lines = [1, 2].map(|n| records::Line { start: f64::from(n) * 10.0, end: None, who: records::Who::Speaker(n), text: format!("слово {n}") });
        std::fs::write(r.dir.join("record.md"), records::to_markdown("T", &lines)).unwrap();
        (d, r)
    }

    fn some() -> Summary {
        let task = Point { text: "Подзвонити".into(), who: "speaker:2".into(), due: "завтра".into(), at: vec![20.0], doubt: true, edited: false };
        Summary { about: "Про все".into(), tasks: vec![task], ..Default::default() }
    }

    #[test]
    fn a_kept_summary_shows_with_the_names_of_now_and_its_places() {
        let (d, mut r) = record("kept", State::Done);
        assert_eq!((view(&r, None, true).state, view(&r, None, false).state), (SummaryState::None, SummaryState::NoModel));
        Summary { of: Talk::of(&r).mark(), ..some() }.save(&r).unwrap();
        records::rename(&mut r, "speaker:2", "Олена").unwrap();
        let v = view(&r, None, false);
        assert_eq!(v.state, SummaryState::Ready { outdated: false }, "a new name is no new text; without the model it still shows");
        let point = SummaryLine::Point { text: "Подзвонити".into(), note: "Олена · завтра · перевірте за розмовою".into(), time: "00:00:20".into(), line: Some(1) };
        assert_eq!(v.lines, [SummaryLine::Heading("Головне".into()), SummaryLine::Text("Про все".into()), SummaryLine::Heading("Завдання".into()), point]);
        let named = Summary { tasks: vec![Point { text: "Олена подзвонить".into(), ..some().tasks[0].clone() }], ..some() };
        assert!(matches!(&lines(&named, &Talk::of(&r))[3], SummaryLine::Point { note, .. } if note == "завтра · перевірте за розмовою"), "a name is said once");
        let other = [records::Line { start: 5.0, end: None, who: records::Who::Me, text: "інше".into() }];
        std::fs::write(r.dir.join("record.md"), records::to_markdown("T", &other)).unwrap();
        let v = view(&r, None, true);
        assert_eq!(v.state, SummaryState::Ready { outdated: true });
        assert!(matches!(&v.lines[3], SummaryLine::Point { line: None, time, .. } if time.is_empty()), "its place is gone");
        std::fs::write(r.dir.join(summary::FILE), "{").unwrap();
        assert!(matches!(view(&r, None, true).state, SummaryState::Failed(_)));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn work_shows_what_there_is_already_and_an_unfinished_record_shows_nothing() {
        let (d, r) = record("work", State::Done);
        let s = Stage::Working(Shown { step: Step::Writing, percent: Some(40), so_far: some() });
        let v = view(&r, Some(s.clone()), true);
        assert!(matches!(v.state, SummaryState::Working { percent: Some(40), .. }) && v.lines.len() == 4);
        assert!(matches!(view(&r, Some(Stage::Waiting), true).state, SummaryState::Working { percent: None, .. }));
        let no_room = Error::NoRoom { needed_mb: 3584, free_mb: Some(1229) };
        assert!(matches!(view(&r, Some(Stage::Failed(no_room)), true).state, SummaryState::Failed(t) if t.contains("3,5") && t.contains("1,2")));
        std::fs::remove_dir_all(d).unwrap();
        let (d, r) = record("busy", State::Processing);
        assert_eq!(view(&r, Some(s), true).state, SummaryState::Hidden);
        std::fs::remove_dir_all(d).unwrap();
    }
}
