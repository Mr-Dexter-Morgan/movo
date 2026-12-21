//! A summary of an invented talk by a real model, offline; for judging prompts and models.
//! cargo run --release -p summary --example try -- <llama-server.exe> <model.gguf> <talk.txt: «who: words» lines>
//!   [--detailed] [--context N] [--needs MB] [--stop-after S] [--die-after S: ends itself at once, the model must go too]
//! Prints the steps, the points with their line numbers, the time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use records::{Line, Who};
use summary::{Part, Talk, make, server};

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
    let t = Instant::now();
    let r = make(&talk, &m, args.iter().any(|a| a == "--detailed"), &|s| {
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
                    println!("{p:?} {at:?} {}{} | {} | {}", x.text, if x.doubt { " (?)" } else { "" }, rec.meta.names.get(&x.who).map_or("", String::as_str), x.due);
                }
            }
        }
    }
}
