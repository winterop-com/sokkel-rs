//! A program that stays, and answers requests as JSON lines.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::Command;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::process::{Group, LOOK, LastWords, show, wait_until};
use super::{Cancel, Limits, Settings, lock};
use crate::error::Error;
use crate::message::{CALL, Call, Message, Request};

/// How long a program has to end by itself.
const GRACE: Duration = Duration::from_millis(500);
/// The most calls to other plugins one session waits for at a time.
const CALLS: usize = 32;

/// On whose behalf something is asked: the plugins it came through, how long it may take, and
/// whether it is still waited for.
#[derive(Clone)]
pub(super) struct Errand {
    pub chain: Vec<String>,
    pub until: Instant,
    pub cancel: Cancel,
}

struct Waiting {
    tell: Sender<Result<Value, Error>>,
    errand: Errand,
}

#[derive(Default)]
struct State {
    next: u64,
    waiting: HashMap<u64, Waiting>,
    calls: usize,
    /// Why it has ended.
    ended: Option<String>,
    /// To its standard input, which closes when this goes.
    to: Option<Sender<Vec<u8>>>,
    used: Option<Instant>,
}

pub(super) struct Session {
    state: Mutex<State>,
    group: Mutex<Group>,
    limits: Limits,
    shows_errors: bool,
}

impl Session {
    /// Starts the program. `pass` is asked for what it wants of other plugins.
    pub fn start(
        command: &mut Command,
        &Settings {
            limits,
            shows_errors,
            ..
        }: &Settings,
        pass: impl Fn(Call, Errand) -> Result<Value, Error> + Send + Sync + 'static,
    ) -> Result<Arc<Self>, Error> {
        let mut group = Group::start(command, true)?;
        let child = group.child();
        let (Some(mut input), Some(out), Some(err)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(Error::NotStarted("it cannot be talked to".to_owned()));
        };
        let (to, lines) = channel::<Vec<u8>>();
        // on a thread of its own, so a program that does not read holds nobody up
        std::thread::spawn(move || {
            for line in lines {
                if input.write_all(&line).and_then(|()| input.flush()).is_err() {
                    break;
                }
            }
        });
        let session = Arc::new(Self {
            state: Mutex::new(State {
                to: Some(to),
                used: Some(Instant::now()),
                ..State::default()
            }),
            group: Mutex::new(group),
            limits,
            shows_errors,
        });
        let (reads, pass) = (session.clone(), Arc::new(pass));
        std::thread::spawn(move || {
            let (words, said) = LastWords::of(err, shows_errors);
            let wrong = reads.read(BufReader::new(out), &pass);
            reads.over(wrong, &words, &said);
        });
        Ok(session)
    }

    /// Reads what it says until it ends, or says something that is no message; gives what was wrong.
    fn read(
        self: &Arc<Self>,
        mut out: impl BufRead,
        pass: &Arc<impl Fn(Call, Errand) -> Result<Value, Error> + Send + Sync + 'static>,
    ) -> Option<String> {
        let most = self.limits.bytes;
        let mut line = Vec::new();
        loop {
            line.clear();
            match (&mut out)
                .take(most as u64 + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) | Err(_) => return None,
                Ok(_) => {}
            }
            if line.len() > most {
                return Some(format!("it printed a line of over {most} bytes"));
            }
            if line.trim_ascii().is_empty() {
                continue;
            }
            match serde_json::from_slice(&line) {
                Ok(Message::Success { id, result }) => self.answered(id, Ok(result)),
                Ok(Message::Failure { id, error, .. }) => {
                    self.answered(id, Err(Error::Failed(error)))
                }
                Ok(Message::Request(request)) => self.pass(request, pass),
                // a call ends with the request it was made for, never by itself
                Ok(Message::Cancel { .. }) => {}
                Err(_) => {
                    if self.shows_errors {
                        show(&[line.trim_ascii_end(), b"\n"].concat());
                    }
                    return Some("it printed a line that is no message".to_owned());
                }
            }
        }
    }

    fn answered(&self, id: u64, answer: Result<Value, Error>) {
        // one no longer waited for is dropped
        if let Some(waiting) = lock(&self.state).waiting.remove(&id) {
            let _ = waiting.tell.send(answer);
        }
    }

    /// Passes on what it asks of another plugin, on a thread of its own.
    fn pass(
        self: &Arc<Self>,
        request: Request,
        pass: &Arc<impl Fn(Call, Errand) -> Result<Value, Error> + Send + Sync + 'static>,
    ) {
        let id = request.id;
        let call = if request.method == CALL {
            serde_json::from_value::<Call>(request.params).map_err(|error| error.to_string())
        } else {
            Err(format!("the host has no {}", request.method))
        };
        let ready = call.and_then(|call| {
            let mut state = lock(&self.state);
            let errand = state
                .waiting
                .get(&call.during)
                .map(|waiting| waiting.errand.clone());
            let errand = errand.ok_or("the request it is for is not waited for")?;
            if state.calls >= CALLS {
                return Err(format!("it has {CALLS} calls out already"));
            }
            state.calls += 1;
            Ok((call, errand))
        });
        let (call, errand) = match ready {
            Ok(ready) => ready,
            Err(error) => return self.say(&Error::Refused(error).failure(id)),
        };
        let (session, pass) = (self.clone(), pass.clone());
        std::thread::spawn(move || {
            let answer = pass(call, errand);
            lock(&session.state).calls -= 1;
            session.say(&match answer {
                Ok(result) => Message::Success { id, result },
                Err(error) => error.failure(id),
            });
        });
    }

    fn say(&self, message: &Message) {
        if let Ok(mut line) = serde_json::to_vec(message) {
            line.push(b'\n');
            if let Some(to) = &lock(&self.state).to {
                let _ = to.send(line);
            }
        }
    }

    /// Everyone who waits hears that it has ended, and why.
    fn over(&self, wrong: Option<String>, words: &LastWords, said: &std::sync::mpsc::Receiver<()>) {
        lock(&self.state).to = None;
        if wrong.is_none() {
            wait_until(Instant::now() + GRACE, || lock(&self.group).has_ended());
        }
        let status = lock(&self.group).end();
        let _ = said.recv_timeout(GRACE);
        let why = wrong.unwrap_or_else(|| words.why(status));
        let mut state = lock(&self.state);
        for (_, waiting) in state.waiting.drain() {
            let _ = waiting.tell.send(Err(Error::Ended(why.clone())));
        }
        state.ended = Some(why);
    }

    /// Whether it no longer takes requests.
    pub fn is_over(&self) -> bool {
        let state = lock(&self.state);
        state.ended.is_some() || state.to.is_none()
    }

    pub fn call(&self, method: &str, params: Value, errand: Errand) -> Result<Value, Error> {
        let (tell, told) = channel();
        let (until, cancel) = (errand.until, errand.cancel.clone());
        let from;
        let id = {
            let mut state = lock(&self.state);
            if state.ended.is_some() || state.to.is_none() {
                return Err(Error::Ended("it has ended".to_owned()));
            }
            state.next += 1;
            state.used = Some(Instant::now());
            let id = state.next;
            // the plugin before this one, by the program that asked and not by what it says
            from = errand.chain.iter().rev().nth(1).cloned();
            state.waiting.insert(id, Waiting { tell, errand });
            id
        };
        self.say(&Message::Request(Request {
            id,
            method: method.to_owned(),
            params,
            from,
        }));
        let answer = loop {
            match told.recv_timeout(LOOK) {
                Ok(answer) => break answer,
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(Error::Ended("it has ended".to_owned()));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            let why = if cancel.is_cancelled() {
                Error::Cancelled
            } else if Instant::now() >= until {
                Error::TimedOut(self.limits.time)
            } else {
                continue;
            };
            lock(&self.state).waiting.remove(&id);
            self.say(&Message::Cancel { cancel: id });
            break Err(why);
        };
        lock(&self.state).used = Some(Instant::now());
        // A plugin that waits for another one can hear of the cancelling, or of the end of the
        // time, before the loop above looks. What it answers then is not an answer.
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if answer.is_ok() && Instant::now() >= until {
            return Err(Error::TimedOut(self.limits.time));
        }
        answer
    }

    /// Whether nothing has been asked of it for this long.
    pub fn is_idle(&self, time: Duration) -> bool {
        let state = lock(&self.state);
        state.waiting.is_empty() && state.used.is_some_and(|used| used.elapsed() >= time)
    }

    /// Closes its standard input, by which it is to end.
    pub fn close(&self) {
        lock(&self.state).to = None;
    }

    /// Waits for it to end after [`Session::close`], and ends it where it does not.
    pub fn end(&self, until: Instant) {
        if !wait_until(until, || lock(&self.state).ended.is_some()) {
            lock(&self.group).end();
        }
    }
}

/// Ends these sessions together.
pub(super) fn end_all(sessions: &[Arc<Session>]) {
    for session in sessions {
        session.close();
    }
    let until = Instant::now() + GRACE;
    for session in sessions {
        session.end(until);
    }
}
