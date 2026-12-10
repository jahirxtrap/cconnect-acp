use std::env;
use std::io::Write;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const NATIVE_NOTICE: Duration = Duration::from_secs(2);
const OTHER_NOTICE: Duration = Duration::from_secs(4);

pub struct Copied {
    pub sequence: String,
    pub notice: String,
    pub shown: Duration,
}

pub fn copy(text: &str) -> Copied {
    let count = text.chars().count();
    let osc = format!("\x1b]52;c;{}\x07", STANDARD.encode(text));
    let tmux = env::var_os("TMUX").is_some();
    let remote = env::var_os("SSH_CONNECTION").is_some();
    if !remote {
        native(text.to_owned());
    }
    if tmux {
        tmux_buffer(text.to_owned());
    }
    let sequence = if tmux { format!("\x1bPtmux;{}\x1b\\", osc.replace('\x1b', "\x1b\x1b")) } else { osc };
    let (notice, shown) = match (remote, tmux) {
        (false, _) => (format!("copied {count} chars to clipboard"), NATIVE_NOTICE),
        (true, true) => (format!("copied {count} chars to tmux buffer · paste with prefix + ]"), OTHER_NOTICE),
        (true, false) => {
            let key = if cfg!(target_os = "macos") { "option" } else { "shift" };
            (format!("Copied to clipboard via OSC 52 · if paste fails, hold {key} while selecting for native copy"), OTHER_NOTICE)
        }
    };
    Copied { sequence, notice, shown }
}

fn tmux_buffer(text: String) {
    let iterm = env::var("LC_TERMINAL").is_ok_and(|terminal| terminal == "iTerm2");
    let arguments: &'static [&'static str] = if iterm { &["load-buffer", "-"] } else { &["load-buffer", "-w", "-"] };
    pipe("tmux", arguments, text);
}

#[cfg(any(windows, target_os = "macos"))]
fn native(text: String) {
    thread::spawn(move || {
        if let Ok(mut clipboard) = arboard::Clipboard::new() {
            let _ = clipboard.set_text(text);
        }
    });
}

#[cfg(not(any(windows, target_os = "macos")))]
fn native(text: String) {
    thread::spawn(move || {
        let tools: [(&str, &[&str]); 3] =
            [("wl-copy", &[]), ("xclip", &["-selection", "clipboard"]), ("xsel", &["--clipboard", "--input"])];
        tools.into_iter().any(|(program, arguments)| run(program, arguments, &text));
    });
}

fn pipe(program: &'static str, arguments: &'static [&'static str], text: String) {
    thread::spawn(move || run(program, arguments, &text));
}

fn run(program: &str, arguments: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(program).args(arguments).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    else {
        return false;
    };
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(text.as_bytes());
    }
    child.wait().is_ok_and(|status| status.success())
}
