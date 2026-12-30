//! The quote book shows the last price. Alerts need every change, including
//! two changes between paints. Only the current lease owner subscribes.

use crate::model::watchlist::quote::WatchlistQuote;
use crate::service::notify::Notify;
use local_charts_market_core::lock::{read, write};
use std::collections::HashSet;
use std::sync::{RwLock, mpsc};

pub(crate) type Update = (String, WatchlistQuote, bool);

struct Reader {
    watched: HashSet<String>,
    sender: mpsc::Sender<Update>,
    wake: Notify,
}

#[derive(Default)]
pub(crate) struct Inbox(RwLock<Option<Reader>>);

impl Inbox {
    pub(crate) fn active(&self) -> bool {
        read(&self.0)
            .as_ref()
            .is_some_and(|r| !r.watched.is_empty())
    }

    pub(crate) fn stop(&self) {
        *write(&self.0) = None;
    }

    pub(crate) fn listen(&self, keys: HashSet<String>, wake: Notify) -> mpsc::Receiver<Update> {
        let (sender, receiver) = mpsc::channel();
        *write(&self.0) = Some(Reader {
            watched: keys,
            sender,
            wake,
        });
        receiver
    }

    pub(crate) fn update(&self, keys: HashSet<String>) {
        if let Some(reader) = write(&self.0).as_mut() {
            reader.watched = keys;
        }
    }

    pub(crate) fn send(&self, key: &str, quote: &WatchlistQuote) {
        self.forward(key, quote, true);
    }

    pub(crate) fn snapshot(&self, key: &str, quote: &WatchlistQuote) {
        self.forward(key, quote, false);
    }

    fn forward(&self, key: &str, quote: &WatchlistQuote, streamed: bool) {
        let reader = read(&self.0);
        if let Some(reader) = reader.as_ref()
            && reader.watched.contains(key)
            && reader
                .sender
                .send((key.to_owned(), quote.clone(), streamed))
                .is_ok()
        {
            reader.wake.notify();
        }
    }
}
