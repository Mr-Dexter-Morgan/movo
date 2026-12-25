//! What the page of a record would ask about: `doubts <record folder> [known word ...]`; a word «heard=written» answers
//! first (on a copy: it changes the record).

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("a record folder"));
    let rec = records::open(&dir, std::time::SystemTime::now()).expect("a record");
    let (answers, known): (Vec<String>, Vec<String>) = args.partition(|a| a.contains('='));
    for (heard, write) in answers.iter().filter_map(|a| a.split_once('=')) {
        let shown = records::doubts::shown(&records::text(&rec).1, &records::doubts::load(&rec), &[]);
        let group = shown.groups.iter().find(|g| g.forms.iter().any(|f| f.0 == heard)).expect("a doubtful word");
        let keys = group.forms.iter().flat_map(|f| f.1.clone()).collect();
        println!("{heard} = {write}: {:?} places", records::doubts::answer(&rec, &records::doubts::Answer::Write { keys, write: write.into() }));
    }
    let (_, lines, _) = records::text(&rec);
    let doubts = records::doubts::load(&rec);
    let shown = records::doubts::shown(&lines, &doubts, &known);
    let words: usize = lines.iter().map(|l| l.text.split_whitespace().count()).sum();
    let asked = shown.groups.iter().filter(|g| g.asked()).count();
    println!("{words} words, {} doubts, {} marked, {} groups, {asked} asked", doubts.len(), shown.marks.len(), shown.groups.len());
    for g in &shown.groups {
        let sure = |keys: &[String]| doubts.iter().filter(|d| keys.contains(&d.key())).map(|d| format!("{:.2}", d.sure)).collect::<Vec<_>>().join(" ");
        let forms: Vec<String> = g.forms.iter().map(|(f, keys, common)| format!("{f}{} [{}]", if *common { "*" } else { "" }, sure(keys))).collect();
        println!("{} {:>5.0} s  {}{}", if g.asked() { "?" } else { " " }, g.at, forms.join(" | "), g.known.as_ref().map(|k| format!("  → {k}")).unwrap_or_default());
    }
}
