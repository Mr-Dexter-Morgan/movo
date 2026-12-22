//! The rules of `words.txt`: greetings and the like the model takes for something else, and what gets no emoji at all.

use std::sync::OnceLock;

/// Words that may stand before the first one of a «start» rule.
const LITTLE: [&str; 11] = ["ну", "о", "ой", "а", "і", "й", "та", "так", "oh", "well", "and"];

struct Rule {
    emoji: Option<&'static str>,
    start: bool,
    phrases: Vec<Vec<&'static str>>,
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        include_str!("words.txt")
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            .filter_map(|l| {
                let mut parts = l.split('|').map(str::trim);
                let (emoji, at, words) = (parts.next()?, parts.next()?, parts.next()?);
                let phrases = words.split(';').map(|p| p.split_whitespace().collect::<Vec<_>>()).filter(|p| !p.is_empty()).collect();
                Some(Rule { emoji: Some(emoji).filter(|e| *e != "-"), start: at == "start", phrases })
            })
            .collect()
    })
}

/// The words of `text` in small letters; «добраніч-шоу» and «п'ять» are one word each.
fn words(text: &str) -> Vec<String> {
    let low = text.to_lowercase();
    let mut out = vec![String::new()];
    let mut chars = low.chars().peekable();
    while let Some(c) = chars.next() {
        let word = out.last_mut().expect("never empty");
        let joins = matches!(c, '-' | '\'' | '’') && !word.is_empty() && chars.peek().is_some_and(|n| n.is_alphanumeric());
        if c.is_alphanumeric() || joins {
            word.push(c);
        } else if !word.is_empty() {
            out.push(String::new());
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

fn fits(phrase: &[&str], at: &[String]) -> bool {
    at.len() >= phrase.len() && phrase.iter().zip(at).all(|(p, w)| p.strip_suffix('*').map_or(p == w, |stem| w.starts_with(stem)))
}

/// What the rules say of a sentence: an emoji, `Some(None)` for none, `None` when no rule fits.
pub fn by_words(text: &str) -> Option<Option<&'static str>> {
    let w = words(text);
    let first = w.iter().take_while(|w| LITTLE.contains(&w.as_str())).count();
    rules()
        .iter()
        .find(|r| {
            let last = if r.start { first } else { w.len() };
            (0..=last).any(|i| r.phrases.iter().any(|p| fits(p, &w[i.min(w.len())..])))
        })
        .map(|r| r.emoji)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_decide_by_the_words_and_their_place() {
        for (want, text) in [
            (Some(Some("🎉")), "Але вітаю!"),
            (Some(Some("🎉")), "Вітаю тебе з підвищенням"),
            (Some(Some("🎉")), "Ну, вітаю з перемогою!"),
            (Some(Some("👋")), "Вітаю, давно не бачились"),
            (Some(Some("👋")), "О, привіт, як ти?"),
            (Some(Some("👋")), "Доброго  дня, колеги."),
            (Some(Some("👋")), "Hello there"),
            (Some(Some("😴")), "«На добраніч»"),
            (Some(None), "У неділю помер мій дідусь"),
            (Some(None), "Прийміть мої співчуття"),
            (Some(None), "Ага, звісно, геніальна ідея, молодець"),
            (Some(None), "Ну звісно!"),
            (None, "Він передавав тобі привіт"),
            (None, "Привітна адміністраторка все показала"),
            (None, "На добраніч-шоу купили квитки"),
            (None, "Номер мого помешкання 12"),
            (None, "Так"),
            (None, ""),
        ] {
            assert_eq!(by_words(text), want, "{text}");
        }
    }
}
