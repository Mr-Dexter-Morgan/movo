//! One summary, quick (the whole talk at once) or detailed: the quick one first, then decisions and tasks again topic by
//! topic, each checked against its lines, and what is new among them added. What it was about and what is left open stay from the whole talk: a part of it
//! cannot tell.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::ask::{self, Heard, Model, Question};
use crate::compare::alike;
use crate::{Error, Part, Point, Summary, Talk};

/// Fewer lines than this are asked for at once also when a detailed summary is wanted: apart they lose what they are about.
const SHORT: usize = 120;
/// Questions asked side by side.
pub(crate) const TOGETHER: usize = 4;
const MOST: usize = 15;
const MOST_IN_PART: usize = 6;
const MOST_OPEN: usize = 8;
/// Room for the instructions and the answer, in tokens.
const ANSWER: usize = 3500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Reading,
    Writing,
    Checking,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub step: Step,
    /// of the whole work; none while it cannot be told
    pub percent: Option<u8>,
    /// the points there are already
    pub so_far: Summary,
}

type Tell<'a> = &'a (dyn Fn(Shown) + Sync);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tokens of lines `from..to`, rather more than fewer.
fn tokens(t: &Talk, from: usize, to: usize) -> usize {
    t.lines[from..to].iter().map(|l| (l.name.chars().count() + l.text.chars().count()) / 2 + 6).sum()
}

/// The lines `from..to` in pieces that fit `room` tokens.
fn pieces(t: &Talk, from: usize, to: usize, room: usize) -> Vec<(usize, usize)> {
    let (mut out, mut at, mut sum) = (vec![], from, 0);
    for i in from..to {
        let n = tokens(t, i, i + 1);
        if i > at && sum + n > room {
            out.push((at, i));
            (at, sum) = (i, 0);
        }
        sum += n;
    }
    if at < to {
        out.push((at, to));
    }
    out
}

/// Asks for a summary; `tell` hears how it goes. The empty talk has the empty summary.
pub fn make(t: &Talk, m: &dyn Model, detailed: bool, tell: Tell) -> Result<Summary, Error> {
    let whole = tokens(t, 0, t.lines.len()) + ANSWER <= m.context();
    let detailed = !whole || (detailed && t.lines.len() >= SHORT);
    let mut s = if t.lines.is_empty() {
        Summary::default()
    } else if detailed {
        by_topic(t, m, whole, tell)?
    } else {
        at_once(t, m, tell)?
    };
    if !t.lines.is_empty() && s.about.is_empty() && Part::ALL.iter().all(|p| s.part(*p).is_empty()) {
        return Err(unread());
    }
    s.model = m.id().into();
    s.by = m.by().into();
    s.made = records::stamp(std::time::SystemTime::now()).unwrap_or_default();
    s.detailed = detailed;
    s.of = t.mark();
    s.names = t.lines.iter().map(|l| (l.key.clone(), l.name.clone())).collect();
    Ok(s)
}

fn percent(from: f64, to: f64, done: f64) -> Option<u8> {
    Some((from + (to - from) * done.clamp(0.0, 1.0)) as u8)
}

fn share(done: u64, total: u64) -> f64 {
    done as f64 / total.max(1) as f64
}

fn at_once(t: &Talk, m: &dyn Model, tell: Tell) -> Result<Summary, Error> {
    let shown: Mutex<Option<Summary>> = Mutex::default();
    let answer = m.ask(&ask::points(t, 0, t.lines.len(), MOST), &|h| match h {
        Heard::Reading { done, total } => tell(Shown { step: Step::Reading, percent: percent(0.0, 100.0, share(done, total)), so_far: Summary::default() }),
        Heard::Text(a) => {
            let now = ask::read(a, t).unwrap_or_default();
            let mut shown = lock(&shown);
            if shown.as_ref() != Some(&now) {
                *shown = Some(now.clone());
                tell(Shown { step: Step::Writing, percent: None, so_far: now });
            }
        }
    })?;
    ask::read(&answer, t).ok_or_else(unread)
}

fn unread() -> Error {
    crate::Fault::Unreadable.into()
}

/// Runs `f` for 0..n, a few at a time; the first error stops the rest.
fn many<T: Send>(n: usize, f: impl Fn(usize) -> Result<T, Error> + Sync) -> Result<Vec<T>, Error> {
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, T)>> = Mutex::new(vec![]);
    let failed: Mutex<Option<Error>> = Mutex::default();
    std::thread::scope(|s| {
        for _ in 0..TOGETHER.min(n) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= n || lock(&failed).is_some() {
                    return;
                }
                match f(i) {
                    Ok(x) => lock(&out).push((i, x)),
                    Err(e) => {
                        lock(&failed).get_or_insert(e);
                    }
                }
            });
        }
    });
    if let Some(e) = lock(&failed).take() {
        return Err(e);
    }
    let mut out = out.into_inner().unwrap_or_else(|e| e.into_inner());
    out.sort_by_key(|x| x.0);
    Ok(out.into_iter().map(|x| x.1).collect())
}

fn quiet(m: &dyn Model, q: &Question) -> Result<String, Error> {
    m.ask(q, &|_| {})
}

/// The points of the parts together, in order, each once.
fn joined<'a>(parts: impl Iterator<Item = &'a Summary>) -> Summary {
    let mut all = Summary::default();
    for s in parts {
        for p in Part::ALL {
            for x in s.part(p) {
                if !all.part(p).iter().any(|o| o.text == x.text) {
                    all.part_mut(p).push(x.clone());
                }
            }
        }
    }
    all
}

fn by_topic(t: &Talk, m: &dyn Model, whole: bool, tell: Tell) -> Result<Summary, Error> {
    // how far the bar is after the reading, the parts and the checks
    const READ: f64 = 25.0;
    const WRITTEN: f64 = 65.0;
    const CHECKED: f64 = 95.0;
    const CHECK: [Part; 2] = [Part::Decisions, Part::Tasks];

    let wide = pieces(t, 0, t.lines.len(), m.context().saturating_sub(ANSWER).max(500));
    let overall = if whole {
        // the topics are asked right after it: the model still remembers the talk
        Some(at_once(t, m, &|s| {
            let percent = if s.step == Step::Reading { s.percent.map(|p| p / 10) } else { Some(10) };
            tell(Shown { percent, ..s });
        })?)
    } else {
        None
    };
    let began = if whole { 20.0 } else { 0.0 };
    let each = (READ - began) / wide.len() as f64;
    let mut starts = vec![];
    for (n, (a, b)) in wide.iter().enumerate() {
        let from = began + each * n as f64;
        let answer = m.ask(&ask::topics(t, *a, *b), &|h| {
            if let Heard::Reading { done, total } = h {
                tell(Shown { step: Step::Reading, percent: percent(from, from + each, share(done, total)), so_far: overall.clone().unwrap_or_default() });
            }
        })?;
        starts.extend(ask::starts(&answer, *a, *b));
    }
    // those asked side by side share the context
    let one = (m.context() / TOGETHER).saturating_sub(ANSWER / 2).max(500);
    let ends = starts.iter().skip(1).copied().chain([t.lines.len()]);
    let parts: Vec<(usize, usize)> = starts.iter().copied().zip(ends).flat_map(|(a, b)| pieces(t, a, b, one)).collect();

    // the quick one is shown until all parts are there. A part asks for open questions too, or the model puts them among
    // the decisions, but most are answered later in the talk: not shown before those are gone
    let shown = |parts: &Summary| match &overall {
        Some(o) => Summary { about: o.about.clone(), questions: o.questions.clone(), ..parts.clone() },
        None => Summary { questions: vec![], ..parts.clone() },
    };
    tell(Shown { step: Step::Writing, percent: percent(READ, WRITTEN, 0.0), so_far: overall.clone().unwrap_or_default() });
    let done: Mutex<(usize, Vec<Option<Summary>>)> = Mutex::new((0, vec![None; parts.len()]));
    many(parts.len(), |i| {
        let answer = quiet(m, &ask::points(t, parts[i].0, parts[i].1, MOST_IN_PART))?;
        let mut d = lock(&done);
        d.0 += 1;
        d.1[i] = ask::read(&answer, t);
        tell(Shown { step: Step::Writing, percent: percent(READ, WRITTEN, d.0 as f64 / parts.len() as f64), so_far: overall.clone().unwrap_or_else(|| shown(&joined(d.1.iter().flatten()))) });
        Ok(())
    })?;
    let found: Vec<Summary> = done.into_inner().unwrap_or_else(|e| e.into_inner()).1.into_iter().flatten().collect();
    // a part lost without a word would look like a part with nothing in it
    if found.len() < parts.len() {
        return Err(unread());
    }
    let mut all = joined(found.iter());

    // the whole talk was before the model when it made the quick ones: they stay, the topics add to them
    let quick = |p: Part| overall.as_ref().map(|o| o.part(p).clone()).unwrap_or_default();
    let points: Vec<(Part, Point)> = CHECK.into_iter().flat_map(|p| all.part(p).iter().cloned().map(move |x| (p, x))).collect();
    let so_far = overall.clone().unwrap_or_else(|| shown(&all));
    let n = Mutex::new(0);
    let kept = many(points.len(), |i| {
        let (p, x) = &points[i];
        let r = ask::checked(&quiet(m, &ask::check(t, *p, x))?, t, *p, x);
        let mut n = lock(&n);
        *n += 1;
        tell(Shown { step: Step::Checking, percent: percent(WRITTEN, CHECKED, f64::from(*n) / points.len() as f64), so_far: so_far.clone() });
        Ok((*p, r))
    })?;
    for p in CHECK {
        let points = all.part_mut(p);
        *points = quick(p);
        let quick = points.len();
        for x in kept.iter().filter(|k| k.0 == p).filter_map(|k| k.1.as_ref()) {
            // two notes of one thing may come out of the check the same
            let shared = |o: &Point| o.at.iter().any(|a| x.at.contains(a));
            if let Some(o) = points[..quick].iter_mut().find(|o| alike(o, x).is_some()) {
                // who and when are seen better from near
                if !x.who.is_empty() {
                    (o.who, o.due) = (x.who.clone(), x.due.clone());
                }
            } else if !points[..quick].iter().any(|o| shared(o) && o.who == x.who) && !points[quick..].iter().any(|o| o.text == x.text && shared(o)) {
                points.push(x.clone());
            }
        }
        let first = |x: &Point| x.at.iter().copied().fold(f64::MAX, f64::min);
        points.sort_by(|a, b| first(a).total_cmp(&first(b)));
    }
    if whole {
        return Ok(shown(&all));
    }
    if !all.questions.is_empty() {
        let answer = quiet(m, &ask::open(t, &all.questions, MOST_OPEN))?;
        all.questions = ask::still_open(&answer, std::mem::take(&mut all.questions), MOST_OPEN);
    }
    tell(Shown { step: Step::Checking, percent: Some(97), so_far: all.clone() });
    let abouts: Vec<String> = found.iter().map(|s| s.about.clone()).filter(|a| !a.is_empty()).collect();
    all.about = ask::read(&quiet(m, &ask::about(t, &abouts))?, t).ok_or_else(unread)?.about;
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::tests::talk;

    /// Answers by what it is asked; keeps the questions.
    struct Stand {
        context: usize,
        asked: Mutex<Vec<String>>,
        stop_at: usize,
        broken: &'static str,
    }

    impl Stand {
        fn new(context: usize) -> Stand {
            Stand { context, asked: Mutex::default(), stop_at: usize::MAX, broken: "nothing is broken" }
        }

        fn count(&self, what: &str) -> usize {
            lock(&self.asked).iter().filter(|a| a.contains(what)).count()
        }
    }

    impl Model for Stand {
        fn id(&self) -> &str {
            "stand"
        }

        fn context(&self) -> usize {
            self.context
        }

        fn ask(&self, q: &Question, heard: &(dyn Fn(Heard) + Sync)) -> Result<String, Error> {
            {
                let mut asked = lock(&self.asked);
                asked.push(q.user.clone());
                if asked.len() > self.stop_at {
                    return Err(Error::Stopped);
                }
            }
            if q.user.starts_with(self.broken) {
                return Ok("{\"about".into());
            }
            let first: usize = q.user.split('.').next().and_then(|n| n.parse().ok()).unwrap_or(1);
            heard(Heard::Reading { done: 1, total: 2 });
            let a = if q.user.contains("into its topics") {
                format!(r#"{{"topics":[{{"title":"a","start":{first}}},{{"title":"b","start":{}}}]}}"#, first + 50)
            } else if q.user.contains("A note from this part") {
                let kind = if q.user.contains("wrong") { "shown or explained" } else { "agreed by them" };
                format!(r#"{{"proof":"","yes":{},"kind":"{kind}","note":{{"text":"checked"}}}}"#, if first == 1 { 2 } else { first + 6 })
            } else if q.user.contains("noted as open") {
                r#"{"open":[2]}"#.into()
            } else if q.user.contains("Notes of the parts") {
                r#"{"about":"all of it"}"#.into()
            } else {
                format!(r#"{{"about":"p{first}","decisions":[{{"text":"right {first}","lines":[{first}]}},{{"text":"wrong {first}","lines":[{first}]}},{{"text":"right too {first}","lines":[{first}]}}],"tasks":[],"questions":[{{"text":"q {first}","lines":[{first}]}}]}}"#)
            };
            for i in 1..=a.len() {
                heard(Heard::Text(&a[..i]));
            }
            Ok(a)
        }
    }

    fn long(n: usize) -> Talk {
        talk(&(0..n).map(|i| (if i % 2 == 0 { "Я" } else { "Оля" }, "слово")).collect::<Vec<_>>())
    }

    #[test]
    fn a_short_talk_is_asked_about_once_also_in_detail() {
        for detailed in [false, true] {
            let (m, steps) = (Stand::new(32768), Mutex::new(vec![]));
            let s = make(&long(SHORT - 1), &m, detailed, &|s| lock(&steps).push(s)).unwrap();
            assert_eq!(lock(&m.asked).len(), 1);
            assert_eq!((s.about.as_str(), s.decisions.len(), s.detailed, s.model.as_str()), ("p1", 3, false, "stand"));
            let steps = steps.into_inner().unwrap();
            assert_eq!((steps[0].step, steps[0].percent), (Step::Reading, Some(50)));
            let counts: Vec<usize> = steps[1..].iter().map(|s| s.so_far.decisions.len() + s.so_far.questions.len()).collect();
            assert_eq!(counts, [0, 0, 1, 2, 3, 4], "nothing, what it is about, then points one by one");
        }
    }

    #[test]
    fn a_long_talk_in_detail_is_split_checked_and_its_questions_gone_through() {
        let (m, steps) = (Stand::new(32768), Mutex::new(vec![]));
        let s = make(&long(200), &m, true, &|s| lock(&steps).push(s.percent)).unwrap();
        assert_eq!((m.count("into its topics"), m.count("A note from"), m.count("noted as open"), m.count("Notes of the parts")), (1, 6, 0, 0));
        assert!(s.detailed && s.about == "p1");
        assert_eq!(s.decisions.iter().map(|d| (d.text.as_str(), d.at[0])).collect::<Vec<_>>(), [("right 1", 0.0), ("wrong 1", 0.0), ("right too 1", 0.0), ("checked", 500.0)], "the quick ones stay, a topic adds what is new and true");
        assert_eq!(s.questions.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), ["q 1"]);
        let p: Vec<u8> = steps.into_inner().unwrap().into_iter().flatten().collect();
        assert!(p.is_sorted() && p.last() == Some(&95), "{p:?}");
    }

    #[test]
    fn a_talk_that_does_not_fit_is_split_though_a_quick_one_was_asked() {
        let m = Stand::new(6000);
        let s = make(&long(2000), &m, false, &|_| {}).unwrap();
        assert!(s.detailed && m.count("into its topics") > 1 && s.about == "all of it");
        assert_eq!((m.count("noted as open"), m.count("Notes of the parts"), s.questions.len()), (1, 1, 1));
        assert!(lock(&m.asked).iter().all(|a| a.chars().count() / 2 < 6000), "no question is over the context");
    }

    #[test]
    fn a_part_that_cannot_be_read_is_an_error_not_an_empty_part() {
        let m = Stand { broken: "51. ", ..Stand::new(32768) };
        assert_eq!(make(&long(200), &m, true, &|_| {}), Err(unread()));
    }

    #[test]
    fn stopping_ends_it_at_any_question() {
        for stop_at in 0..8 {
            let m = Stand { stop_at, ..Stand::new(32768) };
            assert_eq!(make(&long(200), &m, true, &|_| {}), Err(Error::Stopped), "{stop_at}");
        }
    }

    #[test]
    fn nothing_said_needs_no_model() {
        let m = Stand::new(32768);
        assert_eq!(make(&Talk::default(), &m, true, &|_| {}).unwrap().decisions, []);
        assert!(lock(&m.asked).is_empty());
    }
}
