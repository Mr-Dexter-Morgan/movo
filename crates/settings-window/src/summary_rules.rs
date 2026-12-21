//! Which records get a summary by themselves, in the recording settings. The program keeps the rules and gives them with
//! `summary_rules`; the window asks for a change with `SummaryRule`.

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::{AgentRule, Open, SettingsWindow, SummaryRules, with};

/// The rules, by the ids of `Contacts`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SummaryRulesView {
    pub detailed: bool,
    /// a model that writes summaries is there
    pub model: bool,
    pub categories: Vec<u32>,
    pub people: Vec<(u32, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryRule {
    Detailed(bool),
    Category(u32, bool),
    /// None: as the person's categories
    Person(u32, Option<bool>),
}

/// The place in «Як категорія», «Так», «Ні».
fn place(a: Option<bool>) -> i32 {
    match a {
        None => 0,
        Some(true) => 1,
        Some(false) => 2,
    }
}

fn answer(place: i32) -> Option<bool> {
    match place {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// The rules as they are now (after `people`, whose names it shows).
pub fn summary_rules(view: SummaryRulesView) {
    with(|o| {
        o.summary_rules = view;
        show(o);
    });
}

fn show(o: &Open) {
    let (v, g) = (&o.summary_rules, o.ui.global::<SummaryRules>());
    let book = o.people.contacts();
    let row = |id: u32, name: &str, level: i32| AgentRule { id: id as i32, name: name.into(), level };
    g.set_detailed(v.detailed);
    g.set_model(v.model);
    let categories: Vec<AgentRule> = book.categories.iter().map(|(id, n)| row(*id, n, i32::from(v.categories.contains(id)))).collect();
    let people: Vec<AgentRule> = book.people.iter().map(|p| row(p.id, &p.name, place(v.people.iter().find(|r| r.0 == p.id).map(|r| r.1)))).collect();
    g.set_categories(ModelRc::new(VecModel::from(categories)));
    g.set_people(ModelRc::new(VecModel::from(people)));
}

pub(crate) fn connect(ui: &SettingsWindow) {
    fn ask(rule: SummaryRule) {
        with(|o| (o.hooks.summary_rule)(rule));
    }
    let g = ui.global::<SummaryRules>();
    g.on_detail(|on| ask(SummaryRule::Detailed(on)));
    g.on_category(|id, p| ask(SummaryRule::Category(id as u32, p == 1)));
    g.on_person(|id, p| ask(SummaryRule::Person(id as u32, answer(p))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_answer_is_its_place() {
        for p in 0..3 {
            assert_eq!(place(answer(p)), p);
        }
    }
}
