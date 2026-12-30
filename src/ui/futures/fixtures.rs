//! Synthetic, account-free inputs shared by behaviour and picture tests.
use super::*;
use crate::model::futures::*;
use jiff::{Timestamp, ToSpan, civil::date, tz::TimeZone};
use std::sync::Arc;

pub(super) fn ms(s: &str) -> i64 {
    s.parse::<Timestamp>().unwrap().as_millisecond()
}

pub(super) fn now() -> i64 {
    ms("2027-03-15T15:10:42Z")
}

pub(super) fn account() -> Account {
    Account {
        key: 5,
        generation: 7,
        paper: true,
    }
}

pub(super) fn es() -> Root {
    Root::parse("ES").unwrap()
}

pub(super) fn chain(root: Root, n: usize, start: i32, front: i32) -> Arc<Chain> {
    let hours = Hours::new(
        TimeZone::get("America/Chicago").unwrap(),
        (0..5)
            .map(|i| {
                let start_ms = ms("2027-03-14T22:00Z") + i * 86_400_000;
                Session {
                    start_ms,
                    end_ms: start_ms + 23 * 3_600_000,
                }
            })
            .collect(),
    );
    let months = (0..n)
        .map(|i| {
            let delivery = date(2027, 3, 1)
                .checked_add((3 * i as i64).months())
                .unwrap();
            let code = ["H", "M", "U", "Z"][i % 4];
            let end = delivery
                .nth_weekday_of_month(3, jiff::civil::Weekday::Friday)
                .unwrap();
            Arc::new(Contract {
                root: root.clone(),
                con_id: start + i as i32,
                local_symbol: format!("{}{code}{}", root.symbol(), delivery.year() % 10).into(),
                delivery,
                last_trade: Some(end),
                expiration: Some(end),
                first_notice: None,
                stops_ms: None,
                terms: Terms::new(Some(50.0), 0.25, 1),
                hours: hours.clone(),
                listing: Some(root.exchange().into()),
            })
        })
        .collect();
    Arc::new(Chain::new(
        root,
        1,
        now() - 85_000,
        false,
        months,
        Some(front),
    ))
}

pub(super) fn quote(i: usize) -> Sample<Quote> {
    let last = [
        6042.25, 6088.0, 6106.50, 6132.25, 6154.0, 6168.50, 6188.25, 6201.0,
    ][i % 8];
    let amount = [24.25, 20.0, -8.75, 16.5, 15.75, 0.0, -44.25, 8.25][i % 8];
    let time = now() - if i < 4 { 1000 } else { 95_000 };
    let points = (0..32)
        .map(|n| {
            let j = f64::from(n);
            let wave = (j * 0.85 + i as f64).sin() * 2.0 + (j * 0.37).cos() * 2.0;
            Sample::new(
                last - amount * (31.0 - j) / 31.0 + wave,
                time - (31 - i64::from(n)) * 1000,
            )
        })
        .collect();
    Sample::new(
        Quote {
            feed: Feed::Live,
            last: Some(Sample::new(last, time)),
            trade_time_known: true,
            bid: Some(Sample::new(last - 0.25, time)),
            ask: Some(Sample::new(last + 0.25, time)),
            volume: Some(Sample::new(
                [1_214_792, 94_222, 11_930, 5_612, 1_275, 415, 79, 18][i % 8],
                time,
            )),
            open_interest: Some(Sample::new(
                [2_111_144, 310_543, 76_821, 56_991, 18_214, 5_465, 237, 110][i % 8],
                time,
            )),
            reference: Some(Sample::new(
                (date(2027, 3, 15), Reference::Settlement(last - amount)),
                now() - 3_600_000,
            )),
            trend: Trend::new(points),
        },
        time,
    )
}

pub(super) fn book(n: usize) -> Book {
    let mut book = Book {
        generation: 1,
        ..Book::default()
    };
    book.chains.insert(es(), chain(es(), n, 10, 10));
    for i in 0..n.min(30) {
        let id = 10 + i as i32;
        book.quotes.insert(id, Arc::new(quote(i)));
        book.permissions.insert(
            id,
            Sample::new(
                Permission {
                    account: account(),
                    listing: "CME".into(),
                    verdict: Ok(()),
                },
                now() - 5000,
            ),
        );
    }
    book.watchlist.insert(10);
    book
}

pub(super) fn duplicate_delivery(b: &mut Book) {
    let mut months = b.chains[&es()].months().to_vec();
    let mut second = months[1].as_ref().clone();
    second.con_id = 121_177_356;
    second.local_symbol = "ES.M7".into();
    months.push(Arc::new(second));
    b.chains.insert(
        es(),
        Arc::new(Chain::new(es(), 1, now() - 85_000, false, months, Some(10))),
    );
}

pub(super) fn montreal() -> (Root, Book) {
    let root = Root::parse("CGB CDE CAD").unwrap();
    let mut b = book(6);
    let mut months = chain(root.clone(), 6, 10, 10).months().to_vec();
    for (i, m) in months.iter_mut().enumerate() {
        let m = Arc::make_mut(m);
        m.terms = Terms::new(Some(1000.0), 0.01, 1);
        let id = m.con_id;
        let permission = &mut b.permissions.get_mut(&id).unwrap().value;
        permission.listing = "CDE".into();
        permission.verdict = Err(Reason::CanadianListing);
        let q = &mut Arc::make_mut(b.quotes.get_mut(&id).unwrap()).value;
        let level = 116.32 + i as f64 * 0.04;
        q.last.as_mut().unwrap().value = level;
        q.bid.as_mut().unwrap().value = level - 0.01;
        q.ask.as_mut().unwrap().value = level + 0.01;
        q.reference.as_mut().unwrap().value.1 = Reference::PreviousClose(level - 0.04);
    }
    b.chains.clear();
    b.chains.insert(
        root.clone(),
        Arc::new(Chain::new(
            root.clone(),
            1,
            now() - 85_000,
            false,
            months,
            Some(10),
        )),
    );
    (root, b)
}

pub(super) fn margin(book: &mut Book) {
    book.margins.insert(
        MarginKey {
            generation: 1,
            account: account(),
            con_id: 10,
            day: date(2027, 3, 15),
        },
        Sample::new(
            Margin::Reported {
                initial: 12650.0,
                maintenance: 11500.0,
                currency: "USD".into(),
            },
            now() - 2_000,
        ),
    );
}

pub(super) fn snapshot(book: &Book) -> Snapshot<'_> {
    Snapshot {
        revision: 8,
        generation: 1,
        now_ms: now(),
        confirmed_ms: Some(now() - 1_000),
        state: State::Ready,
        account: Some(account()),
        zone: TimeZone::UTC,
        private: false,
        focused: true,
        book,
    }
}

pub(super) fn with_expired(book: &mut Book) -> crate::model::futures::HistoryKey {
    let c = book.chains[&es()].clone();
    let mut front = (*c.months()[0]).clone();
    front.con_id = 9;
    front.local_symbol = "ESZ6".into();
    front.delivery = date(2026, 12, 1);
    front.last_trade = Some(date(2026, 12, 18));
    front.expiration = front.last_trade;
    front.stops_ms = Some(ms("2026-12-18T14:30Z"));
    let key = HistoryKey::for_month(&front, c.generation, now()).unwrap();
    let mut months = c.months().to_vec();
    months.push(Arc::new(front));
    book.chains.insert(
        es(),
        Arc::new(Chain::new(es(), 1, c.at_ms, true, months, Some(10))),
    );
    key
}

pub(super) fn history(key: HistoryKey) -> Arc<History> {
    let days = [5936.0, 5931.25, 5925.75, 5946.0, 5963.25, 5960.5, 5972.75]
        .into_iter()
        .enumerate()
        .map(|(i, close)| DailyClose {
            day: key
                .through
                .checked_sub([8_i64, 7, 4, 3, 2, 1, 0][i].days())
                .unwrap(),
            close,
            volume: Some(823_110),
        })
        .collect();
    Arc::new(History::new(key, now() - 200, days))
}
