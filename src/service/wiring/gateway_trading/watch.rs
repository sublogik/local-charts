//! A stream of figures that is opened when it is first wanted and opened again after a failure. A
//! missing figure is no reason to drop the connection: the page shows it as missing.

use super::door::{Feed, Heard, Stream};
use std::time::{Duration, Instant};

const AGAIN_AFTER: Duration = Duration::from_secs(60);

pub(super) struct Watched<T> {
    // A failed subscription stops supplying rows immediately. Keep its handle
    // until the session has room for the message that dropping it sends.
    feed: Option<Box<dyn Feed<T>>>,
    retry_at: Option<Instant>,
}

impl<T> Default for Watched<T> {
    fn default() -> Self {
        Self {
            feed: None,
            retry_at: None,
        }
    }
}

impl<T> Watched<T> {
    /// Whether it is time to open it, the first time or again.
    pub(super) fn wants_opening(&self, now: Instant) -> bool {
        self.feed.is_none() && self.retry_at.is_none_or(|until| until <= now)
    }

    pub(super) fn is_open(&self) -> bool {
        self.feed.is_some() && self.retry_at.is_none()
    }

    /// Releases at most one failed subscription on the session's paced path.
    pub(super) fn release_ended(&mut self) -> bool {
        self.retry_at.is_some() && self.feed.take().is_some()
    }

    pub(super) fn open(&mut self, now: Instant, stream: Stream<T>) {
        self.feed = stream.ok();
        self.retry_at = self.feed.is_none().then_some(now + AGAIN_AFTER);
    }

    pub(super) fn hear(&mut self, now: Instant, mut row: impl FnMut(T)) {
        if self.retry_at.is_some() {
            return;
        }
        let Some(feed) = &mut self.feed else { return };
        loop {
            match feed.hear() {
                Heard::Row(heard) => row(heard),
                Heard::Quiet => return,
                Heard::End | Heard::Failed(_) => {
                    self.retry_at = Some(now + AGAIN_AFTER);
                    return;
                }
            }
        }
    }
}
