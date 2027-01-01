//! For an app that has plugins.

mod find;
mod once;
mod process;
mod session;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde_json::Value;

pub use find::{Found, Origin, common_folder, in_folders, on_path};
pub use once::Answer;

use crate::error::Error;
use crate::manifest::{Manifest, Mode};
use crate::message::{Call, LINE_LIMIT};
use session::{Errand, Session, end_all};

/// The one method of a plugin that runs once. Its params are `{"words": "..."}`.
pub const ASK: &str = "ask";

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says that nobody waits for an answer any more. Its clones are the same one.
///
/// ```
/// let cancel = sokkel_plugins::Cancel::new();
/// let held_by_the_window = cancel.clone();
/// held_by_the_window.cancel();
/// assert!(cancel.is_cancelled());
/// ```
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A new one, which is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Says that nobody waits for the answer any more.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether it was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The limits of a plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// How long an answer can take. This includes the time of all that the plugin asks of others
    /// for it.
    pub time: Duration,
    /// The most bytes of one answer, and of one line in a session.
    pub bytes: usize,
    /// How many plugins may ask one another in a row, the first included.
    pub depth: usize,
}

impl Default for Limits {
    /// 10 seconds, 1 MB, and 4 in a row.
    fn default() -> Self {
        Self {
            time: Duration::from_secs(10),
            bytes: 1 << 20,
            depth: 4,
        }
    }
}

/// How an app runs its plugins.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// The limits of each plugin.
    pub limits: Limits,
    /// Variables that each plugin gets.
    pub env: Vec<(OsString, OsString)>,
    /// Variables of the app's own that no plugin gets, such as its tokens.
    pub withheld: Vec<OsString>,
    /// Folders added to the `PATH`. An app that was not started from a shell has a short one.
    pub path: Vec<PathBuf>,
    /// Whether all that a plugin writes to standard error also goes to the standard error of the
    /// app, and the line that ends a session because it is no message. It is for the author of a
    /// plugin, who otherwise sees only the last line, in the [`Error`].
    pub shows_errors: bool,
}

/// The plugins of an app: which there are, which are enabled, and how to ask them. Its clones are
/// the same plugins. When the last clone is dropped, the sessions end.
///
/// Nothing of a plugin runs before [`Plugins::enable`]. Every call blocks, so an app with a window
/// must ask on another thread. The drop of the last clone also blocks, for up to half a second,
/// while the sessions end.
///
/// ```
/// use sokkel_plugins::{Cancel, Plugins, Settings, in_folders};
///
/// let folder = tempfile::tempdir().unwrap();
/// let hello = folder.path().join("hello");
/// std::fs::create_dir(&hello).unwrap();
/// std::fs::write(
///     hello.join("plugin.json"),
///     r#"{"name": "Hello", "run": ["/bin/sh", "-c", "printf '{\"hello\": \"%s\"}' \"$1\"", "sh"]}"#,
/// )
/// .unwrap();
///
/// let plugins = Plugins::new(in_folders([folder.path()]), Settings::default());
/// assert!(plugins.ask("hello", "Ada", &Cancel::new()).is_err()); // not enabled
/// plugins.enable("hello").unwrap();
/// let answer = plugins.ask("hello", "Ada", &Cancel::new()).unwrap();
/// assert_eq!(answer.value["hello"], "Ada");
/// ```
#[derive(Clone)]
pub struct Plugins(Arc<Inner>);

struct Inner {
    found: Vec<Found>,
    settings: Settings,
    /// The manifests of those enabled.
    enabled: Mutex<HashMap<String, Manifest>>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let sessions: Vec<_> = lock(&self.sessions)
            .drain()
            .map(|(_, session)| session)
            .collect();
        end_all(&sessions);
    }
}

impl Plugins {
    /// The plugins that were found, none enabled. If two have the same id, the first counts.
    pub fn new(found: impl IntoIterator<Item = Found>, settings: Settings) -> Self {
        let mut ids = HashSet::new();
        let found = found
            .into_iter()
            .filter(|one| ids.insert(one.id.clone()))
            .collect();
        Self(Arc::new(Inner {
            found,
            settings,
            enabled: Mutex::default(),
            sessions: Mutex::default(),
        }))
    }

    /// All of them, enabled or not.
    pub fn found(&self) -> &[Found] {
        &self.0.found
    }

    /// Enables a plugin and gives its manifest. A plugin found on the `PATH` is now run with
    /// `manifest`, to ask for its manifest.
    pub fn enable(&self, id: &str) -> Result<Manifest, Error> {
        let found = self.0.found(id)?;
        let manifest = match &found.manifest {
            Some(manifest) => manifest.clone().map_err(Error::Refused)?,
            None => self.0.asked_for_manifest(found)?,
        };
        lock(&self.0.enabled).insert(id.to_owned(), manifest.clone());
        Ok(manifest)
    }

    /// Disables a plugin, and ends its session, which can take half a second. A program that runs
    /// once and has not finished continues. Its [`Cancel`] ends it.
    pub fn disable(&self, id: &str) {
        lock(&self.0.enabled).remove(id);
        let session = lock(&self.0.sessions).remove(id);
        end_all(session.as_slice());
    }

    /// Whether a plugin is enabled.
    pub fn is_enabled(&self, id: &str) -> bool {
        lock(&self.0.enabled).contains_key(id)
    }

    /// Runs a plugin once, for these words.
    pub fn ask(&self, id: &str, words: &str, cancel: &Cancel) -> Result<Answer, Error> {
        self.0.ask(id, words, &self.0.errand(cancel))
    }

    /// Runs a plugin once and gives the bytes that it printed, which can be plain text. Zero or more
    /// arguments go after those of its `run`. A program that failed is an error, as in
    /// [`Plugins::ask`].
    ///
    /// ```
    /// use sokkel_plugins::{Cancel, Plugins, Settings, in_folders};
    ///
    /// let folder = tempfile::tempdir().unwrap();
    /// let lines = folder.path().join("lines");
    /// std::fs::create_dir(&lines).unwrap();
    /// std::fs::write(
    ///     lines.join("plugin.json"),
    ///     r#"{"name": "Lines", "run": ["/usr/bin/printf", "%s\\n"]}"#,
    /// )
    /// .unwrap();
    ///
    /// let plugins = Plugins::new(in_folders([folder.path()]), Settings::default());
    /// plugins.enable("lines").unwrap();
    /// let printed = plugins.output("lines", &["one", "two"], &Cancel::new()).unwrap();
    /// assert_eq!(printed, b"one\ntwo\n");
    /// ```
    pub fn output(&self, id: &str, arguments: &[&str], cancel: &Cancel) -> Result<Vec<u8>, Error> {
        self.0.output(id, arguments, &self.0.errand(cancel))
    }

    /// Asks a plugin for something: a request in its session. If there is no session, this starts
    /// one. If a session has died, only this call starts it again. A plugin that runs once has only
    /// the method [`ASK`].
    pub fn call(
        &self,
        id: &str,
        method: &str,
        params: Value,
        cancel: &Cancel,
    ) -> Result<Value, Error> {
        Inner::call(&self.0, id, method, params, self.0.errand(cancel))
    }

    /// Ends the sessions that got no request for this long. An app must call it from time to time,
    /// and with zero when its window closes. It can take half a second.
    pub fn end_idle(&self, time: Duration) {
        let mut idle = Vec::new();
        lock(&self.0.sessions).retain(|_, session| {
            let ends = session.is_over() || session.is_idle(time);
            if ends {
                idle.push(session.clone());
            }
            !ends
        });
        end_all(&idle);
    }

    /// How many sessions are open.
    pub fn sessions(&self) -> usize {
        let sessions = lock(&self.0.sessions);
        sessions
            .values()
            .filter(|session| !session.is_over())
            .count()
    }
}

impl Inner {
    fn found(&self, id: &str) -> Result<&Found, Error> {
        let found = self.found.iter().find(|found| found.id == id);
        found.ok_or_else(|| Error::Unknown(id.to_owned()))
    }

    fn manifest(&self, id: &str) -> Result<Manifest, Error> {
        self.found(id)?;
        let manifest = lock(&self.enabled).get(id).cloned();
        manifest.ok_or_else(|| Error::NotEnabled(id.to_owned()))
    }

    fn errand(&self, cancel: &Cancel) -> Errand {
        Errand {
            chain: Vec::new(),
            until: Instant::now() + self.settings.limits.time,
            cancel: cancel.clone(),
        }
    }

    /// `run` as a command, in the plugin's folder where it has one.
    fn command(&self, found: &Found, run: &[String]) -> Result<Command, Error> {
        let (program, folder) = match &found.origin {
            // what it calls itself is not asked: it is the program that was found
            Origin::Program(program) => (program.clone(), None),
            Origin::Folder(folder) => {
                let named = run.first().map(String::as_str).unwrap_or_default();
                let program = match named.strip_prefix("./") {
                    Some(own) => folder.join(own),
                    None => named.into(),
                };
                (program, Some(folder))
            }
        };
        let path = std::env::var_os("PATH").unwrap_or_default();
        let folders = std::env::split_paths(&path).chain(self.settings.path.iter().cloned());
        let path =
            std::env::join_paths(folders).map_err(|error| Error::NotStarted(error.to_string()))?;
        let mut command = Command::new(program);
        command
            .args(run.iter().skip(1))
            .env("PATH", path)
            .env(LINE_LIMIT, self.settings.limits.bytes.to_string())
            .envs(self.settings.env.iter().map(|(name, value)| (name, value)));
        for name in &self.settings.withheld {
            command.env_remove(name);
        }
        if let Some(folder) = folder {
            command.current_dir(folder);
        }
        Ok(command)
    }

    fn asked_for_manifest(&self, found: &Found) -> Result<Manifest, Error> {
        let mut command = self.command(found, &[String::new(), "manifest".to_owned()])?;
        let errand = self.errand(&Cancel::new());
        let printed = once::output(&mut command, &self.settings, errand.until, &errand.cancel)?;
        let json = String::from_utf8_lossy(&printed);
        Manifest::parse(&json).map_err(|why| Error::Refused(format!("its manifest: {why}")))
    }

    fn ask(&self, id: &str, words: &str, errand: &Errand) -> Result<Answer, Error> {
        once::answer(&self.output(id, &[words], errand)?)
    }

    fn output(&self, id: &str, arguments: &[&str], errand: &Errand) -> Result<Vec<u8>, Error> {
        let manifest = self.manifest(id)?;
        if manifest.mode != Mode::Once {
            return Err(Error::Refused(format!(
                "the plugin {id} answers in a session"
            )));
        }
        let mut command = self.command(self.found(id)?, &manifest.run)?;
        command.args(arguments);
        once::output(&mut command, &self.settings, errand.until, &errand.cancel)
    }

    fn call(
        this: &Arc<Self>,
        id: &str,
        method: &str,
        params: Value,
        mut errand: Errand,
    ) -> Result<Value, Error> {
        let manifest = this.manifest(id)?;
        errand.chain.push(id.to_owned());
        if manifest.mode == Mode::Once {
            if method != ASK {
                return Err(Error::Refused(format!("the plugin {id} has only {ASK}")));
            }
            let words = params.get("words").and_then(Value::as_str);
            let words = words.ok_or_else(|| Error::Refused(format!("{ASK} takes words")))?;
            return this.ask(id, words, &errand).map(|answer| answer.value);
        }
        let session = Self::session(this, id, &manifest)?;
        session.call(method, params, errand)
    }

    /// The plugin's session, started where there is none.
    fn session(this: &Arc<Self>, id: &str, manifest: &Manifest) -> Result<Arc<Session>, Error> {
        let mut sessions = lock(&this.sessions);
        if let Some(session) = sessions.get(id).filter(|session| !session.is_over()) {
            return Ok(session.clone());
        }
        // `disable` takes the plugin from `enabled` before it locks `sessions`, which is held here:
        // either this sees that it is gone, or `disable` finds the session started below.
        if !lock(&this.enabled).contains_key(id) {
            return Err(Error::NotEnabled(id.to_owned()));
        }
        let mut command = this.command(this.found(id)?, &manifest.run)?;
        let (host, from): (Weak<Self>, _) = (Arc::downgrade(this), id.to_owned());
        let session = Session::start(&mut command, &this.settings, move |call, errand| {
            let host = host.upgrade().ok_or(Error::Cancelled)?;
            Self::pass(&host, &from, call, errand)
        })?;
        sessions.insert(id.to_owned(), session.clone());
        Ok(session)
    }

    /// What one plugin asks of another, where both have declared it.
    fn pass(this: &Arc<Self>, from: &str, call: Call, errand: Errand) -> Result<Value, Error> {
        let refused = |why: String| Err(Error::Refused(why));
        let to = call.plugin.as_str();
        let wants = format!("{to}.{}", call.method);
        if !this.manifest(from)?.calls.contains(&wants) {
            return refused(format!(
                "the plugin {from} does not declare that it calls {wants}"
            ));
        }
        let offers = this.manifest(to)?.offers;
        if !offers.iter().any(|one| one.name == call.method) {
            return refused(format!("the plugin {to} does not offer {}", call.method));
        }
        if errand.chain.iter().any(|one| one == to) {
            return refused(format!("the plugin {to} is asking already"));
        }
        if errand.chain.len() >= this.settings.limits.depth {
            let depth = this.settings.limits.depth;
            return refused(format!(
                "more than {depth} plugins would ask one another in a row"
            ));
        }
        Self::call(this, to, &call.method, call.params, errand)
    }
}
