//! Deterministic screens. Fixtures describe a fictional chart window. No
//! quote owner, account, credentials, application profile or network service.
use super::*;
use crate::{
    i18n::{Locale, tr, with_locale},
    model::{
        ReplaySpeed, ReplayStatus,
        bottom_bar::{Block, Preset, Side},
        timezone::with_timezone,
    },
    ui::{
        render_tests::{Clicker, Screen, gallery_dir},
        theme,
    },
};
use egui::{Event, Key, Modifiers, vec2};
use local_charts_calendar::{Importance, Unit};

pub(super) const NOW: i64 = 1_782_931_098_000;
const MODES: &[SessionMode] = &[
    SessionMode::Regular,
    SessionMode::Extended,
    SessionMode::Hours24,
];
pub(super) fn asset(symbol: &str) -> InstrumentId {
    InstrumentId::new(DataSource::Ibkr, symbol)
}

pub(super) fn fixture() -> Snapshot {
    let stock = asset("ALDR");
    let quotes = [
        ("LYNX", 35.83, 1.42),
        ("MESA", 44.99, -1.07),
        ("BRCH", 123.65, 3.17),
        ("VCTA", 7.12, 2.74),
        ("TILA", 56.51, -1.10),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (s, last, pct))| Quote {
        instrument: asset(s),
        last: Some(last),
        percent: Some(pct),
        change: Some(last - last / (1. + pct / 100.)),
        freshness: Some(crate::model::watchlist::quote::Freshness::Live),
        delayed: false,
        as_of: Some(NOW - 1_000),
        spark: (0..28)
            .map(|n| {
                let t = n as f64 / 28.;
                last * (1.
                    + pct / 100.
                        * (t + 0.15 * (t * 8. + i as f64).sin() + 0.06 * (t * 61.).sin() - 1.))
            })
            .collect(),
    })
    .collect::<Vec<_>>();
    let events = [
        "credit",
        "Building permits",
        "Consumer confidence",
        "Home sales",
    ]
    .iter()
    .enumerate()
    .map(|(i, s)| EconomicEvent {
        at_ms: NOW + 1_320_000 + 3_600_000 * i as i64,
        country: "us".into(),
        name: s.to_string(),
        actual: None,
        forecast: Some(2.1),
        prior: Some(2.3),
        digits: 1,
        unit: Unit {
            percent: true,
            scale: None,
        },
        exact_time: true,
        importance: Importance::High,
        sector: None,
    })
    .collect();
    let hours = Hours::UsStock;
    let company = Company {
        instrument: stock.clone(),
        day: NOW.div_euclid(86_400_000) + 3,
        kind: tr!("Dividend"),
        dividend: true,
    };
    Snapshot {
        now: NOW,
        focus: Some(Focus {
            instrument: stock.clone(),
            grid: Grid::UsEquities,
            session: SessionButton {
                shown: SessionMode::Regular,
                offered: MODES,
                own: MODES,
                source: DataSource::Ibkr,
                multiple: true,
                dividends: false,
            },
            timeline: Some((hours, Arc::new(hours.timeline(NOW)))),
            adjustment: Some(false),
            continuous_adjustment: None,
            close_basis: None,
            events: true,
            mode: PriceScaleMode::Regular,
            auto: true,
            inverted: false,
            chart_only: false,
            reference: Some(161.92),
            countdown: Some("02:18".into()),
            range: Some(Range::Day),
            newest: Some(NOW - 60_000),
        }),
        layout: Some("US equities".into()),
        layout_auto: Some(true),
        alerts: Some(Arc::new(Alerts {
            unseen: 2,
            fired: vec![
                ("LYNX > 35.80".into(), NOW - 138_000),
                ("MESA < 45.00".into(), NOW - 2_220_000),
            ],
            active: (0..8).map(|i| format!("ALDR > {}", 170 + i)).collect(),
            paused: vec!["BRCH > 124".into()],
        })),
        calendar: Some(Arc::new(events)),
        companies: vec![company.clone()],
        dividend: Some(company),
        feeds: vec![Feed {
            instrument: stock.clone(),
            at: Some(NOW - 1_000),
            label: tr!("Connected"),
            state: tr!("Connected").into(),
            trouble: false,
            delayed: false,
        }],
        portfolio: Some(Arc::new(Portfolio {
            value: "$13,529.00".into(),
            day: "+$180.30".into(),
            direction: 1,
            movers: [(2, 216.), (1, -35.70)]
                .map(|(index, amount)| {
                    let quote = quotes[index].clone();
                    Mover {
                        symbol: quote.instrument.symbol.clone(),
                        amount,
                        percent: quote.percent.unwrap(),
                        quote,
                    }
                })
                .into(),
            currency: "USD".into(),
            delayed: false,
        })),
        quotes: HashMap::from([(4, quotes.clone())]),
        catalog: quotes
            .iter()
            .map(|q| (q.instrument.key(), q.clone()))
            .collect(),
        names: quotes
            .iter()
            .zip([
                "Lynx Robotics",
                "Mesa Mining",
                "Birch Semi",
                "Vectra",
                "Tilia Health",
            ])
            .map(|(q, name)| (q.instrument.key(), name.to_owned()))
            .collect(),
        charts: vec![stock],
        lists: vec![(
            1,
            "US equities".into(),
            quotes.into_iter().map(|q| q.instrument).collect(),
        )],
        note: Some("Weekly review".into()),
        ..Default::default()
    }
}

pub(super) fn trading(data: &mut Snapshot, private: bool) {
    data.private = private;
    data.account = Some(Account {
        ibkr: true,
        paper: true,
        profit: Some("+$342.10".into()),
        direction: 1,
        masked_orders: false,
        positions: Some(3),
        rows: Vec::new(),
        orders: Some(2),
        details: vec![
            (tr!("Realized"), "+$248.10".into()),
            (tr!("Unrealized"), "+$94.00".into()),
        ],
    });
    data.apply_privacy();
}

fn trouble(data: &mut Snapshot) {
    let feed = &mut data.feeds[0];
    feed.trouble = true;
    feed.state = tr!("Disconnected").into();
    feed.label = tr!("Disconnected");
    feed.at = Some(NOW - 48_000);
}

fn replay(data: &mut Snapshot) {
    data.replay = Some(ReplayView {
        status: ReplayStatus::Paused,
        symbol: Some("ALDR".into()),
        start_ms: Some(NOW - 86_400_000),
        current_ms: Some(NOW - 7_200_000),
        bar_index: Some(112),
        bars_total: 250,
        speed: Some(ReplaySpeed::Double),
        preparing: false,
    });
}

fn key(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

pub(super) fn paint(ui: &mut Ui, state: &mut State, bar: &Bar, data: &Snapshot) -> Option<Action> {
    state.reserve_keys(ui);
    egui::Panel::bottom(egui::Id::unique("status_fixture"))
        .exact_size(if data.tray.overlay {
            bar.height as f32
        } else {
            tray::height(ui.ctx(), bar.height as f32, data.tray)
        })
        .resizable(false)
        .frame(egui::Frame::new().fill(theme::chrome()))
        .show(ui, |ui| {
            let mut rect = ui.max_rect();
            rect.min.y = rect.bottom() - bar.height as f32;
            let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            show(&mut strip, state, bar, data)
        })
        .inner
}

pub(super) fn one(k: Kind) -> Bar {
    let mut bar = Bar::default();
    bar.blocks = vec![Block::new(k, 4)];
    bar
}

#[test]
fn f6_walks_the_bar_and_the_first_escape_belongs_to_the_popup() {
    let mut screen = Screen::new(vec2(900., 540.));
    let mut state = State::default();
    let bar = one(Kind::Date);
    let data = fixture();
    let mut frame = |events| {
        screen.run(events, |ui| {
            assert_eq!(paint(ui, &mut state, &bar, &data), None);
        })
    };
    frame(vec![]);
    frame(vec![key(Key::F6), key(Key::Enter)]);
    let output = frame(vec![]);
    assert!(Screen::words(&output).contains(&tr!("Go to bar").to_owned()));
    let output = frame(vec![key(Key::Escape)]);
    assert!(!Screen::words(&output).contains(&tr!("Go to bar").to_owned()));
    frame(vec![key(Key::ArrowRight), key(Key::Enter)]);
    assert!(Screen::words(&frame(vec![])).contains(&tr!("Customize status bar…").to_owned()));
}

#[test]
fn a_connection_error_survives_hiding_the_source_all_blocks_or_the_entire_bar() {
    let mut data = fixture();
    let mut screen = Screen::new(vec2(450., 120.));
    let mut state = State::default();
    let mut bar = Bar::default();
    bar.blocks.retain(|b| b.kind != Kind::Feeds);
    trouble(&mut data);
    for hidden in [false, true] {
        bar.hidden = hidden;
        let output = screen.run(vec![], |ui| {
            paint(ui, &mut state, &bar, &data);
        });
        assert!(
            Screen::words(&output)
                .iter()
                .any(|s| s.contains(tr!("Disconnected")))
        );
    }
    data.feeds[0].trouble = false;
    let output = screen.run(vec![], |ui| {
        paint(ui, &mut state, &bar, &data);
    });
    assert!(!Screen::words(&output).iter().any(|s| s.contains("IBKR")));
}

#[test]
fn trading_is_absent_when_signed_out_and_private_in_the_strip_and_its_popover() {
    let mut data = fixture();
    let bar = one(Kind::Profit);
    assert!(!data.available(Kind::Profit));
    trading(&mut data, true);
    assert_eq!(data.account.as_ref().unwrap().direction, 0);
    assert_eq!(data.portfolio.as_ref().unwrap().direction, 0);
    assert!(data.portfolio.as_ref().unwrap().movers.is_empty());
    assert!(data.dividend.is_none());
    let mut screen = Screen::new(vec2(900., 540.));
    let mut state = State::default();
    for events in [vec![], vec![key(Key::F6), key(Key::Enter)], vec![]] {
        let output = screen.run(events, |ui| {
            paint(ui, &mut state, &bar, &data);
        });
        let words = Screen::words(&output);
        assert!(words.iter().any(|s| s.contains(tr!("Paper"))));
        assert!(
            !words
                .iter()
                .any(|s| s.contains('$') || s.contains('+') || s.contains("342"))
        );
    }
}

#[test]
fn periods_fit_once_and_the_date_controls_open_the_focused_chart() {
    let mut screen = Screen::new(vec2(1280., 650.));
    let mut state = State::default();
    let data = fixture();
    let bar = one(Kind::Ranges);
    let mut action = None;
    for events in [
        vec![],
        vec![key(Key::F6), key(Key::ArrowRight), key(Key::Enter)],
    ] {
        screen.run(events, |ui| {
            action = paint(ui, &mut state, &bar, &data);
        });
    }
    assert_eq!(action, Some(Action::Range(Range::FiveDays)));
}

#[test]
fn feed_links_reach_the_selected_market_data_provider() {
    for source in [
        DataSource::Tiingo,
        DataSource::Oanda,
        DataSource::TwelveData,
        DataSource::Bitpanda,
    ] {
        let mut clicker = Clicker::new(vec2(1000., 720.));
        let mut data = fixture();
        data.feeds[0].instrument = InstrumentId::new(source, "SAMPLE");
        let mut state = State::default();
        let bar = one(Kind::Feeds);
        let mut actions = Vec::new();
        let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
        for _ in 0..3 {
            clicker.frame(vec![], &mut draw);
        }
        clicker.press_key(Key::F6, &mut draw);
        clicker.press_key(Key::Enter, &mut draw);
        clicker.frame(vec![], &mut draw);
        assert!(clicker.popup_open());
        clicker.click(tr!("Market data settings"), &mut draw);
        assert_eq!(actions, vec![Action::Settings(source)]);
    }
}

#[test]
fn the_popover_switches_send_real_preference_edits_and_keep_the_popover_open() {
    for (kind, label, expected) in [
        (Kind::Clock, tr!("Show seconds"), Action::Seconds(4)),
        (Kind::Layout, tr!("Autosave"), Action::Autosave(false)),
    ] {
        let mut clicker = Clicker::new(vec2(1000., 720.));
        let data = fixture();
        let mut state = State::default();
        let bar = one(kind);
        let mut actions = Vec::new();
        let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
        for _ in 0..3 {
            clicker.frame(vec![], &mut draw);
        }
        clicker.press_key(Key::F6, &mut draw);
        clicker.press_key(Key::Enter, &mut draw);
        clicker.frame(vec![], &mut draw);
        assert!(clicker.popup_open());
        clicker.click(label, &mut draw);
        assert_eq!(actions, vec![expected]);
        assert!(clicker.popup_open());
    }
}

#[test]
fn gallery_can_save_a_news_block_before_the_reader_has_any_stories() {
    let news = Kind::ALL
        .into_iter()
        .find(|kind| labels::name(*kind) == tr!("News"))
        .expect("the gallery must offer News even when no feed is open");
    let mut bar = Bar::default();
    let id = bar.add(news).unwrap();
    let saved = serde_json::to_vec(&bar).unwrap();
    let mut restored: Bar = serde_json::from_slice(&saved).unwrap();
    assert!(restored.valid());
    assert_eq!(restored.get_mut(id).unwrap().kind, news);
    assert!(!fixture().available(news), "no placeholder story");
}

pub(super) fn news_row() -> Arc<crate::model::news::Brief> {
    use crate::model::news::{Brief, Source, StoryId, StoryTarget};
    Arc::new(Brief {
        published: Some(NOW - 60_000),
        title: "Alder announces quarterly results".into(),
        target: StoryTarget {
            page: 7,
            audience: Default::default(),
            key: StoryId::new(Source::Finnhub, "example").unwrap(),
        },
    })
}

#[test]
fn a_news_headline_opens_its_original_story_inside_news() {
    let mut data = fixture();
    let story = news_row();
    data.headlines = Some(vec![story.clone()].into());
    let bar = one(Kind::Headlines);
    let mut state = State::default();
    let mut clicker = Clicker::new(vec2(920., 580.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
    for _ in 0..3 {
        clicker.frame(vec![], &mut draw);
    }
    clicker.click_text(&story.title, &mut draw);
    assert!(clicker.popup_open());
    clicker.click_top_text(&story.title, &mut draw);
    assert_eq!(actions, [Action::ReadNews(story.target.clone())]);
}

#[test]
fn gallery_adds_a_second_date_block_and_the_selected_copy_can_be_moved_and_removed() {
    let mut clicker = Clicker::new(vec2(1600., 820.));
    let mut state = State::default();
    state.edit(4);
    let mut settings = Settings::default();
    let data = fixture();
    let mut revisions = Vec::new();
    let mut draw = |ui: &mut Ui| {
        if let Some(next) = state.editor(
            ui.ctx(),
            egui::Id::unique("test_custom"),
            5,
            Some(2),
            &settings,
            &data,
        ) {
            revisions.push(next.library.shared.clone());
            settings = next;
        }
    };
    for _ in 0..4 {
        clicker.frame(vec![], &mut draw);
    }
    clicker.click_text(tr!("Add block"), &mut draw);
    clicker.click_text(tr!("Go to date"), &mut draw);
    clicker.click_text(tr!("Right"), &mut draw);
    clicker.click_text(tr!("Remove block"), &mut draw);
    clicker.click_text(tr!("Done"), &mut draw);
    assert!(!state.editing());
    let duplicated = revisions
        .iter()
        .find(|bar| bar.blocks.iter().filter(|b| b.kind == Kind::Date).count() == 2)
        .unwrap();
    let id = duplicated.blocks.iter().map(|b| b.id).max().unwrap();
    assert!(revisions.iter().any(|bar| {
        bar.blocks
            .iter()
            .any(|b| b.id == id && b.side == Side::Right)
    }));
    assert_eq!(settings.library.shared, Bar::default());
}

#[test]
fn a_mover_keeps_its_chart_action_across_rank_changes_and_loses_it_when_removed() {
    for remove in [false, true] {
        let mut clicker = Clicker::new(vec2(1280., 800.));
        let mut data = fixture();
        let bar = one(Kind::Watchlist);
        let mut state = State::default();
        let mut actions = Vec::new();
        {
            let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
            for _ in 0..3 {
                clicker.frame(vec![], &mut draw);
            }
            clicker.press_key(Key::F6, &mut draw);
            clicker.press_key(Key::Enter, &mut draw);
            clicker.frame(vec![], &mut draw);
        }
        assert_eq!(state.details.selected_quote, Some((4, asset("LYNX"))));
        let list = data.quotes.get_mut(&4).unwrap();
        list.swap(0, 1);
        if remove {
            list.remove(1);
        }
        let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
        for _ in 0..3 {
            clicker.frame(vec![], &mut draw);
        }
        if remove {
            assert!(clicker.popup_open());
            assert!(!clicker.words().iter().any(|s| s == tr!("Open chart")));
        } else {
            clicker.click_text(tr!("Open chart"), &mut draw);
            assert_eq!(actions, vec![Action::OpenChart(asset("LYNX"))]);
        }
    }
}

#[test]
fn a_new_second_or_price_never_asks_the_window_to_repaint() {
    let mut screen = screen(1600., 96., 1., false);
    let mut data = fixture();
    let mut state = State::default();
    let bar = Bar::default();
    let mut frame = |data: &Snapshot| {
        screen.run(vec![], |ui| {
            paint(ui, &mut state, &bar, data);
        })
    };
    for _ in 0..8 {
        frame(&data);
    }
    data.now += 1000;
    let clock = frame(&data);
    assert_eq!(
        clock.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
        std::time::Duration::MAX
    );
    data.quotes.get_mut(&4).unwrap()[0].last = Some(37.25);
    let tick = frame(&data);
    assert!(Screen::words(&tick).iter().any(|s| s == "37.25"));
    assert_eq!(
        tick.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
        std::time::Duration::MAX
    );
}

#[test]
fn market_sessions_follow_real_schedules_and_skip_unknown_markets() {
    let mut bar = one(Kind::Sessions);
    bar.blocks[0]
        .picks
        .push(InstrumentId::new(DataSource::Custom, "test"));
    let markets = strip::sessions(&bar.blocks[0]).collect::<Vec<_>>();
    assert_eq!(markets.len(), 2);
    assert!(markets.iter().all(|(_, hours)| hours.phase(NOW)
        == local_charts_market_core::market::session::clock::Phase::Open));
    let saturday = NOW + 3 * 86_400_000;
    assert_eq!(
        markets[0].1.phase(saturday),
        local_charts_market_core::market::session::clock::Phase::Closed
    );
    assert_eq!(
        markets[1].1.phase(saturday),
        local_charts_market_core::market::session::clock::Phase::Open
    );
}

#[test]
fn hover_pauses_only_the_hovered_block_and_disabling_rotation_clears_the_timer() {
    for expanded_only in [false, true] {
        check_rotation(expanded_only);
    }
}

fn check_rotation(expanded_only: bool) {
    let mut screen = Screen::new(vec2(1100., 200.));
    let mut bar = one(Kind::Quotes);
    let second = bar.add(Kind::Quotes).unwrap();
    let mut data = fixture();
    let mut other = data.quotes[&4].clone();
    other.rotate_left(2);
    data.quotes.insert(second, other);
    data.tray
        .select(expanded_only.then_some(crate::model::bottom_bar::tray::Size::Two));
    for b in &mut bar.blocks {
        b.expanded_only = expanded_only;
        b.rotate = true;
    }
    let mut state = State::default();
    let mut frame = |events: Vec<Event>, bar: &Bar| {
        screen.run(events, |ui| {
            paint(ui, &mut state, bar, &data);
        })
    };
    // The initial zoom is applied on the first frame, before layout settles.
    frame(vec![], &bar);
    let first = frame(vec![], &bar);
    let over = Screen::rect_of(&first, "LYNX").unwrap().center();
    frame(vec![Event::PointerMoved(over)], &bar);
    for _ in 0..54 {
        frame(vec![], &bar);
    }
    let words = Screen::words(&frame(vec![], &bar));
    assert!(words.contains(&"LYNX".to_owned()), "{words:?}");
    assert!(
        words.contains(&"VCTA".to_owned()),
        "the other block should have rotated: {words:?}"
    );
    frame(vec![Event::PointerGone], &bar);
    for _ in 0..55 {
        frame(vec![], &bar);
    }
    let words = Screen::words(&frame(vec![], &bar));
    assert!(words.contains(&"MESA".to_owned()));
    bar.blocks[0].rotate = false;
    frame(vec![], &bar);
    bar.blocks[0].rotate = true;
    assert!(Screen::words(&frame(vec![], &bar)).contains(&"LYNX".to_owned()));
}

pub(super) fn click_frame(
    screen: &mut Screen,
    pos: egui::Pos2,
    button: egui::PointerButton,
    mut body: impl FnMut(&mut Ui),
) -> egui::FullOutput {
    screen.run(vec![Event::PointerMoved(pos)], &mut body);
    for pressed in [true, false] {
        screen.run(
            vec![Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            }],
            &mut body,
        );
    }
    screen.run(vec![], &mut body);
    screen.run(vec![], body)
}

fn context_fixture(
    screen: &mut Screen,
    state: &mut State,
    bar: &Bar,
    data: &Snapshot,
) -> egui::FullOutput {
    let mut body = |ui: &mut Ui| {
        paint(ui, state, bar, data);
    };
    screen.run(vec![], &mut body);
    let original = screen.run(vec![], &mut body);
    let target = Screen::rect_of(&original, "LYNX").expect("quote").center();
    click_frame(screen, target, egui::PointerButton::Secondary, &mut body)
}

#[test]
fn a_right_click_on_a_quote_edits_that_block_and_never_changes_the_chart() {
    for (label, expected) in [
        (tr!("Options"), Action::Edit(4)),
        (tr!("Move left"), Action::Move(4, 0)),
        (tr!("Move right"), Action::Move(4, 2)),
        (tr!("Only when expanded"), Action::ExpandedOnly(4)),
        (tr!("Hide"), Action::HideBlock(4)),
    ] {
        let mut screen = Screen::new(vec2(1100., 520.));
        let data = fixture();
        let mut state = State::default();
        let mut bar = one(Kind::Quotes);
        bar.blocks.insert(0, Block::new(Kind::Date, 3));
        bar.blocks.push(Block::new(Kind::Clock, 5));
        let menu = context_fixture(&mut screen, &mut state, &bar, &data);
        let row = Screen::rect_of(&menu, label)
            .expect("context action")
            .center();
        let mut actions = Vec::new();
        click_frame(&mut screen, row, egui::PointerButton::Primary, |ui| {
            actions.extend(paint(ui, &mut state, &bar, &data));
        });
        assert_eq!(actions, vec![expected]);
    }
}

#[test]
fn more_reaches_collapsed_tools_and_keeps_account_direction_private() {
    let mut screen = Screen::new(vec2(480., 600.));
    let mut state = State::default();
    let mut data = fixture();
    trading(&mut data, true);
    let mut bar = Bar::default();
    bar.group_ranges = false;
    bar.shorten = false;
    let mut frame = |events| {
        screen.run(events, |ui| {
            paint(ui, &mut state, &bar, &data);
        })
    };
    frame(vec![]);
    frame(vec![key(Key::F6), key(Key::End)]);
    frame(vec![key(Key::ArrowLeft)]);
    frame(vec![key(Key::Enter)]);
    frame(vec![]);
    let words = Screen::words(&frame(vec![]));
    assert!(
        words.iter().any(|s| s == tr!("Customize status bar…")),
        "{words:?}"
    );
    assert!(
        words
            .iter()
            .any(|s| s == tr!("Pinned quotes") || s == tr!("Economic events")),
        "{words:?}"
    );
    for secret in ["+$342.10", "+$248.10", "94.00"] {
        assert!(!words.iter().any(|s| s.contains(secret)));
    }
}

pub(super) fn capture(screen: &mut Screen, name: &str, output: egui::FullOutput) {
    let clipped = Screen::truncated_text(&output);
    if !clipped.is_empty() {
        eprintln!("TRUNCATED {name} {clipped:?}");
    }
    screen.save(name, output);
}

pub(super) fn open_for_capture(
    screen: &mut Screen,
    state: &mut State,
    index: Option<usize>,
    draw: impl Fn(&mut Ui, &mut State),
) {
    screen.run(vec![], |ui| draw(ui, state));
    if let Some(index) = index {
        state.focus = Some(index);
    } else {
        // More is immediately before the expand/collapse button.
        screen.run(vec![key(Key::F6), key(Key::End)], |ui| draw(ui, state));
        screen.run(vec![key(Key::ArrowLeft)], |ui| draw(ui, state));
    }
    screen.run(vec![key(Key::Enter)], |ui| draw(ui, state));
}

fn other_states(screen: &mut Screen, prefix: &str) {
    let mut data = fixture();
    let mut state = State::default();
    let context = context_fixture(screen, &mut state, &one(Kind::Quotes), &data);
    assert!(Screen::rect_of(&context, tr!("Options")).is_some());
    capture(screen, &format!("{prefix}-pop-Context"), context);
    egui::Popup::close_all(&screen.ctx);
    for (kind, title, tab) in [
        (Kind::Alerts, "Running", 1),
        (Kind::Alerts, "Paused", 2),
        (Kind::Alerts, "NoAlerts", 0),
        (Kind::Calendar, "Empty", 0),
        (Kind::Calendar, "CalendarError", 0),
        (Kind::Feeds, "Taken", 0),
        (Kind::Quotes, "Lagged", 0),
        (Kind::Watchlist, "ScanNeeded", 0),
        (Kind::Portfolio, "PrivatePortfolio", 0),
        (Kind::Sectors, "Incomplete", 0),
        (Kind::Date, "Overflow", 0),
    ] {
        let mut state = State::default();
        data = fixture();
        let mut bar = one(kind);
        let mut index = Some(0);
        match title {
            "NoAlerts" => data.alerts = Some(Arc::default()),
            "Empty" => data.calendar = Some(Arc::default()),
            "CalendarError" => {
                data.calendar_error = true;
                data.calendar = Some(Arc::default());
            }
            "Taken" => {
                trouble(&mut data);
                data.feeds[0].label = tr!("Live data in use elsewhere");
                data.feeds[0].state = tr!("Live data in use elsewhere").into();
            }
            "Lagged" => {
                let q = &mut data.quotes.get_mut(&4).unwrap()[0];
                q.freshness = Some(crate::model::watchlist::quote::Freshness::Delayed);
                q.delayed = true;
            }
            "ScanNeeded" => {
                data.quotes.clear();
                data.lists_used.insert(
                    4,
                    Coverage {
                        scanned: true,
                        ..Default::default()
                    },
                );
            }
            "PrivatePortfolio" => {
                data.private = true;
                data.apply_privacy();
            }
            "Incomplete" => {
                let quotes = data.quotes.get_mut(&4).unwrap();
                quotes.truncate(1);
                quotes[0].instrument = InstrumentId::new(DataSource::Yahoo, "XLF");
                data.lists_used.insert(
                    4,
                    Coverage {
                        total: 11,
                        up: 1,
                        ..Default::default()
                    },
                );
            }
            "Overflow" => {
                bar = Bar::default();
                bar.shorten = false;
                bar.group_ranges = false;
                for _ in 0..8 {
                    let id = bar.add(Kind::Quotes).unwrap();
                    data.quotes.insert(id, data.quotes[&4].clone());
                }
                index = None;
            }
            _ => {}
        }
        let draw = |ui: &mut Ui, state: &mut State| {
            paint(ui, state, &bar, &data);
        };
        open_for_capture(screen, &mut state, index, draw);
        state.details.tab = tab;
        screen.run(vec![], |ui| draw(ui, &mut state));
        screen.run(vec![], |ui| draw(ui, &mut state));
        let output = screen.run(vec![], |ui| draw(ui, &mut state));
        assert!(
            state
                .popup
                .is_some_and(|p| egui::Popup::is_id_open(&screen.ctx, p)),
            "{prefix} {title}"
        );
        capture(screen, &format!("{prefix}-pop-{title}"), output);
        egui::Popup::close_all(&screen.ctx);
    }
}

/// `DEGENVIEW_BAR_SAMPLE=1` renders the 1600-point contact sheet cases for
/// iteration. The default exercises the full resolution, language and scale matrix.
#[test]
#[ignore = "offline comparison gallery for the status bar and every popover"]
fn bottom_bar_gallery() {
    let Some(dir) = gallery_dir() else {
        return;
    };
    std::fs::create_dir_all(dir).unwrap();
    let sample = std::env::var_os("DEGENVIEW_BAR_SAMPLE").is_some();
    for locale in [
        Locale::ENGLISH,
        Locale::from_tag("de").unwrap(),
        Locale::from_tag("es").unwrap(),
        Locale::from_tag("ru").unwrap(),
        Locale::PSEUDO,
    ] {
        for light in [false, true] {
            for width in [900, 1280, 1600, 2560] {
                for scale in [100, 150, 200] {
                    if sample
                        && (locale != Locale::ENGLISH || light || width != 1600 || scale != 100)
                    {
                        continue;
                    }
                    let filter = std::env::var("DEGENVIEW_BAR_CASE").unwrap_or_default();
                    if !filter.is_empty()
                        && !format!(
                            "{}-{}-{width}-{scale}",
                            locale.tag(),
                            if light { "light" } else { "dark" }
                        )
                        .starts_with(&filter)
                    {
                        continue;
                    }
                    with_locale(locale, || {
                        with_timezone(ChartTimezone::NewYork, || {
                            let prefix = format!(
                                "{}-{}-{width}-{scale}",
                                locale.tag(),
                                if light { "light" } else { "dark" }
                            );
                            let ppp = scale as f32 / 100.;
                            gallery(&prefix, width as f32 / ppp, ppp, light);
                        })
                    });
                }
            }
        }
    }
}

pub(super) fn screen(width: f32, h: f32, scale: f32, light: bool) -> Screen {
    let mut screen = Screen::new(vec2(width, h));
    theme::apply(
        &screen.ctx,
        if light {
            theme::AppTheme::Light
        } else {
            theme::AppTheme::Dark
        },
    );
    // Screen's initial 2x setting is deferred until its first frame.
    screen.run(vec![], |_| {});
    screen.ctx.set_pixels_per_point(scale);
    screen.run(vec![], |_| {});
    assert!((screen.ctx.pixels_per_point() - scale).abs() < 0.001);
    screen
}

fn gallery(prefix: &str, width: f32, scale: f32, light: bool) {
    let mut strips = screen(width, 54., scale, light);
    let mut data = fixture();
    let mut bar = Bar::default();
    let mut state = State::default();
    for mode in [
        "regular", "closed", "paper", "private", "delayed", "trouble", "forced", "replay",
        "simple", "trading", "long", "markets", "note", "orders", "loading", "stale",
    ] {
        match mode {
            "closed" => {
                data.now += 6 * 3_600_000;
                let hours = Hours::Regular(Grid::UsEquities);
                data.focus.as_mut().unwrap().timeline =
                    Some((hours, Arc::new(hours.timeline(data.now))));
                Arc::make_mut(data.calendar.as_mut().unwrap())
                    .iter_mut()
                    .for_each(|e| e.at_ms += 18 * 3_600_000);
                data.feeds[0].at = Some(data.now - 1000);
            }
            "paper" => {
                data = fixture();
                trading(&mut data, false);
            }
            "private" => trading(&mut data, true),
            "delayed" => {
                data = fixture();
                let q = &mut data.quotes.get_mut(&4).unwrap()[0];
                q.delayed = true;
                q.freshness = Some(crate::model::watchlist::quote::Freshness::Delayed);
            }
            "trouble" => {
                data = fixture();
                trouble(&mut data);
            }
            "forced" => bar.hidden = true,
            "replay" => {
                bar = Bar::default();
                data = fixture();
                replay(&mut data);
                data.quotes.clear();
                data.alerts = None;
                data.companies.clear();
                data.calendar = None;
            }
            "simple" => {
                data = fixture();
                bar = Bar::preset(Preset::Simple);
            }
            "trading" => {
                trading(&mut data, false);
                bar = Bar::preset(Preset::Trading);
            }
            "long" => bar = Bar::preset(Preset::LongTerm),
            "markets" => bar = Bar::preset(Preset::Markets),
            "note" => {
                data = fixture();
                bar = one(Kind::Note);
                data.note = Some("ALDR 125.00 – 126.50".into());
            }
            "orders" => {
                data = fixture();
                trading(&mut data, false);
                bar = one(Kind::Positions);
            }
            "loading" => {
                data = fixture();
                bar = Bar::default();
                data.feeds[0].at = None;
                data.feeds[0].label = tr!("Waiting for data");
                data.calendar = None;
                data.alerts = None;
                data.quotes.clear();
            }
            "stale" => {
                data = fixture();
                trouble(&mut data);
                data.feeds[0].label = tr!("Stale");
            }
            _ => (),
        }
        let sample = data.quotes.get(&4).cloned().unwrap_or_default();
        for b in &bar.blocks {
            if matches!(
                b.kind,
                Kind::Quotes | Kind::Sectors | Kind::Watchlist | Kind::Breadth
            ) && mode != "replay"
            {
                data.quotes.insert(b.id, sample.clone());
                if matches!(b.kind, Kind::Breadth | Kind::Watchlist) {
                    data.lists_used.insert(
                        b.id,
                        Coverage {
                            total: 5,
                            up: 3,
                            down: 2,
                            at: Some(NOW - 1000),
                            ..Default::default()
                        },
                    );
                }
            }
        }
        let output = strips.run(vec![], |ui| {
            paint(ui, &mut state, &bar, &data);
        });
        capture(&mut strips, &format!("{prefix}-{mode}"), output);
    }
    let mut screen = screen(width, 640., scale, light);
    data = fixture();
    trading(&mut data, false);
    replay(&mut data);
    data.headlines = Some(vec![news_row()].into());
    let original = data.quotes[&4].clone();
    for kind in Kind::ALL
        .into_iter()
        .filter(|&k| k != Kind::Note)
        .map(Some)
        .chain([None, Some(Kind::Feeds), Some(Kind::Profit)])
    {
        let mut state = State::default();
        let title = match kind {
            None => {
                trouble(&mut data);
                "More".to_owned()
            }
            Some(Kind::Feeds) if data.feeds[0].trouble => "Disconnected".into(),
            Some(Kind::Profit) if data.feeds[0].trouble => {
                trading(&mut data, true);
                "Masked".into()
            }
            Some(k) => format!("{k:?}"),
        };
        data.quotes.insert(4, original.clone());
        data.lists_used.clear();
        if matches!(kind, Some(Kind::Watchlist | Kind::Breadth)) {
            for q in data.quotes.get_mut(&4).unwrap() {
                q.freshness = None;
                q.as_of = Some(NOW - 60_000);
                q.spark.clear();
                q.change = None;
                q.delayed = true;
            }
            data.lists_used.insert(
                4,
                Coverage {
                    total: 80,
                    up: 41,
                    down: 32,
                    unchanged: 1,
                    at: Some(NOW - 60000),
                    scanned: true,
                },
            );
        }
        if kind == Some(Kind::Sectors) {
            data.lists_used.insert(
                4,
                Coverage {
                    total: 11,
                    up: 7,
                    down: 4,
                    at: Some(NOW - 1_000),
                    ..Default::default()
                },
            );
            data.quotes.insert(
                4,
                [
                    "XLB", "XLC", "XLE", "XLF", "XLI", "XLK", "XLP", "XLRE", "XLU", "XLV", "XLY",
                ]
                .iter()
                .zip(original.iter().cycle())
                .map(|(&ticker, q)| Quote {
                    instrument: InstrumentId::new(DataSource::Yahoo, ticker),
                    ..q.clone()
                })
                .collect(),
            );
        }
        let mut bar = one(kind.unwrap_or(Kind::Date));
        let block = &mut bar.blocks[0];
        block.side = Side::Right;
        if kind == Some(Kind::Ranges) {
            block.side = Side::Left;
        }
        let index = match kind {
            Some(Kind::Scale) => Some(if width >= 270. { 3 } else { 1 }),
            Some(Kind::Ranges) => Some(1),
            None => None,
            _ => Some(0),
        };
        let draw = |ui: &mut Ui, state: &mut State| {
            if kind == Some(Kind::Ranges) {
                let mut rect = ui.max_rect();
                rect.set_width(190.);
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                paint(&mut child, state, &bar, &data);
            } else {
                paint(ui, state, &bar, &data);
            }
        };
        open_for_capture(&mut screen, &mut state, index, draw);
        for _ in 0..2 {
            screen.run(vec![], |ui| draw(ui, &mut state));
        }
        let output = screen.run(vec![], |ui| draw(ui, &mut state));
        assert!(
            state
                .popup
                .is_some_and(|id| egui::Popup::is_id_open(&screen.ctx, id)),
            "No popover for {prefix} {title}"
        );
        capture(&mut screen, &format!("{prefix}-pop-{title}"), output);
        egui::Popup::close_all(&screen.ctx);
    }
    other_states(&mut screen, prefix);
    data = fixture();
    let mut settings = Settings::default();
    settings.library.shared.get_mut(4).unwrap().picks = data.lists[0].2[..2].to_vec();
    for page in 0..10 {
        let mut state = State::default();
        state.edit(4);
        let edit = state.editor.as_mut().unwrap();
        edit.gallery = page == 3;
        edit.page = if page > 3 { 1 } else { page % 3 };
        if page >= 4 {
            let kind = [
                Kind::Holdings,
                Kind::Watchlist,
                Kind::Sectors,
                Kind::World,
                Kind::Note,
                Kind::Sessions,
            ][(page - 4) as usize];
            settings.library.shared = one(kind);
            settings.library.shared.blocks[0].expanded_only = kind == Kind::Holdings;
            data.note = Some("ALDR 125.00 – 126.50".into());
        }
        for n in 0..4 {
            let output = screen.run(vec![], |ui| {
                state.editor(
                    ui.ctx(),
                    egui::Id::unique("customize"),
                    1,
                    Some(2),
                    &settings,
                    &data,
                );
            });
            if n == 3 {
                capture(&mut screen, &format!("{prefix}-edit-{page}"), output);
            }
        }
    }
}

#[test]
#[ignore = "warm frame timings for an optimized build, no IO"]
fn bottom_bar_cost() {
    let mut screen = screen(1600., 42., 1., false);
    let mut data = fixture();
    let mut state = State::default();
    let bar = Bar::default();
    let mut elapsed = Vec::with_capacity(4000);
    for n in 0..4100 {
        data.now += 17;
        if n % 30 == 0 {
            data.quotes.get_mut(&4).unwrap()[0].last = Some(35.0 + n as f64 / 10000.);
        }
        screen.run(vec![], |ui| {
            let start = std::time::Instant::now();
            std::hint::black_box(paint(ui, &mut state, &bar, &data));
            if n >= 100 {
                elapsed.push(start.elapsed().as_nanos() as u64);
            }
        });
    }
    elapsed.sort_unstable();
    let mean = elapsed.iter().sum::<u64>() as f64 / elapsed.len() as f64 / 1000.;
    eprintln!(
        "{} warm frames, mean {mean:.2} µs, median {} µs, p95 {} µs, p99 {} µs",
        elapsed.len(),
        elapsed[elapsed.len() / 2] / 1000,
        elapsed[elapsed.len() * 95 / 100] / 1000,
        elapsed[elapsed.len() * 99 / 100] / 1000
    );
}
