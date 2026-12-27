//! A summary of an invented talk by a real model, offline; for judging prompts and models.
//! cargo run --release -p summary --example try -- <llama-server.exe> <model.gguf> <talk.txt: «who: words» lines>
//!   [--detailed] [--context N] [--needs MB] [--stop-after S] [--die-after S: ends itself at once, the model must go too]
//! A server that needs no key instead of the first two: <http://…/v1> <model>. The talk then goes to that server.
//! In the talk «Я» and «Вони» are the user and the other side, as in a record.
//! Prints the steps, the points with their line numbers, the time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use records::{Line, Who};
use summary::remote::{Remote, Target, Times};
use summary::{Address, Model, Part, Service, Talk, make, server};

fn after(seconds: Option<u64>, f: impl FnOnce() + Send + 'static) {
    if let Some(s) = seconds {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(s));
            f();
        });
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<u64>().ok());
    let text = std::fs::read_to_string(&args[2]).expect("the talk");
    let mut names: Vec<String> = vec![];
    let mut lines: Vec<Line> = vec![];
    for (who, words) in text.lines().filter_map(|l| l.split_once(": ")) {
        if let Some(w) = [Who::Me, Who::Them].into_iter().find(|w| records::who(*w) == who) {
            lines.push(Line { start: lines.len() as f64, end: None, who: w, text: words.into() });
            continue;
        }
        if !names.iter().any(|n| n == who) {
            names.push(who.into());
        }
        let n = names.iter().position(|n| n == who).unwrap_or(0) as u32 + 1;
        lines.push(Line { start: lines.len() as f64, end: None, who: Who::Speaker(n), text: words.into() });
    }
    let dir = std::env::temp_dir().join(format!("movo-try-{}", std::process::id()));
    let mut rec = records::create(&dir, std::time::SystemTime::now()).expect("a record");
    let _ = std::fs::remove_dir_all(&dir);
    rec.meta.names = names.iter().enumerate().map(|(i, n)| (format!("speaker:{}", i + 1), n.clone())).collect();
    let talk = Talk::from(&rec.meta, &lines);

    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    after(opt("--stop-after"), move || s.store(true, Ordering::SeqCst));
    after(opt("--die-after"), || std::process::abort());

    if args[0].starts_with("http") {
        let address = Address::parse(&args[0]).expect("an address");
        let target = Target { service: Service::Own, name: "try".into(), address, model: args[1].clone(), context: opt("--context").unwrap_or(32768) as usize, output: None, places: 1 };
        return shown(&talk, &Remote::new(target, Arc::new(|_| Ok(None)), stop, Times::default()), &args);
    }
    let t = Instant::now();
    let setup = server::Setup {
        exe: args[0].clone().into(),
        model: args[1].clone().into(),
        id: "try".into(),
        context: opt("--context").unwrap_or(32768) as usize,
        needs_mb: opt("--needs").unwrap_or(3600),
    };
    println!("{:?}", server::cards(&setup.exe));
    let m = match server::Server::start(&setup, stop) {
        Ok(m) => m,
        Err(e) => return println!("not started: {e:?} after {:.1} s", t.elapsed().as_secs_f64()),
    };
    println!("started in {:.1} s, process {}", t.elapsed().as_secs_f64(), m.pid());
    shown(&talk, &m, &args);
}

fn shown(talk: &Talk, m: &dyn Model, args: &[String]) {
    let t = Instant::now();
    let r = make(talk, m, args.iter().any(|a| a == "--detailed"), &|s| {
        let n = Part::ALL.map(|p| s.so_far.part(p).len());
        eprintln!("{:5.1} {:?} {:?} {n:?}", t.elapsed().as_secs_f64(), s.step, s.percent);
    });
    println!("{:.1} s", t.elapsed().as_secs_f64());
    match r {
        Err(e) => println!("{e:?}"),
        Ok(s) => {
            println!("detailed {}\nabout: {}", s.detailed, s.about);
            for p in Part::ALL {
                for x in s.part(p) {
                    let at: Vec<usize> = x.at.iter().map(|a| *a as usize + 1).collect();
                    println!("{p:?} {at:?} {}{} | {} | {}", x.text, if x.doubt { " (?)" } else { "" }, talk.lines.iter().find(|l| l.key == x.who).map_or("", |l| l.name.as_str()), x.due);
                }
            }
        }
    }
}
