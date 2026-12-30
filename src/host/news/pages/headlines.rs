//! The news already published by an open reader, including its last showing while asleep.
//! Build the index on its worker. Chart windows never open an archive, ask for a feed,
//! or keep a sleeping page's lists, positions, articles or provider directory alive.
use super::*;
use local_charts_market_core::{DataSource, market::ibkr_listing};
use std::sync::Weak;

const PER_MARKET: usize = 5;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Market {
    Contract(i32),
    Us(Arc<str>),
}

enum Access {
    Offline,
    Login(Option<u64>),
}

pub(super) struct Headlines {
    by_market: BTreeMap<Market, Briefs>,
    access: Access,
    feed: Weak<dyn Public>,
    keys: u64,
}

impl Headlines {
    pub(super) fn from_page(
        id: Id,
        snap: &Snapshot,
        login: Option<u64>,
        feed: &Arc<dyn Public>,
        keys: u64,
    ) -> Option<Self> {
        // The News worker alone may resolve a US share to a contract number.
        // Do not associate two markets just because their displayed tickers match.
        let mut aliases = BTreeMap::new();
        let mut issuers = BTreeMap::new();
        for listing in snap.context.listings() {
            if let Some(us) = &listing.us_ticker {
                if listing.conid > 0 {
                    aliases.insert(listing.conid, us.clone());
                }
                if let Some(cik) = listing.cik {
                    issuers.insert(cik, us.clone());
                }
            }
        }
        let mut index = BTreeMap::<Market, Vec<Arc<Brief>>>::new();
        let wants = snap.wants();
        for row in snap.page.rows.iter().take(MAX_HEADLINES) {
            if row.topics.is_empty() || !wants.sources().any(|s| s == &row.key.source) {
                continue;
            }
            let brief = Arc::new(Brief {
                target: StoryTarget {
                    page: id,
                    audience: snap.audience.clone(),
                    key: row.key.clone(),
                },
                title: row.title.clone(),
                published: row.cursor.published,
            });
            let mut add = |market| {
                let items = index.entry(market).or_default();
                if items.len() < PER_MARKET && !items.iter().any(|item| item.target.key == row.key)
                {
                    items.push(brief.clone());
                }
            };
            for topic in row.topics.iter() {
                match topic {
                    Topic::Us(name) => add(Market::Us(name.to_ascii_uppercase().into())),
                    Topic::Contract(number, _) => {
                        add(Market::Contract(*number));
                        if let Some(us) = aliases.get(number) {
                            add(Market::Us(us.clone()));
                        }
                    }
                    Topic::Cik(cik) => {
                        if let Some(us) = issuers.get(cik) {
                            add(Market::Us(us.clone()));
                        }
                    }
                }
            }
        }
        // The whole archive belongs to this login, including read marks on
        // public, untagged and off-page stories.
        let access = if matches!(snap.state, State::Ready | State::ReadOnly(_)) {
            Access::Login(login)
        } else {
            Access::Offline
        };
        (!snap.page.rows.is_empty() || snap.reader.is_some()).then(|| Self {
            by_market: index.into_iter().map(|(k, v)| (k, v.into())).collect(),
            access,
            feed: Arc::downgrade(feed),
            keys,
        })
    }

    pub(super) fn valid(&self, wire: &dyn Wire) -> bool {
        let valid = match self.access {
            // The last archive can be read offline, never under another login.
            Access::Offline => wire.generation().is_none(),
            Access::Login(login) => login.is_some() && wire.generation() == login,
        };
        valid
            && self
                .feed
                .upgrade()
                .is_some_and(|feed| feed.revision() == self.keys)
    }
}

impl NewsHost {
    /// A cached or superseded snapshot may still be readable, but must not be joined
    /// to prices after a login or public-feed key change.
    pub(crate) fn allows_reactions(&self, id: Id, snapshot: &Arc<Snapshot>) -> bool {
        let pages = lock(&self.0.board.pages);
        pages.get(&id).is_some_and(|slot| {
            slot.epoch != 0
                && slot
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| Arc::ptr_eq(s, snapshot))
                && slot
                    .headlines
                    .as_ref()
                    .is_some_and(|h| h.valid(self.0.setup.wire.as_ref()))
        })
    }

    /// Latest first. Re-use the same small slice for every frame and every window.
    pub(crate) fn headlines(&self, instrument: &InstrumentId) -> Option<Briefs> {
        let pages = lock(&self.0.board.pages);
        if pages.is_empty() {
            return None;
        }
        let market = if instrument.source == DataSource::Ibkr
            && let Some(listing) = ibkr_listing::parse(&instrument.symbol)
        {
            Market::Contract(listing.con_id)
        } else {
            Market::Us(
                crate::host::fundamentals::security(instrument)?
                    .as_str()
                    .into(),
            )
        };
        pages
            .values()
            .filter_map(|slot| slot.headlines.as_ref())
            .filter_map(|index| {
                let rows = index.by_market.get(&market)?;
                index.valid(self.0.setup.wire.as_ref()).then_some(rows)
            })
            .max_by_key(|rows| rows[0].published)
            .cloned()
    }
}
