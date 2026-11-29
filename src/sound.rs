//! The bell (MessageBeep on Windows).

use crate::settings::Settings;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// Sound files tried in order for the desktop players.
const SOUNDS: [&str; 3] = [
    "/usr/share/sounds/freedesktop/stereo/bell.oga",
    "/usr/share/sounds/freedesktop/stereo/message.oga",
    "/usr/share/sounds/gnome/default/alerts/click.ogg",
];

fn play() {
    use std::process::{Command, Stdio};
    let run = |prog: &str, args: &[&str]| {
        Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    if cfg!(target_os = "macos") {
        if run("afplay", &["/System/Library/Sounds/Ping.aiff"]) || run("osascript", &["-e", "beep"]) {
            return;
        }
    } else {
        if run("canberra-gtk-play", &["-i", "bell"]) {
            return;
        }
        if let Some(f) = SOUNDS.iter().find(|f| std::path::Path::new(f).exists()) {
            if run("pw-play", &[f]) || run("paplay", &[f]) {
                return;
            }
        }
    }
    // the terminal we were started from, if any
    use std::io::Write;
    let _ = std::io::stderr().write_all(b"\x07");
}

pub fn beep(_ts: &Settings) {
    {
        let mut last = LAST.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(120)) {
            return;
        }
        *last = Some(Instant::now());
    }
    let _ = std::thread::Builder::new().name("bell".into()).spawn(play);
}
