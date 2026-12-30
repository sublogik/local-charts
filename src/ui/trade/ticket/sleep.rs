//! Sleeping releases the chart, quote history, text layouts and all permissions.
//! Only a matching account, connection generation and real contract get edits back.
use super::*;

pub struct Kept {
    mode: Mode,
    visibility: Visibility,
    quick: quick::Options,
    pinned: bool,
    scroll: f32,
    as_of: Time,
    rows: Option<Box<Frozen>>,
}

pub(super) struct Frozen {
    pub as_of: Time,
    pub contract: Contract,
    pub identity: Identity,
    pub quote: Quote,
    pub position: Position,
    pub orders: Vec<Working>,
    draft: Draft,
    route: Option<Text>,
    quantity: String,
    dollars: bool,
}

impl Frozen {
    pub fn matches(&self, s: &Snapshot) -> bool {
        self.identity == s.book.identity
            && self.contract == s.market.contract
            && s.book.conid == self.contract.conid
    }

    fn bytes(&self) -> usize {
        let text = |v: &str| v.len() + 2 * size_of::<usize>();
        let account = &self.identity.account;
        let c = &self.contract;
        let mut n = size_of::<Self>()
            + self.quantity.capacity()
            + self.draft.amount.capacity()
            + self.orders.capacity() * size_of::<Working>()
            + [
                &*account.name,
                &account.code,
                &account.currency,
                &self.identity.endpoint,
                &c.symbol,
                &c.exchange,
                &c.currency,
            ]
            .into_iter()
            .map(text)
            .sum::<usize>();
        for key in [&self.route, &c.expiry] {
            n += key.as_deref().map_or(0, text);
        }
        for l in [&self.quote.ask, &self.quote.bid].into_iter().flatten() {
            n += text(&l.venue);
        }
        let fields = |f: &Fields| {
            f.trigger.capacity() + f.limit.capacity() + f.trail.capacity() + f.offset.capacity()
        };
        n += fields(&self.draft.fields);
        for v in [&self.draft.stops, &self.draft.targets] {
            n += v.capacity() * size_of::<Step>();
            for row in v {
                n += fields(&row.fields) + row.amount.capacity();
            }
        }
        for row in &self.orders {
            n += text(&row.route) + row.group.as_deref().map_or(0, text);
        }
        n
    }
}

impl Kept {
    /// Conservative against other sleeping tabs, including the shared strings.
    pub fn bytes(&self) -> usize {
        size_of::<Self>() + self.rows.as_deref().map_or(0, Frozen::bytes)
    }
}

impl Ticket {
    pub fn sleep(mut self, s: &Snapshot) -> super::Kept {
        let mut kept = Kept {
            mode: self.mode,
            visibility: self.visibility,
            quick: self.quick.options,
            pinned: self.pinned,
            scroll: self.scroll,
            as_of: s.now,
            rows: None,
        };
        if s.privacy || s.state == State::Off {
            return kept;
        }
        if self.identity.is_none() {
            kept.rows = self.kept.take().filter(|k| k.matches(s));
            return kept;
        }
        if self.identity.as_ref() != Some(&s.book.identity)
            || self
                .contract
                .as_ref()
                .is_none_or(|m| m.contract != s.market.contract)
            || s.book.conid != s.market.contract.conid
        {
            return kept;
        }
        let orders = if self.mode == Mode::Open {
            self.rows.visible().take(100).cloned().collect()
        } else {
            vec![]
        };
        let route = self
            .contract
            .as_ref()
            .and_then(|m| m.routes.get(self.draft.route))
            .map(|r| r.name.clone());
        kept.rows = Some(Box::new(Frozen {
            as_of: s.now,
            contract: s.market.contract.clone(),
            identity: s.book.identity.clone(),
            quote: (*s.quote).clone(),
            position: s.book.position.clone(),
            orders,
            draft: self.draft,
            route,
            quantity: self.quick.quantity,
            dollars: self.quick.dollars,
        }));
        if kept.bytes() > 256 * 1024 {
            kept.rows = None;
        }
        kept
    }

    pub fn wake(k: Kept) -> Self {
        Self {
            mode: k.mode,
            initialized: true,
            pinned: k.pinned,
            visibility: k.visibility,
            quick: quick::Quick::with(k.quick),
            scroll: k.scroll,
            restore_scroll: true,
            preview_after: Some(k.as_of),
            kept: k.rows,
            ..Default::default()
        }
    }

    pub(super) fn restore(&mut self, s: &Snapshot) {
        let Some(k) = &mut self.kept else {
            return;
        };
        if !k.matches(s) || s.privacy {
            self.kept = None;
            self.scroll = 0.;
            return;
        }
        self.draft = std::mem::take(&mut k.draft);
        if let Some(route) = &k.route {
            self.draft.route = route_index(s, route);
        }
        self.quick.quantity = std::mem::take(&mut k.quantity);
        self.quick.dollars = k.dollars;
    }

    pub(super) fn fresh_preview(&self, p: &Preview) -> bool {
        self.preview_after.is_none_or(|at| p.requested > at)
    }
}

pub(super) fn route_index(s: &Snapshot, route: &str) -> usize {
    s.market
        .routes
        .iter()
        .position(|r| r.name.as_ref() == route)
        .unwrap_or(usize::MAX)
}
