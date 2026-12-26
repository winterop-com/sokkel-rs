//! Why a plugin gave no answer.

use std::fmt;
use std::time::Duration;

/// Why a plugin gave no answer. It reads as a sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// There is no such plugin.
    Unknown(String),
    /// The plugin is there, but is not enabled.
    NotEnabled(String),
    /// The method is not declared, or is not something that this plugin does.
    Refused(String),
    /// Nobody waits for the answer any more.
    Cancelled,
    /// The answer took longer than the limit.
    TimedOut(Duration),
    /// Its program does not start.
    NotStarted(String),
    /// Its program ended, or the host ended it because of what it printed.
    Ended(String),
    /// The host cannot read what it printed as the answer.
    Unreadable(String),
    /// It answered that it could not do what was asked.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(id) => write!(f, "there is no plugin {id}"),
            Self::NotEnabled(id) => write!(f, "the plugin {id} is not enabled"),
            Self::Cancelled => f.write_str("it was cancelled"),
            Self::TimedOut(time) => write!(f, "no answer in {} seconds", time.as_secs_f32()),
            Self::NotStarted(why) => write!(f, "it does not start: {why}"),
            Self::Unreadable(why) => write!(f, "what it printed: {why}"),
            Self::Refused(why) | Self::Ended(why) | Self::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(feature = "host")]
impl Error {
    /// This as the answer to a plugin's request.
    pub(crate) fn failure(&self, id: u64) -> crate::message::Message {
        let code =
            matches!(self, Self::NotEnabled(_)).then(|| crate::message::NOT_ENABLED.to_owned());
        crate::message::Message::Failure {
            id,
            error: self.to_string(),
            code,
        }
    }
}
