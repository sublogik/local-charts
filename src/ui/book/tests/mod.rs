//! Recorded, synthetic reads only. Exercises real egui input, including two-frame clicks.
use super::*;
use crate::ui::render_tests::Screen;
use egui::{Event, FullOutput, PointerButton, Pos2, Vec2, pos2};

mod actions;
mod gallery;
mod gestures;
mod perf;
mod reading;

const NOW: i64 = 1_800_000_003_200;
const SMALL_SLOT: Vec2 = vec2(320., 220.);
const MEDIUM: Vec2 = vec2(552., 370.);
const LARGE: Vec2 = vec2(816., 536.);
const PAGES: [Page; 3] = [Page::BookTrader, Page::Depth, Page::TimeAndSales];
const PAPER: Account = Account {
    key: 7,
    live: false,
};
const LIVE: Account = Account { key: 8, live: true };
const CHOICES: [Choice<'static>; 2] = [
    Choice {
        account: PAPER,
        label: "Demo",
    },
    Choice {
        account: LIVE,
        label: "Sample",
    },
];

fn p(s: &str) -> Price {
    Price::parse(s).unwrap()
}

fn at<T>(value: T) -> Timed<T> {
    Timed {
        value,
        at: NOW - 1900,
    }
}

fn quote(s: &str, size: f64) -> Quote {
    Quote {
        price: Some(at(p(s))),
        size: Some(at(size)),
        venue: Some(at("ARCA".into())),
    }
}

fn sample(id: usize) -> Trade {
    let i = id % 6;
    Trade {
        price: p(["273.04", "273.05", "273.07", "273.08", "273.03", "273.06"][i]),
        size: [300., 47., 1800., 650., 400., 180.][i],
        at: NOW - 1600 + (id.min(32) * 45) as i64,
        venue: ["ARCA", "NSDQ", "IEX", "BATS", "ARCA", "NSDQ"][i].into(),
        conditions: ["", "I", "B", "F", "T", "4"][i].into(),
        past_limit: false,
        unreported: false,
        source: Source::AllLast,
    }
}

struct Fixture {
    market: Market,
    grid: Grid,
    orders: Vec<Working>,
}

impl Fixture {
    fn new() -> Self {
        let mut market = Market::new(Contract {
            conid: 510,
            symbol: "XYZ".into(),
            exchange: "SMART".into(),
            currency: "USD".into(),
            product: Product::Stock(TapeCode::Nasdaq),
            price_magnifier: 1,
            multiplier: p("1"),
        });
        market.quotes = Quotes {
            mode: Mode::Live,
            drained_at: None,
            bid: quote("273.04", 300.),
            ask: quote("273.07", 400.),
            last: quote("273.05", 100.),
            odd_bid: quote("273.05", 27.),
            odd_ask: quote("273.06", 80.),
            volume: Some(at(654700.)),
        };
        market.venues = ["SMART".into(), "ARCA".into(), "IEX".into()].into();
        market.revision = 31;
        market.depth_feed = DepthFeed::Level2;
        market.depth_at = Some(NOW - 25);
        market.sales_feed = SalesFeed::Live;
        market.sales_at = Some(NOW - 10);
        for i in 0..36 {
            for (side, direction, base) in
                [(Side::Bid, -1, p("273.04")), (Side::Ask, 1, p("273.07"))]
            {
                let price = Price::from_units(
                    base.units() + direction * (i as i128 * 3 / 4) * p("0.01").units(),
                );
                let size = if side == Side::Bid {
                    [100., 200., 440., 310., 1200., 500., 190., 265.][i % 8]
                } else {
                    [220., 180., 290., 120., 600., 875., 130., 120.][i % 8]
                };
                let venue = ["ARCA", "NSDQ", "BATS", "IEX"][i % 4].into();
                let row = Level {
                    price,
                    size,
                    at: NOW - 150,
                    venue,
                };
                market.book.apply(side, i, Change::Insert(row)).unwrap();
            }
        }
        let orders = [
            (Side::Bid, "273.04", Role::Limit),
            (Side::Ask, "273.07", Role::Target(1)),
            (Side::Ask, "272.50", Role::Protection(1)),
            (Side::Bid, "274.50", Role::Stop),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (side, price, role))| Working {
            permanent_id: 100 + i as i64,
            client: 4320,
            side,
            price: p(price),
            remaining: 75.,
            role,
            at: NOW - 500,
            confirmed: true,
        })
        .collect();
        let grid = Grid::new(&[Band {
            low: Price::ZERO,
            tick: p("0.01"),
        }])
        .unwrap();
        let mut f = Self {
            market,
            orders,
            grid,
        };
        f.append(32);
        f
    }
    fn append(&mut self, n: usize) {
        let m = &mut self.market;
        for _ in 0..n {
            let trade = sample(m.tape.newest() as usize);
            m.tape.push(trade, &m.quotes, NOW).unwrap();
            m.revision += 1;
        }
    }
    fn view(&self) -> Snapshot<'_> {
        Snapshot {
            market: &self.market,
            grid: Some(&self.grid),
            state: State::Ready,
            now: NOW,
            confirmed_at: NOW - 100,
            generation: 8,
            revision: 15,
            listing: Listing::Permitted,
            account: Some(PAPER),
            accounts: &CHOICES,
            orders: &self.orders,
            unconfirmed: false,
            position: Some(at(Position {
                units: 75.,
                average: Some(p("270.19")),
            })),
            warning: None,
            private: false,
            depth_used: 2,
            earlier: None,
        }
    }
}

fn press(at: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn stroke(key: Key) -> Vec<Event> {
    [true, false]
        .map(|pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        })
        .into()
}

struct Rig {
    screen: Screen,
    panel: Panel,
}

impl Rig {
    fn new(page: Page, size: Vec2) -> Self {
        Self {
            screen: Screen::new(size),
            panel: Panel::new(37, page),
        }
    }

    fn frame(&mut self, s: &Snapshot<'_>, events: Vec<Event>) -> (FullOutput, Vec<Action>) {
        let mut actions = Vec::new();
        let out = self.screen.run(events, |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0., theme::background());
            actions.extend(self.panel.show(ui, s));
        });
        (out, actions)
    }
    fn still(&mut self, s: &Snapshot<'_>) -> FullOutput {
        let (out, actions) = self.frame(s, Vec::new());
        assert!(actions.is_empty());
        out
    }
    fn settle(&mut self, s: &Snapshot<'_>) -> FullOutput {
        for _ in 0..3 {
            self.still(s);
        }
        self.still(s)
    }
    fn down(&mut self, s: &Snapshot<'_>, at: Pos2) {
        self.frame(s, vec![Event::PointerMoved(at)]);
        assert!(
            self.frame(s, vec![press(at, PointerButton::Primary, true)])
                .1
                .is_empty()
        );
    }
    fn up(&mut self, s: &Snapshot<'_>, at: Pos2) -> Vec<Action> {
        self.frame(s, vec![press(at, PointerButton::Primary, false)])
            .1
    }
    fn click(&mut self, s: &Snapshot<'_>, at: Pos2) -> Vec<Action> {
        self.down(s, at);
        self.up(s, at)
    }
    fn right_click(&mut self, s: &Snapshot<'_>, at: Pos2) {
        self.frame(s, vec![Event::PointerMoved(at)]);
        for down in [true, false] {
            assert!(
                self.frame(s, vec![press(at, PointerButton::Secondary, down)])
                    .1
                    .is_empty()
            );
        }
    }
    fn find(&mut self, s: &Snapshot<'_>, word: &str) -> Pos2 {
        let out = self.settle(s);
        Screen::rect_of(&out, word)
            .unwrap_or_else(|| panic!("{word} absent, got {:?}", Screen::words(&out)))
            .center()
    }
    fn text(&mut self, s: &Snapshot<'_>, word: &str) -> Vec<Action> {
        let at = self.find(s, word);
        self.click(s, at)
    }
    fn sleep_wake(&mut self) -> usize {
        let kept = std::mem::replace(&mut self.panel, Panel::new(0, Page::Depth)).sleep();
        let bytes = kept.bytes();
        self.panel = Panel::wake(kept);
        bytes
    }
}
