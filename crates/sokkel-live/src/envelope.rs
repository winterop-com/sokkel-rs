//! The wire format: each message as a JSON envelope with its topic, its
//! number on the topic, its kind and its payload.

use std::fmt::Display;

use serde::{Deserialize, Serialize};

use crate::hub::Delivery;

/// A message on its way to one client. Either it was published on a topic
/// that the client reads, or it is sent to this client alone. Messages of
/// the second sort are part of what is current when the client connects,
/// or an answer to something that it sent.
///
/// ```
/// use sokkel_live::{Delivery, Outgoing};
///
/// let published = Delivery { topic: "room", seq: 3, message: "hi" };
/// let out = Outgoing::Published(&published);
/// assert_eq!((out.topic(), out.seq(), *out.message()), (Some(&"room"), Some(3), "hi"));
/// let direct = Outgoing::<&str, &str>::Direct(&"welcome");
/// assert_eq!((direct.topic(), direct.seq()), (None, None));
/// ```
#[derive(Debug)]
pub enum Outgoing<'a, T, M> {
    /// Published on a topic that the client reads.
    Published(&'a Delivery<T, M>),
    /// Sent to this client alone.
    Direct(&'a M),
}

impl<T, M> Clone for Outgoing<'_, T, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, M> Copy for Outgoing<'_, T, M> {}

impl<'a, T, M> Outgoing<'a, T, M> {
    /// The message, wherever it comes from.
    ///
    /// ```
    /// let out = sokkel_live::Outgoing::<u8, u32>::Direct(&5);
    /// assert_eq!(*out.message(), 5);
    /// ```
    pub fn message(&self) -> &'a M {
        match self {
            Outgoing::Published(d) => &d.message,
            Outgoing::Direct(m) => m,
        }
    }

    /// The topic that it was published on. None when it was sent to this
    /// client alone.
    ///
    /// ```
    /// let d = sokkel_live::Delivery { topic: 1u8, seq: 1, message: () };
    /// assert_eq!(sokkel_live::Outgoing::Published(&d).topic(), Some(&1));
    /// ```
    pub fn topic(&self) -> Option<&'a T> {
        match self {
            Outgoing::Published(d) => Some(&d.topic),
            Outgoing::Direct(_) => None,
        }
    }

    /// Its number on its topic ([`Delivery::seq`]). None when it was sent
    /// to this client alone.
    ///
    /// ```
    /// let d = sokkel_live::Delivery { topic: 1u8, seq: 9, message: () };
    /// assert_eq!(sokkel_live::Outgoing::Published(&d).seq(), Some(9));
    /// ```
    pub fn seq(&self) -> Option<u64> {
        match self {
            Outgoing::Published(d) => Some(d.seq),
            Outgoing::Direct(_) => None,
        }
    }
}

impl<'a, T: Display, M: Serialize> Outgoing<'a, T, M> {
    /// The message in its [`Envelope`], the topic written with `Display`.
    ///
    /// ```
    /// use sokkel_live::{Delivery, Outgoing};
    ///
    /// let d = Delivery { topic: 7u32, seq: 2, message: () };
    /// let envelope = Outgoing::Published(&d).envelope();
    /// assert_eq!((envelope.topic.as_deref(), envelope.seq), (Some("7"), Some(2)));
    /// ```
    pub fn envelope(&self) -> Envelope<&'a M> {
        Envelope {
            topic: self.topic().map(ToString::to_string),
            seq: self.seq(),
            message: self.message(),
        }
    }

    /// The message's envelope as JSON text, ready for a WebSocket text
    /// frame. It fails only when the message is not written as a JSON
    /// object, or cannot be written as JSON. An example is a map whose
    /// keys are not strings.
    ///
    /// ```
    /// use serde::Serialize;
    /// use sokkel_live::{Delivery, Outgoing};
    ///
    /// #[derive(Serialize)]
    /// #[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
    /// enum Ticker {
    ///     Price { cents: u64 },
    /// }
    ///
    /// let d = Delivery { topic: "ACME", seq: 41, message: Ticker::Price { cents: 1250 } };
    /// assert_eq!(
    ///     Outgoing::Published(&d).to_json()?,
    ///     r#"{"topic":"ACME","seq":41,"kind":"price","payload":{"cents":1250}}"#,
    /// );
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(&self.envelope())
    }
}

/// One message as it goes over the wire: a JSON object. It has:
///
/// - `topic`: the topic that it was published on, as a string. It is
///   `null` when the message was sent to this client alone.
/// - `seq`: its number on that topic ([`Delivery::seq`]), or `null` with
///   no topic.
/// - `kind` and `payload`: the message itself.
///
/// ```json
/// {"topic":"room:lobby","seq":12,"kind":"said","payload":{"by":"ada","text":"hello"}}
/// {"topic":null,"seq":null,"kind":"welcome","payload":{"name":"ada"}}
/// ```
///
/// The message's own type writes `kind` and `payload`. An enum with
/// `#[serde(tag = "kind", content = "payload")]` does this, and each
/// variant is a kind. The envelope adds `topic` and `seq` beside them
/// (`#[serde(flatten)]`). Thus the same type reads back:
///
/// ```
/// use serde::{Deserialize, Serialize};
/// use sokkel_live::Envelope;
///
/// #[derive(Debug, PartialEq, Serialize, Deserialize)]
/// #[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
/// enum Chat {
///     Said { by: String, text: String },
///     Left { who: String },
/// }
///
/// let text = r#"{"topic":"room:lobby","seq":12,"kind":"said","payload":{"by":"ada","text":"hello"}}"#;
/// let read: Envelope<Chat> = serde_json::from_str(text)?;
/// assert_eq!(read.topic.as_deref(), Some("room:lobby"));
/// assert_eq!(read.seq, Some(12));
/// assert_eq!(read.message, Chat::Said { by: "ada".into(), text: "hello".into() });
/// assert_eq!(serde_json::to_string(&read)?, text);
/// # Ok::<(), serde_json::Error>(())
/// ```
///
/// What a client sends is the same object without `topic` and `seq`
/// (`{"kind": ..., "payload": ...}`). The application reads it with its
/// own type. The crate does not require this format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<M> {
    /// The topic that the message was published on. None when it was sent
    /// to this client alone.
    pub topic: Option<String>,
    /// Its number on the topic. None with no topic.
    pub seq: Option<u64>,
    /// The message, which writes `kind` and `payload`.
    #[serde(flatten)]
    pub message: M,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
    enum Event {
        Moved { x: i32 },
        Stopped,
    }

    #[test]
    fn a_direct_message_has_null_topic_and_seq() {
        let out = Outgoing::<&str, Event>::Direct(&Event::Stopped);
        assert_eq!(
            out.to_json().unwrap(),
            r#"{"topic":null,"seq":null,"kind":"stopped"}"#
        );
    }

    #[test]
    fn round_trips() {
        let d = Delivery {
            topic: "t",
            seq: 1,
            message: Event::Moved { x: -3 },
        };
        let text = Outgoing::Published(&d).to_json().unwrap();
        let back: Envelope<Event> = serde_json::from_str(&text).unwrap();
        assert_eq!(back.message, Event::Moved { x: -3 });
        assert_eq!((back.topic.as_deref(), back.seq), (Some("t"), Some(1)));
    }
}
