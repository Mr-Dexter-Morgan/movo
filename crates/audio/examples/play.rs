//! Plays a file and nothing else: another program's music for checks. MOVO_PLAY_TO=<part of a name> chooses the output.
//! play <file> <seconds>

use std::time::Duration;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [file, seconds] = &args[..] else { return Err("usage: play <file> <seconds>".into()) };
    let length = Duration::from_secs_f64(seconds.parse().map_err(|e| format!("seconds: {e}"))?);
    let sound = audio::playback::Playback::start(vec![file.into()], 0.0, 1.0)?;
    std::thread::sleep(length);
    match sound.position().error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
