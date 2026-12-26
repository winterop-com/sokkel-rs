//! For a plugin written in Rust: the loop of a session.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};

use crate::message::{CALL, Call, LINE_LIMIT, Message, Request};

/// Why another plugin gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    /// What went wrong, for a person.
    pub error: String,
    /// What went wrong, for a program: [`NOT_ENABLED`](crate::NOT_ENABLED) when a person must
    /// enable the other plugin.
    pub code: Option<String>,
}

impl CallError {
    fn new(error: impl ToString) -> Self {
        Self {
            error: error.to_string(),
            code: None,
        }
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.error)
    }
}

impl std::error::Error for CallError {}

/// With this, `?` returns it as the plugin's own failure.
impl From<CallError> for String {
    fn from(why: CallError) -> Self {
        why.error
    }
}

type Told = Result<Value, CallError>;

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Line {
    out: Mutex<Box<dyn Write + Send>>,
    limit: usize,
    next: AtomicU64,
    /// The calls to other plugins that are waited for.
    waiting: Mutex<HashMap<u64, Sender<Told>>>,
    /// The host's requests being answered.
    answering: Mutex<HashMap<u64, Arc<AtomicBool>>>,
}

impl Line {
    fn say(&self, message: &Message) -> io::Result<()> {
        let mut line = serde_json::to_vec(message)?;
        if line.len() > self.limit {
            let error = format!("its answer is over {} bytes", self.limit);
            line = match message {
                Message::Success { id, .. } | Message::Failure { id, .. } => {
                    let (id, code) = (*id, None);
                    serde_json::to_vec(&Message::Failure { id, error, code })?
                }
                _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, error)),
            };
        }
        line.push(b'\n');
        let mut out = lock(&self.out);
        out.write_all(&line)?;
        out.flush()
    }
}

/// The request that the plugin answers now: whether it is still waited for, and how to ask other
/// plugins.
pub struct Asked {
    id: u64,
    cancelled: Arc<AtomicBool>,
    line: Arc<Line>,
}

impl Asked {
    /// Whether nobody waits for the answer any more. Long work must check this from time to time,
    /// and stop.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Asks another plugin for something, through the host. The manifest names the plugin and the
    /// method in `calls`, and the other plugin has the method in `offers`.
    pub fn call(&self, plugin: &str, method: &str, params: Value) -> Result<Value, CallError> {
        let id = self.line.next.fetch_add(1, Ordering::Relaxed);
        let (tell, told) = channel();
        lock(&self.line.waiting).insert(id, tell);
        let call = Call {
            during: self.id,
            plugin: plugin.to_owned(),
            method: method.to_owned(),
            params,
        };
        let request = Request {
            id,
            method: CALL.to_owned(),
            params: json!(call),
            from: None,
        };
        let answer = match self.line.say(&Message::Request(request)) {
            Ok(()) => told
                .recv()
                .unwrap_or_else(|_| Err(CallError::new("the host is gone"))),
            Err(error) => Err(CallError::new(error)),
        };
        lock(&self.line.waiting).remove(&id);
        answer
    }
}

/// Serves a session on standard input and output until the host closes it. Each request is answered
/// on a thread of its own.
///
/// Do not print anything else to standard output: a line that is not a message ends the session.
/// You can print to standard error. If the program ends with a failure, the host shows its last
/// line.
///
/// ```no_run
/// use serde_json::json;
///
/// fn main() -> std::io::Result<()> {
///     sokkel_plugins::serve(|request, _asked| match request.method.as_str() {
///         "greet" => Ok(json!("hello")),
///         other => Err(format!("there is no {other}")),
///     })
/// }
/// ```
pub fn serve(
    answer: impl Fn(&Request, &Asked) -> Result<Value, String> + Send + Sync + 'static,
) -> io::Result<()> {
    let limit = std::env::var(LINE_LIMIT)
        .ok()
        .and_then(|limit| limit.parse().ok());
    serve_on(
        io::stdin().lock(),
        io::stdout(),
        limit.unwrap_or(usize::MAX),
        answer,
    )
}

/// [`serve`] on other streams than the standard ones, as in a test. It takes the longest line that
/// it can write.
///
/// ```
/// use std::io::{BufReader, Read};
/// use serde_json::json;
///
/// let (mut said, out) = std::io::pipe().unwrap();
/// let asked = "{\"id\":1,\"method\":\"greet\"}\n";
/// sokkel_plugins::serve_on(asked.as_bytes(), out, 1000, |_, _| Ok(json!("hello"))).unwrap();
/// let mut line = String::new();
/// said.read_to_string(&mut line).unwrap();
/// assert_eq!(line, "{\"id\":1,\"result\":\"hello\"}\n");
/// ```
pub fn serve_on(
    input: impl BufRead,
    out: impl Write + Send + 'static,
    limit: usize,
    answer: impl Fn(&Request, &Asked) -> Result<Value, String> + Send + Sync + 'static,
) -> io::Result<()> {
    let line = Arc::new(Line {
        out: Mutex::new(Box::new(out)),
        limit,
        next: AtomicU64::new(1),
        waiting: Mutex::default(),
        answering: Mutex::default(),
    });
    let answer = Arc::new(answer);
    for read in input.lines() {
        let read = read?;
        if read.trim().is_empty() {
            continue;
        }
        let message = serde_json::from_str(&read)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        match message {
            Message::Request(request) => {
                let cancelled = Arc::new(AtomicBool::new(false));
                lock(&line.answering).insert(request.id, cancelled.clone());
                let (line, answer) = (line.clone(), answer.clone());
                std::thread::spawn(move || {
                    let id = request.id;
                    let asked = Asked {
                        id,
                        cancelled,
                        line,
                    };
                    let said = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        answer(&request, &asked)
                    }));
                    let said = said.unwrap_or_else(|_| Err("it broke off".to_owned()));
                    lock(&asked.line.answering).remove(&id);
                    // a host that is gone hears nothing
                    let _ = asked.line.say(&match said {
                        Ok(result) => Message::Success { id, result },
                        Err(error) => Message::Failure {
                            id,
                            error,
                            code: None,
                        },
                    });
                });
            }
            Message::Success { id, result } => tell(&line, id, Ok(result)),
            Message::Failure { id, error, code } => {
                tell(&line, id, Err(CallError { error, code }));
            }
            Message::Cancel { cancel } => {
                if let Some(cancelled) = lock(&line.answering).get(&cancel) {
                    cancelled.store(true, Ordering::Relaxed);
                }
            }
        }
    }
    // what is still being worked on hears that it is for nobody
    for cancelled in lock(&line.answering).values() {
        cancelled.store(true, Ordering::Relaxed);
    }
    lock(&line.waiting).clear();
    Ok(())
}

fn tell(line: &Line, id: u64, answer: Told) {
    if let Some(waits) = lock(&line.waiting).remove(&id) {
        let _ = waits.send(answer);
    }
}
