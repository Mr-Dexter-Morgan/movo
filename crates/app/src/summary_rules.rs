//! Which records get a summary by themselves: the rules between the settings window and their file beside the records.

use std::path::Path;

use records::{Book, Record, State};
use settings_window::{PeopleAction, SummaryRule, SummaryRulesView};
use summary::{Rules, Summary, Talk};

pub fn view(root: &Path, model: bool) -> SummaryRulesView {
    let r = Rules::load(root).unwrap_or_default();
    SummaryRulesView { detailed: r.detailed, model, categories: r.categories.into_iter().collect(), people: r.people.into_iter().collect() }
}

pub fn change(root: &Path, rule: SummaryRule) -> Result<(), String> {
    Rules::change(root, |r| match rule {
        SummaryRule::Detailed(on) => r.detailed = on,
        SummaryRule::Category(id, true) => {
            r.categories.insert(id);
        }
        SummaryRule::Category(id, false) => {
            r.categories.remove(&id);
        }
        SummaryRule::Person(id, Some(yes)) => {
            r.people.insert(id, yes);
        }
        SummaryRule::Person(id, None) => {
            r.people.remove(&id);
        }
    })
}

/// The rule of a person or a category deleted goes with them.
pub fn follow(root: &Path, action: &PeopleAction) -> Result<(), String> {
    let rules = Rules::load(root)?;
    match *action {
        PeopleAction::Remove(id) if rules.people.contains_key(&id) => change(root, SummaryRule::Person(id, None)),
        PeopleAction::RemoveCategory(id) if rules.categories.contains(&id) => change(root, SummaryRule::Category(id, false)),
        _ => Ok(()),
    }
}

/// The record whose people or categories an action changes.
pub fn record_of(action: &PeopleAction) -> Option<&str> {
    match action {
        PeopleAction::Assign { record, .. } | PeopleAction::Name { record, .. } | PeopleAction::Categories { record, .. } => Some(record),
        PeopleAction::AddCategory { record, .. } => record.as_deref(),
        _ => None,
    }
}

/// The rules want its summary; rules that cannot be read want none.
pub fn wants(root: &Path, r: &Record) -> bool {
    match (Rules::load(root), Book::load(root)) {
        (Ok(rules), Ok(book)) => rules.wants(&book, &r.meta),
        _ => false,
    }
}

/// It has a finished text and no summary yet.
pub fn lacks(r: &Record) -> bool {
    r.meta.state == State::Done && !records::is_waiting(r) && matches!(Summary::load(r), Ok(None)) && !Talk::of(r).lines.is_empty()
}

pub fn detailed(root: &Path) -> bool {
    Rules::load(root).is_ok_and(|r| r.detailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_rules_are_kept_and_go_with_whom_they_are_for() {
        let root = std::env::temp_dir().join(format!("movo-summary-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let who = Book::change(&root, |b| b.add_person("Олена")).unwrap().unwrap();
        let mut r = records::create(&root, std::time::SystemTime::now()).unwrap();
        r.update_meta(|m| {
            m.state = State::Done;
            m.people.insert("speaker:1".into(), who);
        })
        .unwrap();
        assert!(!lacks(&r), "no text yet");
        let line = [records::Line { start: 1.0, end: None, who: records::Who::Speaker(1), text: "так".into() }];
        std::fs::write(r.dir.join("record.md"), records::to_markdown("T", &line)).unwrap();
        assert!(lacks(&r) && !wants(&root, &r) && !detailed(&root));
        for rule in [SummaryRule::Detailed(true), SummaryRule::Category(2, true), SummaryRule::Person(who, Some(true))] {
            change(&root, rule).unwrap();
        }
        assert!(wants(&root, &r) && detailed(&root));
        assert_eq!(view(&root, true), SummaryRulesView { detailed: true, model: true, categories: vec![2], people: vec![(who, true)] });
        follow(&root, &PeopleAction::RemoveCategory(2)).unwrap();
        follow(&root, &PeopleAction::Remove(who)).unwrap();
        assert_eq!(view(&root, false), SummaryRulesView { detailed: true, ..Default::default() });
        Summary::default().save(&r).unwrap();
        assert!(!lacks(&r));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
