//! A program that is run for one answer.

use std::io::Read;
use std::process::Command;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::Value;

use super::process::{Group, LOOK, LastWords};
use super::{Cancel, Settings};
use crate::error::Error;

/// How long what a program printed may take to arrive once it has ended.
const REST: Duration = Duration::from_millis(500);

/// What a program printed: one JSON object.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The object.
    pub value: Value,
    /// Whether the app can use this answer again for the same words. A plugin whose answer is true
    /// only now prints `"cache": false`. The app itself must keep the answers.
    pub cache: bool,
}

impl Answer {
    /// The answer as a type of the app.
    pub fn read<T: DeserializeOwned>(self) -> Result<T, Error> {
        serde_json::from_value(self.value).map_err(|error| Error::Unreadable(error.to_string()))
    }
}

/// Runs a program to its end and gives what it printed.
pub(super) fn output(
    command: &mut Command,
    Settings {
        limits,
        shows_errors,
        ..
    }: &Settings,
    until: Instant,
    cancel: &Cancel,
) -> Result<Vec<u8>, Error> {
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let mut group = Group::start(command, false)?;
    let (Some(out), Some(err)) = (group.child().stdout.take(), group.child().stderr.take()) else {
        return Err(Error::NotStarted("its output cannot be read".to_owned()));
    };
    let most = limits.bytes;
    let (send, printed) = channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = out.take(most as u64 + 1).read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    let (words, said) = LastWords::of(err, *shows_errors);
    while !group.has_ended() {
        // what is not waited for ends with the group, as it goes out of scope
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if Instant::now() >= until {
            return Err(Error::TimedOut(limits.time));
        }
        std::thread::sleep(LOOK);
    }
    // whatever it started and left goes with it, and lets go of its output
    let status = group.end();
    if *shows_errors {
        // all of it is shown before the answer
        let _ = said.recv_timeout(REST);
    }
    let printed = printed
        .recv_timeout(REST)
        .map_err(|_| Error::Ended("it left something running".to_owned()))?;
    if printed.len() > most {
        return Err(Error::Unreadable(format!("it is over {most} bytes")));
    }
    if !status.is_some_and(|status| status.success()) {
        let _ = said.recv_timeout(REST);
        return Err(Error::Ended(words.why(status)));
    }
    Ok(printed)
}

/// What a program printed, as an answer.
pub(super) fn answer(printed: &[u8]) -> Result<Answer, Error> {
    let value: Value =
        serde_json::from_slice(printed).map_err(|error| Error::Unreadable(error.to_string()))?;
    if !value.is_object() {
        return Err(Error::Unreadable("it is no JSON object".to_owned()));
    }
    let cache = value.get("cache") != Some(&Value::Bool(false));
    Ok(Answer { value, cache })
}
