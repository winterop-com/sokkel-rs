//! What the other relays on a channel watch, as this relay has heard it; the
//! frames lately not sent for want of a watcher; and the topics of frames
//! lost, owed to the others as a notice.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// How long a frame not sent, for want of a watcher, is held: a relay that
/// comes to watch its topic within this gets it, so a subscriber's first
/// moments, before the other relays have heard it watches, lose nothing.
pub(super) const HOLD: Duration = Duration::from_secs(2);

/// The most frames held, the oldest dropped first.
pub(super) const HOLD_MOST: usize = 8192;

/// The most topics a notice of lost frames names; more, and it names none,
/// so every subscriber of every other process is told.
pub(super) const LOST_TOPICS: usize = 64;

/// The other relays' topics, and the frames held.
#[derive(Default)]
pub(super) struct Interest {
    /// For each topic (as JSON), the other relays that watch it.
    watched: HashMap<String, HashSet<u64>>,
    /// Frames not sent for want of a watcher, oldest first: when, the
    /// topic, the frame.
    held: VecDeque<(Instant, String, String)>,
}

impl Interest {
    /// Whether another relay watches `topic`.
    pub(super) fn wanted(&self, topic: &str) -> bool {
        self.watched.get(topic).is_some_and(|by| !by.is_empty())
    }

    /// Hold a frame no other relay wants yet, dropping what is too old.
    pub(super) fn hold(&mut self, topic: String, frame: String, now: Instant) {
        self.expire(now);
        if self.held.len() >= HOLD_MOST {
            self.held.pop_front();
        }
        self.held.push_back((now, topic, frame));
    }

    /// Drop the frames held longer than [`HOLD`].
    fn expire(&mut self, now: Instant) {
        while self
            .held
            .front()
            .is_some_and(|(at, ..)| now.duration_since(*at) > HOLD)
        {
            self.held.pop_front();
        }
    }

    /// `relay` watches `topic`: the frames held for it, oldest first, to
    /// send now.
    pub(super) fn watch(&mut self, relay: u64, topic: &str, now: Instant) -> Vec<(String, String)> {
        self.expire(now);
        self.watched
            .entry(topic.to_owned())
            .or_default()
            .insert(relay);
        self.release(|t| t == topic)
    }

    /// `relay` no longer watches `topic`.
    pub(super) fn unwatch(&mut self, relay: u64, topic: &str) {
        if let Some(by) = self.watched.get_mut(topic) {
            by.remove(&relay);
            if by.is_empty() {
                self.watched.remove(topic);
            }
        }
    }

    /// `relay` is gone: it watches nothing.
    pub(super) fn forget(&mut self, relay: u64) {
        self.watched.retain(|_, by| {
            by.remove(&relay);
            !by.is_empty()
        });
    }

    /// Everything the other relays watch, read afresh: the frames held for
    /// the topics now watched, oldest first, to send now.
    pub(super) fn replace(
        &mut self,
        rows: Vec<(u64, String)>,
        now: Instant,
    ) -> Vec<(String, String)> {
        self.expire(now);
        self.watched.clear();
        for (relay, topic) in rows {
            self.watched.entry(topic).or_default().insert(relay);
        }
        let watched = std::mem::take(&mut self.watched);
        let released = self.release(|t| watched.contains_key(t));
        self.watched = watched;
        released
    }

    /// Take the held frames whose topic `which` picks, oldest first.
    fn release(&mut self, which: impl Fn(&str) -> bool) -> Vec<(String, String)> {
        let mut released = Vec::new();
        self.held.retain_mut(|(_, topic, frame)| {
            if which(topic) {
                released.push((std::mem::take(topic), std::mem::take(frame)));
                false
            } else {
                true
            }
        });
        released
    }
}

/// Frames this relay lost since it last told the others: their topics, or
/// all when there were too many or one's topic was not known.
#[derive(Default)]
pub(super) struct Lost {
    /// How many frames, for the log.
    pub(super) frames: u64,
    topics: HashSet<String>,
    all: bool,
}

impl Lost {
    /// A frame on `topic` (as JSON) was lost; an empty topic is one not
    /// known.
    pub(super) fn add(&mut self, topic: &str) {
        self.frames += 1;
        if self.all {
            return;
        }
        if topic.is_empty() || self.topics.len() >= LOST_TOPICS && !self.topics.contains(topic) {
            self.all = true;
            self.topics.clear();
        } else {
            self.topics.insert(topic.to_owned());
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.frames == 0
    }

    /// The notice's payload for `relay`: `!` and its number, then `:` and
    /// the topics as a JSON array, unless every topic is meant.
    pub(super) fn notice(&self, relay: u64) -> String {
        if self.all {
            return format!("!{relay}");
        }
        let topics: Vec<serde_json::Value> = self
            .topics
            .iter()
            .filter_map(|t| serde_json::from_str(t).ok())
            .collect();
        let named = serde_json::to_string(&topics).unwrap_or_default();
        // A payload must stay under 8000 bytes: past that, every topic.
        if named.is_empty() || named.len() > 7000 || topics.len() < self.topics.len() {
            format!("!{relay}")
        } else {
            format!("!{relay}:{named}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_frame_goes_to_the_first_relay_that_watches_its_topic() {
        let mut i = Interest::default();
        let now = Instant::now();
        assert!(!i.wanted("\"a\""));
        i.hold("\"a\"".into(), "1".into(), now);
        i.hold("\"b\"".into(), "2".into(), now);
        i.hold("\"a\"".into(), "3".into(), now);
        assert_eq!(
            i.watch(7, "\"a\"", now),
            [("\"a\"".into(), "1".into()), ("\"a\"".into(), "3".into())]
        );
        assert!(i.wanted("\"a\""));
        // Released once: another watcher of it finds none held.
        assert!(i.watch(8, "\"a\"", now).is_empty());
        i.unwatch(7, "\"a\"");
        assert!(i.wanted("\"a\""));
        i.forget(8);
        assert!(!i.wanted("\"a\""));
    }

    #[test]
    fn frames_older_than_the_hold_are_dropped() {
        let mut i = Interest::default();
        let then = Instant::now();
        let later = then + HOLD + Duration::from_millis(1);
        i.hold("\"a\"".into(), "old".into(), then);
        i.hold("\"a\"".into(), "new".into(), later);
        assert_eq!(i.watch(1, "\"a\"", later), [("\"a\"".into(), "new".into())]);
        // Old by the time a relay watches, though nothing was held after it.
        let mut j = Interest::default();
        j.hold("\"b\"".into(), "stale".into(), then);
        assert!(j.watch(1, "\"b\"", later).is_empty());
    }

    #[test]
    fn reading_the_watched_topics_afresh_releases_what_is_held_for_them() {
        let mut i = Interest::default();
        let now = Instant::now();
        i.watch(1, "\"gone\"", now);
        i.hold("\"a\"".into(), "1".into(), now);
        let released = i.replace(vec![(2, "\"a\"".into())], now);
        assert_eq!(released, [("\"a\"".into(), "1".into())]);
        assert!(i.wanted("\"a\""));
        assert!(!i.wanted("\"gone\""));
    }

    #[test]
    fn a_notice_names_its_topics_until_there_are_too_many() {
        let mut lost = Lost::default();
        assert!(lost.is_empty());
        lost.add("\"a\"");
        lost.add("\"a\"");
        assert_eq!(lost.notice(5), r#"!5:["a"]"#);
        for n in 0..LOST_TOPICS {
            lost.add(&format!("\"t{n}\""));
        }
        assert_eq!(lost.notice(5), "!5");
        assert_eq!(lost.frames, 2 + LOST_TOPICS as u64);

        let mut unknown = Lost::default();
        unknown.add("");
        assert_eq!(unknown.notice(5), "!5");
    }
}
