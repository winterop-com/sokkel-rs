//! A program and all it starts, as one group that is ended together.

use std::io::{Read, Write, stderr};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};

use super::lock;
use crate::error::Error;

pub(super) const LOOK: Duration = Duration::from_millis(5);
/// How much of a line on standard error is kept.
const WORDS: usize = 2000;

pub(super) struct Group {
    child: Child,
    reaped: bool,
}

impl Group {
    pub fn start(command: &mut Command, listens: bool) -> Result<Self, Error> {
        let child = command
            .stdin(if listens {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|error| {
                Error::NotStarted(format!(
                    "{}: {error}",
                    command.get_program().to_string_lossy()
                ))
            })?;
        Ok(Self {
            child,
            reaped: false,
        })
    }

    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }

    fn pid(&self) -> Option<Pid> {
        Pid::from_raw(i32::try_from(self.child.id()).ok()?)
    }

    /// Whether the program has ended. It is left unreaped, so its number stays its own until
    /// [`Group::end`] has used it.
    pub fn has_ended(&self) -> bool {
        let look = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        self.reaped
            || self
                .pid()
                .is_none_or(|pid| !matches!(waitid(WaitId::Pid(pid), look), Ok(None)))
    }

    /// Ends the program, where it has not, and whatever it started and left.
    pub fn end(&mut self) -> Option<ExitStatus> {
        if !self.reaped {
            if let Some(pid) = self.pid() {
                // one that has ended already is no longer there to be told
                let _ = kill_process_group(pid, Signal::KILL);
            }
            self.reaped = true;
        }
        self.child.wait().ok()
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.end();
    }
}

/// The last line a program wrote to standard error.
#[derive(Clone, Default)]
pub(super) struct LastWords {
    line: Arc<Mutex<String>>,
}

impl LastWords {
    /// Reads all of it, so the program never waits to write. The receiver hears when it has ended.
    /// With `shows`, all of it also goes to the standard error of the app.
    pub fn of(mut from: impl Read + Send + 'static, shows: bool) -> (Self, Receiver<()>) {
        let words = Self::default();
        let (line, (done, ended)) = (words.line.clone(), channel());
        std::thread::spawn(move || {
            let (mut now, mut bytes) = (Vec::new(), [0; 4096]);
            while let Ok(read @ 1..) = from.read(&mut bytes) {
                if shows {
                    show(&bytes[..read]);
                }
                for byte in &bytes[..read] {
                    if *byte != b'\n' {
                        if now.len() < WORDS {
                            now.push(*byte);
                        }
                    } else {
                        keep(&line, &mut now);
                    }
                }
            }
            keep(&line, &mut now);
            let _ = done.send(());
        });
        (words, ended)
    }

    /// Why a program ended: what it said last, or else how it went.
    pub fn why(&self, status: Option<ExitStatus>) -> String {
        let line = lock(&self.line).clone();
        match (line.is_empty(), status) {
            (false, _) => line,
            (true, Some(status)) => format!("it ended with {status}"),
            (true, None) => "it ended".to_owned(),
        }
    }
}

/// Writes to the standard error of the app. An app without one loses only these words.
pub(super) fn show(bytes: &[u8]) {
    let _ = stderr().write_all(bytes);
}

fn keep(line: &Mutex<String>, now: &mut Vec<u8>) {
    let said = String::from_utf8_lossy(now);
    let said: String = said.trim().chars().filter(|c| !c.is_control()).collect();
    if !said.is_empty() {
        *lock(line) = said;
    }
    now.clear();
}

/// Waits a moment at a time until `done`, or `until`.
pub(super) fn wait_until(until: Instant, mut done: impl FnMut() -> bool) -> bool {
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(LOOK);
    }
}
