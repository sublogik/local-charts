//! Long lists: what a frame of one costs, and what it draws, asks for and tells the screen reader
//! at any scroll position.

use super::*;
use crate::model::watchlist::quote::Freshness;
use crate::model::watchlist::{WatchlistEntry, WatchlistSection, WatchlistSortKey};
use crate::service::cache::lookup;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::ui::render_tests::{Random, frame_cost, random_events, seen, wheel};
use eframe::egui::load::{SizeHint, SizedTexture, TextureLoadResult, TextureLoader, TexturePoll};
use eframe::egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, TextureId};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::quote::{ExtendedQuote, ExtendedSession};
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

/// Answers every picture at once and remembers which were asked for.
#[derive(Default)]
struct Pictures(Mutex<BTreeSet<String>>);

impl TextureLoader for Pictures {
    fn id(&self) -> &'static str {
        "watchlist-scroll-tests"
    }

    fn load(
        &self,
        _: &egui::Context,
        uri: &str,
        _: egui::TextureOptions,
        size: SizeHint,
    ) -> TextureLoadResult {
        let mut asked = self.0.lock().unwrap();
        asked.insert(format!("{uri} {size:?}"));
        let mut hasher = DefaultHasher::new();
        uri.hash(&mut hasher);
        Ok(TexturePoll::Ready {
            texture: SizedTexture::new(TextureId::User(hasher.finish()), Vec2::splat(32.0)),
        })
    }

    fn forget(&self, _: &str) {}

    fn forget_all(&self) {}

    fn byte_size(&self) -> usize {
        0
    }
}

const SIZE: Vec2 = Vec2::new(340.0, 900.0);

struct Rig {
    ctx: egui::Context,
    state: WatchlistSidebarState,
    lists: Vec<Watchlist>,
    book: WatchlistQuoteBook,
    flags: Flags,
    trends: HashMap<String, Trend>,
    pictures: Arc<Pictures>,
    time: f64,
}

fn stock(index: usize) -> InstrumentId {
    InstrumentId::new(DataSource::Ibkr, format!("TST{index}"))
}

fn quote(index: usize, tick: usize) -> WatchlistQuote {
    let change = ((index * 7 + tick) % 11) as f64 - 5.0;
    let last = 100.0 + index as f64 + tick as f64 * 0.01;
    WatchlistQuote {
        last: Some(last),
        change: Some(change),
        change_percent: Some(change / 2.0),
        volume: Some(1_000.0 * index as f64),
        timestamp_ms: Some(1_000),
        freshness: Freshness::Live,
        // One stock in ten trades outside its hours, which makes its row taller.
        extended: (index % 10 == 3).then_some(ExtendedQuote {
            session: ExtendedSession::Pre,
            price: last + 1.0,
            timestamp_ms: 1_000,
            regular_close: last,
            previous_close: Some(last - 1.0),
            regular_close_ms: 500,
        }),
        ..WatchlistQuote::default()
    }
}

impl Rig {
    /// `count` stocks with prices, logos and a month of closes, `per_section` under each heading.
    fn stocks(count: usize, per_section: usize) -> Self {
        let mut list = Watchlist::new("Long");
        list.id = 1;
        for index in 0..count {
            if index > 0 && index % per_section == 0 {
                let mut section = WatchlistSection::new(format!("Group {index}"));
                section.id = 1_000_000 + index as EntryId;
                list.entries.push(WatchlistEntry::Section(section));
            }
            let mut item = WatchlistInstrument::new(
                stock(index),
                format!("Test {index}"),
                format!("T{index}"),
            );
            item.id = 10 + index as EntryId;
            list.entries.push(WatchlistEntry::Instrument(item));
            lookup::shared().put(
                "icon_url",
                &format!("{}:tst{index}", DataSource::Ibkr.watchlist_slug()),
                &Some(format!("https://logo.test/{index}.png")),
            );
        }
        Self::of(list)
    }

    fn of(list: Watchlist) -> Self {
        let ctx = egui::Context::default();
        crate::ui::theme::install_offscreen(&ctx);
        let pictures = Arc::new(Pictures::default());
        ctx.add_texture_loader(pictures.clone());
        let book = WatchlistQuoteBook::default();
        let mut trends = HashMap::new();
        let mut quotes = HashMap::new();
        for (index, item) in list.instruments().enumerate() {
            let key = item.instrument.key();
            if index % 13 != 5 {
                quotes.insert(key.clone(), quote(index, 0));
            }
            if index % 9 != 4 {
                let closes = (0..22).map(|day| ((day * index) % 17) as f32).collect();
                trends.insert(key, Trend::Ready(closes));
            }
        }
        book.apply(quotes);
        let mut state = WatchlistSidebarState::default();
        state.set_shows_detail(false);
        state.select_list(list.id);
        Self {
            ctx,
            state,
            lists: vec![list],
            book,
            flags: Flags::default(),
            trends,
            pictures,
            time: 0.0,
        }
    }

    fn frame(&mut self, seconds: f64, events: Vec<Event>) -> (Vec<WatchlistAction>, FullOutput) {
        self.time += seconds;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let book = &self.book;
        let quote = |id: &InstrumentId| book.get_at_chart(id, 1_000);
        let input = WatchlistSidebarInput {
            volume: &|_| None,
            fundamentals: &|_| None,
            today: crate::model::chart::events::new_york(0).0,
            lists: &self.lists,
            flags: &self.flags,
            quote: &quote,
            trends: &self.trends,
            focused_market: None,
            load_failed: false,
            error: None,
            import_report: None,
        };
        let state = &mut self.state;
        let mut actions = Vec::new();
        let mut output = self.ctx.run_ui(raw, |ui| actions = show(ui, state, &input));
        output.textures_delta.clear();
        (actions, output)
    }
}

/// A list as people have them: stocks, pictures of their own, markets without a logo and a
/// portfolio card, with headings, folded groups, empty groups, flags, and any columns and order.
fn random_rig(random: &mut Random) -> Rig {
    use crate::model::portfolio::card::{CardKind, PortfolioCard};
    let count = [3, 12, 40, 120][random.below(4)];
    let mut list = Watchlist::new("Random");
    list.id = 1;
    let mut flagged = Vec::new();
    for index in 0..count {
        let id = 10 + index as EntryId;
        if random.one_in(9) {
            let mut section = WatchlistSection::new(format!("Group {index}"));
            section.id = 1_000_000 + id;
            section.is_collapsed = random.one_in(5);
            list.entries.push(WatchlistEntry::Section(section));
            continue;
        }
        let name = format!("Market {index}");
        let mut item = match random.below(6) {
            0 => {
                WatchlistInstrument::for_card(PortfolioCard::new(CardKind::Allocation, None), "All")
            }
            // No company picture is looked for in Vietnam, so these are drawn with a letter.
            1 => WatchlistInstrument::new(
                InstrumentId::new(DataSource::Vci, format!("V{index}")),
                name,
                "",
            ),
            _ => {
                let mut item = WatchlistInstrument::new(stock(index), name, format!("M{index}"));
                item.image_url = Some(format!("https://art.test/{index}.png"));
                item
            }
        };
        item.id = id;
        if random.one_in(6) {
            flagged.push((item.instrument.key(), WatchlistFlag::ALL[random.below(6)]));
        }
        list.entries.push(WatchlistEntry::Instrument(item));
    }
    for column in WatchlistColumn::ALL {
        if random.one_in(5) {
            let on = !list.display.columns.contains(&column);
            list.display.set_column(column, on);
        }
    }
    list.display.shows_chart = !random.one_in(4);
    list.display.shows_description = !random.one_in(4);
    if random.one_in(3) {
        list.display.sort = WatchlistSort {
            key: WatchlistSortKey::ChangePercent,
            ascending: random.one_in(2),
        };
    }
    let mut rig = Rig::of(list);
    rig.flags = flagged.into_iter().collect();
    rig
}

/// One person's session with one random list, as everything it showed, asked for and said.
struct Session {
    rig: Rig,
    random: Random,
    pointer: Pos2,
    down: bool,
    tick: usize,
}

impl Session {
    /// `reader` says whether a screen reader is on; `None` leaves it to chance.
    fn new(seed: u64, reader: Option<bool>) -> Self {
        let mut random = Random(seed);
        let rig = random_rig(&mut random);
        let by_chance = random.one_in(3);
        if reader.unwrap_or(by_chance) {
            rig.ctx.enable_accesskit();
        }
        Self {
            rig,
            random,
            pointer: Pos2::new(100.0, 300.0),
            down: false,
            tick: 0,
        }
    }

    fn step(&mut self) -> Vec<String> {
        self.tick += 1;
        if self.random.one_in(4) {
            let index = self.random.below(120);
            let instrument = stock(index);
            self.rig.book.apply(HashMap::from([(
                instrument.key(),
                quote(index + self.random.below(3), self.tick),
            )]));
        }
        let events = random_events(SIZE, &mut self.random, &mut self.pointer, &mut self.down);
        let (actions, output) = self.rig.frame(0.05, events);
        let mut log = seen(&output, SIZE);
        log.push(format!("demand {:?}", self.rig.state.quote_demand()));
        log.push(format!("closes {:?}", self.rig.state.trend_demand()));
        log.push(format!(
            "picked {:?} dragging {:?}",
            self.rig.state.selected_entry,
            self.rig.state.drag.as_ref().map(|drag| drag.index)
        ));
        log.push(format!(
            "focus {:?} menu {} cursor {:?}",
            self.rig.ctx.memory(|memory| memory.focused()),
            egui::Popup::is_any_open(&self.rig.ctx),
            output.platform_output.cursor_icon
        ));
        log.push(format!("actions {actions:?}"));
        if let Some(update) = output.platform_output.accesskit_update {
            let mut nodes: Vec<_> = update
                .nodes
                .iter()
                .map(|(id, node)| format!("{id:?} {node:?}"))
                .collect();
            nodes.sort();
            log.push(format!("spoken {:?} {nodes:?}", update.focus));
        }
        for action in actions {
            if let WatchlistAction::SetSectionCollapsed {
                section, collapsed, ..
            } = action
            {
                for entry in &mut self.rig.lists[0].entries {
                    if let WatchlistEntry::Section(own) = entry
                        && own.id == section
                    {
                        own.is_collapsed = collapsed;
                    }
                }
            }
        }
        log
    }

    fn pictures_asked(&self) -> BTreeSet<String> {
        self.rig.pictures.0.lock().unwrap().clone()
    }
}

/// With a screen reader every row is in every frame; without one the rows out of view are left
/// out. Nothing a person sees, does or waits for may tell the two apart.
#[test]
fn leaving_out_the_rows_out_of_view_changes_nothing() {
    let (mut drops, mut opened, mut focused) = (0, 0, 0);
    for seed in 0..60 {
        let (mut all, mut some) = (
            Session::new(seed, Some(true)),
            Session::new(seed, Some(false)),
        );
        for step in 0..60 {
            let mut told = all.step();
            told.retain(|line| !line.starts_with("spoken"));
            let shown = some.step();
            for (told, shown) in told.iter().zip(&shown) {
                assert_eq!(told, shown, "seed {seed} step {step}");
            }
            assert_eq!(told.len(), shown.len(), "seed {seed} step {step}");
            drops += usize::from(shown.iter().any(|line| line.starts_with("actions [Move")));
            opened += usize::from(shown.iter().any(|line| line.contains("[Open(")));
            focused += usize::from(shown.iter().any(|line| line.starts_with("focus Some")));
        }
        for session in [&mut all, &mut some] {
            session.rig.frame(1.5, Vec::new());
        }
        assert_eq!(all.pictures_asked(), some.pictures_asked(), "seed {seed}");
    }
    assert!(
        drops > 10 && opened > 20 && focused > 100,
        "the sessions did too little: {drops} {opened} {focused}"
    );
}

/// A row held by the pointer is still the one that moves after the wheel has taken it out of view.
#[test]
fn a_row_scrolled_away_while_dragged_is_the_one_dropped() {
    let mut rig = Rig::stocks(200, 1_000);
    rig.frame(0.1, Vec::new());
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let from = Pos2::new(100.0, 300.0);
    rig.frame(0.1, vec![Event::PointerMoved(from)]);
    rig.frame(0.1, vec![button(from, true)]);
    let to = Pos2::new(100.0, 500.0);
    rig.frame(0.1, vec![Event::PointerMoved(to)]);
    let held = rig.state.drag.as_ref().expect("dragging").index as EntryId + 10;
    for _ in 0..30 {
        let (actions, _) = rig.frame(0.1, vec![wheel(-200.0)]);
        assert!(actions.is_empty());
    }
    let (actions, _) = rig.frame(0.1, vec![button(to, false)]);
    assert!(rig.state.drag.is_none());
    let [WatchlistAction::Move { mv, .. }] = &actions[..] else {
        panic!("one move, not {actions:?}");
    };
    assert_eq!(mv.ids, [held]);
    assert!(mv.before.is_some_and(|before| before > held + 40), "{mv:?}");
}

/// Every row of a long list is asked for and spoken, and only those in view are drawn.
#[test]
fn a_long_list_draws_what_it_shows_and_asks_for_everything() {
    let mut rig = Rig::stocks(400, 25);
    let short = Rig::stocks(40, 25).frame(0.1, Vec::new()).1.shapes.len();
    rig.frame(0.1, Vec::new());
    let long = rig.frame(0.1, Vec::new()).1.shapes.len();
    assert!(long < short * 2, "{long} shapes, {short} in a list of 40");
    assert_eq!(rig.state.quote_demand().len(), 400);
    assert_eq!(rig.state.trend_demand().len(), 400);
    let asked = rig.pictures.0.lock().unwrap().clone();
    let logos: BTreeSet<_> = asked
        .iter()
        .filter_map(|asked| asked.split(' ').next())
        .collect();
    assert_eq!(logos.len(), 400);
    let mut nodes = crate::ui::accessibility::AccessNodes::start(&rig.ctx);
    nodes.absorb(rig.frame(0.1, Vec::new()).1);
    for index in [0, 199, 399] {
        let name = format!("Test {index} IBKR:TST{index}");
        assert!(nodes.find(&name).is_some(), "{name} is not spoken");
        assert!(nodes.find(&format!("Actions for Test {index}")).is_some());
    }
}

/// Prints one line per random session, for `diff` between two builds. `WATCHLIST_SEEDS` sets how
/// many.
#[test]
#[ignore = "prints digests to compare two builds"]
fn long_list_digest() {
    let seeds = std::env::var("WATCHLIST_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(400);
    let detail = std::env::var("WATCHLIST_SEED")
        .ok()
        .and_then(|seed| seed.parse::<u64>().ok());
    for seed in detail.map_or(0..seeds, |seed| seed..seed + 1) {
        let mut session = Session::new(seed, None);
        let mut digest = DefaultHasher::new();
        for step in 0..60 {
            let log = session.step();
            log.hash(&mut digest);
            if detail.is_some() {
                for line in log {
                    println!("{step} {line}");
                }
            }
        }
        // Over a second, for whatever is not asked for in every frame.
        session.rig.frame(1.5, Vec::new());
        let pictures = session.pictures_asked();
        pictures.hash(&mut digest);
        println!(
            "seed {seed} pictures {} digest {:016x}",
            pictures.len(),
            digest.finish()
        );
    }
}

/// What a frame of the sidebar costs by the length of its list. About half a minute.
#[test]
#[ignore = "benchmark"]
fn long_list_frame_cost() {
    println!("rows  case     cpu ms/frame  shapes");
    for count in [1, 10, 50, 400, 2_000] {
        for case in ["quiet", "prices", "scroll", "reader", "typing", "sorted"] {
            let mut rig = Rig::stocks(count, 25);
            if case == "reader" {
                rig.ctx.enable_accesskit();
            }
            if case == "sorted" {
                rig.lists[0].display.sort = WatchlistSort {
                    key: WatchlistSortKey::ChangePercent,
                    ascending: false,
                };
            }
            rig.frame(0.016, vec![Event::PointerMoved(Pos2::new(100.0, 400.0))]);
            let ctx = rig.ctx.clone();
            let mut shapes = 0;
            let cpu = frame_cost(|frame| {
                if case == "prices" {
                    rig.book.apply(
                        (0..10)
                            .map(|step| (step * 37 + frame) % count)
                            .map(|index| (stock(index).key(), quote(index, frame)))
                            .collect(),
                    );
                }
                if case == "typing" {
                    // A text field elsewhere in the window has the keyboard.
                    let id = egui::Id::unique("elsewhere");
                    ctx.memory_mut(|memory| memory.request_focus(id));
                }
                let mut events = Vec::new();
                if case == "scroll" {
                    let down = frame / 60 % 2 == 0;
                    events.push(wheel(if down { -30.0 } else { 30.0 }));
                }
                let output = rig.frame(0.016, events).1;
                shapes = output.shapes.len();
                output
            });
            println!("{count:>5} {case:<8} {cpu:>12.3} {shapes:>7}");
        }
        parts(count);
    }
}

/// The parts of a frame that go over the whole list, by themselves.
fn parts(count: usize) {
    let rig = Rig::stocks(count, 25);
    let list = &rig.lists[0];
    let quote = |id: &InstrumentId| rig.book.get_at_chart(id, 1_000);
    let time = |name: &str, work: &mut dyn FnMut()| {
        let mut best = f64::INFINITY;
        for _ in 0..200 {
            let start = std::time::Instant::now();
            work();
            best = best.min(start.elapsed().as_secs_f64() * 1e6);
        }
        println!("{count:>5}   part {name:<14} {best:>8.1} us at best");
    };
    let rows = || {
        watchlist::layout::rows(
            list,
            &Filter::default(),
            &rig.flags,
            list.display.sort,
            &quote,
        )
    };
    time("rows", &mut || {
        std::hint::black_box(rows());
    });
    let laid = rows();
    time("quotes", &mut || {
        for row in &laid {
            if let Row::Instrument { item, .. } = row {
                std::hint::black_box(quote(&item.instrument));
            }
        }
    });
}
