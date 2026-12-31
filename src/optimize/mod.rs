//! "Optimize for this PC": finds the best recording settings by trying them out.
//!
//! Three processes take part. The Settings window asks a few questions and starts the conductor
//! (`--benchmark`, run.rs), which records with the same code as the always-running recorder.
//! That one stands aside meanwhile. The conductor starts a self-playing mini game (`--benchmark-scene`,
//! scene.rs) to record, and measures how both of them do. What to try and what the figures mean is
//! decided in search.rs. Settings then shows the result; nothing changes until the user accepts it.
//!
//! Each process watches the pipe to the one that started it, so none is ever left behind.

mod findings;
mod knowledge;
pub(crate) mod looks;
pub mod page;
pub mod plan;
pub mod run;
pub mod scene;
mod search;
mod sensors;
pub mod study;

use crate::config::{config_dir, Config};
use plan::{Answers, Outcome};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

/// Internal arguments.
pub const CONDUCT: &str = "--benchmark";
pub const SCENE: &str = "--benchmark-scene";

/// What the conductor gets on stdin, as TOML, followed by a line with `END`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Request {
    answers: Answers,
    config: Config,
}

const END: &str = "### end";

/// What it says at the end. Neither = cancelled by the user.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Reply {
    pub problem: Option<String>,
    /// Where the report was saved.
    pub report: Option<PathBuf>,
    pub outcome: Option<Outcome>,
}

/// Written while the test runs. It ends up in the report, so it only stays behind after a crash.
fn log_path() -> PathBuf {
    config_dir().join("optimize-log.txt")
}

/// A test that is running. Dropping it ends it.
pub struct Running {
    child: Child,
    reply: Receiver<Reply>,
}

impl Running {
    /// `done` is called, from another thread, once `reply` has something.
    pub fn start(config: &Config, answers: &Answers, done: impl FnOnce() + Send + 'static) -> Result<Running, String> {
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
        let request = Request { answers: answers.clone(), config: config.clone() };
        let request = toml::to_string(&request).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(log_path()); // of an earlier test
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = Command::new(exe).arg(CONDUCT).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY); // the game's window should get the focus
        }
        // stdin stays open: when it closes, the conductor knows that nobody waits for it any more.
        let sent = child.stdin.as_mut().map(|i| i.write_all(format!("{request}\n{END}\n").as_bytes()).and_then(|_| i.flush()));
        let out = child.stdout.take();
        let (Some(Ok(())), Some(mut out)) = (sent, out) else {
            let _ = child.kill();
            return Err("the test program did not start".into());
        };
        let (tx, reply) = channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = out.read_to_string(&mut text);
            let broken = || Reply { problem: Some("The test ended unexpectedly.".into()), report: run::rescue_log(), ..Reply::default() };
            let _ = tx.send(if text.trim().is_empty() { broken() } else { toml::from_str(&text).unwrap_or_else(|_| broken()) });
            done();
        });
        Ok(Running { child, reply })
    }

    pub fn reply(&self) -> Option<Reply> {
        self.reply.try_recv().ok()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
