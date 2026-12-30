use super::appearance::{
    PRICE_SAMPLES, decimals_hint, price_axis, scale_hint, small_prices_hint, time_axis,
    time_format_hint,
};
use super::scripts::{RowEvent, action_for};
use super::*;
use crate::model::chart::price_format::MAX_DECIMALS;
use crate::model::chart::price_scale::PriceScaleMode;
use crate::model::pine::command::{NewScript, ScriptCommand};
use crate::model::pine::script::{LocalScript, ScriptType};
use crate::model::{
    DateFormat, IndicatorConfig, MomentFormat, PriceFormat, SmallPrices, TimeFormat,
};
use crate::store::SharedStore;
use crate::store::Store;
use crate::ui::chart::card::ChartCard;
use crate::ui::pine::script_catalog;
use eframe::egui;
use local_charts_market_core::DataSource;
use std::sync::Arc;
use std::sync::Mutex;

fn test_store() -> SharedStore {
    Arc::new(Mutex::new(Store::open_in_memory().expect("open")))
}

fn draw(state: &mut ChartSettingsState, card: &mut ChartCard, indicators: &mut IndicatorConfig) {
    draw_in(&egui::Context::default(), state, card, indicators);
}

fn draw_in(
    ctx: &egui::Context,
    state: &mut ChartSettingsState,
    card: &mut ChartCard,
    indicators: &mut IndicatorConfig,
) {
    let store = test_store();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = show(
                ui.ctx(),
                state,
                ChartSettingsContext {
                    preview: Default::default(),
                    title: "BTC/USDT",
                    symbol: "BTCUSDT",
                    source: DataSource::Binance,
                    indicators,
                    card,
                    scale_mode: PriceScaleMode::Regular,
                    scale_inverted: false,
                    store: &store,
                    event_data: EventData::default(),
                },
            );
        });
        output.textures_delta.clear();
    }
}

#[test]
fn a_covered_chart_settings_sheet_waits_for_its_own_escape() {
    let store = test_store();
    let mut card = ChartCard::default();
    let mut state = ChartSettingsState::default();
    let mut indicators = IndicatorConfig::default();
    sheet::under_another_sheet("min-chart-settings", egui::vec2(960.0, 620.0), |ctx| {
        assert!(
            show(
                ctx,
                &mut state,
                ChartSettingsContext {
                    preview: Default::default(),
                    title: "BTC/USDT",
                    symbol: "BTCUSDT",
                    source: DataSource::Binance,
                    indicators: &mut indicators,
                    card: &mut card,
                    scale_mode: PriceScaleMode::Regular,
                    scale_inverted: false,
                    store: &store,
                    event_data: EventData::default()
                }
            )
            .is_none()
        );
    });
}

#[test]
fn coinmarketcap_charts_offer_only_the_pages_that_apply_to_them() {
    assert_eq!(
        Tab::for_market(DataSource::CoinMarketCap, "AAPL"),
        [Tab::Appearance, Tab::Scales, Tab::Canvas]
    );
    // A prediction market draws a line: there is nothing for a script to run over.
    assert!(!Tab::for_market(DataSource::Polymarket, "AAPL").contains(&Tab::Scripts));
    assert!(!Tab::for_market(DataSource::Kalshi, "AAPL").contains(&Tab::Scripts));
}

#[test]
fn the_events_page_is_offered_to_us_stocks_and_to_markets_of_currencies() {
    for source in [
        DataSource::Ibkr,
        DataSource::Schwab,
        DataSource::Massive,
        DataSource::Yahoo,
        DataSource::Alpaca,
    ] {
        assert_eq!(Tab::for_market(source, "AAPL"), &Tab::ALL, "{source:?}");
    }
    for (source, symbol, offered) in [
        (DataSource::Binance, "BTCUSDT", true),
        (DataSource::Oanda, "SPX500_USD", true),
        (DataSource::CryptoCap, "TOTAL", true),
        (DataSource::Yahoo, "^GSPC", true),
        (DataSource::Deriv, "R_75", false),
        (DataSource::Polymarket, "1", false),
    ] {
        let tabs = Tab::for_market(source, symbol);
        assert_eq!(tabs.contains(&Tab::Events), offered, "{source:?} {symbol}");
    }
}

fn missing_event_sources() -> EventData {
    use degenview_fundamentals::{Error, Provider};
    let failed = |reason| EventStatus::Failed {
        reason,
        cached: false,
    };
    let actions = failed(Error::MissingCredentials(Provider::Alpaca));
    EventData {
        earnings: failed(Error::MissingContact),
        dividends: actions.clone(),
        splits: actions,
        economic: EventStatus::Waiting,
    }
}

#[test]
fn event_setup_links_open_each_missing_source_once_on_an_ibkr_chart() {
    use crate::ui::render_tests::Clicker;
    let mut screen = Clicker::new(egui::vec2(900.0, 860.0));
    let store = test_store();
    let mut state = ChartSettingsState {
        tab: Tab::Events,
        ..Default::default()
    };
    let mut indicators = IndicatorConfig::default();
    let mut card = ChartCard::default();
    let mut actions = Vec::new();
    {
        let mut body = |ui: &mut egui::Ui| {
            actions.extend(show(
                ui.ctx(),
                &mut state,
                ChartSettingsContext {
                    preview: Default::default(),
                    title: "AAPL · IBKR",
                    symbol: "AAPL",
                    source: DataSource::Ibkr,
                    indicators: &mut indicators,
                    card: &mut card,
                    scale_mode: PriceScaleMode::Regular,
                    scale_inverted: false,
                    store: &store,
                    event_data: missing_event_sources(),
                },
            ));
        };
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut body);
        }
        screen.save("events-settings-setup", &mut body);
        for link in ["Set up SEC EDGAR", "Set up Alpaca"] {
            assert_eq!(screen.rects_of(link).len(), 1, "{link}");
            screen.click_text(link, &mut body);
        }
    }
    assert_eq!(
        actions,
        [
            ChartSettingsAction::OpenSecSettings,
            ChartSettingsAction::OpenAlpacaSettings
        ]
    );
    assert_eq!(
        card.appearance().canvas.events,
        crate::model::chart::events::EventMarkers::default()
    );
}

#[test]
fn disabled_sources_and_provider_failures_do_not_ask_for_an_unrelated_login() {
    use crate::ui::render_tests::Clicker;
    use degenview_fundamentals::{Error, Provider};
    let mut screen = Clicker::new(egui::vec2(900.0, 860.0));
    let store = test_store();
    let mut state = ChartSettingsState {
        tab: Tab::Events,
        ..Default::default()
    };
    let mut indicators = IndicatorConfig::default();
    let mut card = ChartCard::default();
    card.appearance_mut().canvas.events.earnings = false;
    let mut data = missing_event_sources();
    data.dividends = EventStatus::Failed {
        reason: Error::Network {
            provider: Provider::Alpaca,
            detail: "private network detail".into(),
        },
        cached: true,
    };
    data.splits = EventStatus::Empty;
    let mut body = |ui: &mut egui::Ui| {
        let _ = show(
            ui.ctx(),
            &mut state,
            ChartSettingsContext {
                preview: Default::default(),
                title: "AAPL",
                symbol: "AAPL",
                source: DataSource::Yahoo,
                indicators: &mut indicators,
                card: &mut card,
                scale_mode: PriceScaleMode::Regular,
                scale_inverted: false,
                store: &store,
                event_data: data.clone(),
            },
        );
    };
    for _ in 0..4 {
        screen.frame(Vec::new(), &mut body);
    }
    let words = screen.words().join(" ");
    assert!(words.contains("Cached") && words.contains("No events"));
    assert!(words.contains("Alpaca could not be reached."));
    assert!(!words.contains("private network detail"));
    assert!(!words.contains("Set up SEC EDGAR") && !words.contains("Set up Alpaca"));
}

#[test]
fn the_sheet_draws_each_page_empty_and_with_scripts() {
    let mut state = ChartSettingsState::default();
    let mut card = ChartCard::default();
    let mut indicators = IndicatorConfig::default();
    for tab in Tab::ALL {
        state.tab = tab;
        draw(&mut state, &mut card, &mut indicators);
    }
    card.add_pine_instance(
        None,
        "RSI",
        "//@version=6\nindicator(\"x\")\nlen = input.int(14)\nplot(close)\n",
    );
    card.add_pine_instance(
        None,
        "Strat",
        "//@version=6\nstrategy(\"s\")\nplot(close)\n",
    );
    card.set_pine_visible(2, false);
    state.tab = Tab::Scripts;
    draw(&mut state, &mut card, &mut indicators);
}

#[test]
fn the_compare_page_lists_every_market_however_many_and_says_what_is_wrong_with_one() {
    use crate::model::overlay::OverlayList;
    use crate::model::overlay::feed::{OverlayFeed, OverlayStatus};
    let main = local_charts_market_core::InstrumentId::new(DataSource::Binance, "BTCUSDT");
    let mut list = OverlayList::new();
    let mut feeds = Vec::new();
    for n in 0..40 {
        list.add(
            &main,
            local_charts_market_core::InstrumentId::new(DataSource::Binance, format!("S{n}USDT")),
            None,
        );
        feeds.push(OverlayFeed::empty(match n {
            3 => OverlayStatus::Error("no such market".into()),
            4 => OverlayStatus::Blocked("Same market as the chart".into()),
            _ => OverlayStatus::Ready,
        }));
    }
    let mut card = ChartCard::default();
    card.set_overlays(list, feeds, 1, DataSource::Binance, "BTCUSDT");
    let mut state = ChartSettingsState {
        tab: Tab::Overlays,
        ..ChartSettingsState::default()
    };
    let mut indicators = IndicatorConfig::default();
    let ctx = egui::Context::default();
    let store = test_store();
    let mut texts = Vec::new();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = show(
                ui.ctx(),
                &mut state,
                ChartSettingsContext {
                    preview: Default::default(),
                    title: "BTC/USDT",
                    symbol: "BTCUSDT",
                    source: DataSource::Binance,
                    indicators: &mut indicators,
                    card: &mut card,
                    scale_mode: PriceScaleMode::Percent,
                    scale_inverted: false,
                    store: &store,
                    event_data: EventData::default(),
                },
            );
        });
        texts.clear();
        fn walk(shape: &egui::Shape, texts: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => texts.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, texts)),
                _ => {}
            }
        }
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts);
        }
        output.textures_delta.clear();
    }
    let has = |needle: &str| texts.iter().any(|text| text.contains(needle));
    assert!(has("40 markets"), "{texts:?}");
    assert!(has("Add symbol"));
    assert!(has("S0USDT"));
    assert!(has("Couldn't load: no such market"));
    assert!(has("Same market as the chart"));
}

fn library() -> Vec<LocalScript> {
    use crate::ui::pine::script_catalog::sample;
    (0..9)
        .map(|i| {
            sample(
                &i.to_string(),
                &format!("Script {i}"),
                if i % 3 == 0 {
                    ScriptType::Strategy
                } else {
                    ScriptType::Indicator
                },
            )
        })
        .collect()
}

#[test]
fn the_scripts_page_lists_saved_scripts_with_and_without_a_search_field() {
    let ctx = egui::Context::default();
    let mut state = ChartSettingsState {
        tab: Tab::Scripts,
        ..ChartSettingsState::default()
    };
    let mut card = ChartCard::default();
    let mut indicators = IndicatorConfig::default();
    script_catalog::publish(&ctx, library());
    draw_in(&ctx, &mut state, &mut card, &mut indicators);
    // One script on the chart moves out of "Available"; a search narrows both lists.
    let saved = script_catalog::scripts(&ctx);
    card.add_pine_instance(Some(saved[0].id.clone()), &saved[0].name, &saved[0].source);
    state.script_query = "script 4".to_owned();
    draw_in(&ctx, &mut state, &mut card, &mut indicators);
    state.script_query = "nothing like it".to_owned();
    draw_in(&ctx, &mut state, &mut card, &mut indicators);
    // A short library has no search field, and a stale query must not hide its rows.
    script_catalog::publish(&ctx, library().into_iter().take(2).collect());
    draw_in(&ctx, &mut state, &mut card, &mut indicators);
    assert!(state.script_query.is_empty());
}

#[test]
fn each_row_asks_for_the_change_it_names() {
    let script = Arc::new(crate::ui::pine::script_catalog::sample(
        "abc",
        "Squeeze",
        ScriptType::Indicator,
    ));
    let mut card = ChartCard::default();
    let id = card.add_pine_instance(Some("abc".into()), "Squeeze", "plot(close)");
    let instances = card.pine_instances().to_vec();
    assert_eq!(
        action_for(&instances, RowEvent::Enable(script.clone())),
        Some(ChartSettingsAction::AddScript(NewScript::new(
            Some(script.id.clone()),
            &script.name,
            &script.source,
        )))
    );
    assert_eq!(
        action_for(&instances, RowEvent::ToggleVisible(id)),
        Some(ChartSettingsAction::Script(ScriptCommand::show(id, false)))
    );
    assert_eq!(
        action_for(&instances, RowEvent::Duplicate(id)),
        Some(ChartSettingsAction::AddScript(NewScript::another(
            &instances[0]
        )))
    );
    assert_eq!(
        action_for(&instances, RowEvent::Remove(id)),
        Some(ChartSettingsAction::Script(ScriptCommand::Remove(id)))
    );
    assert_eq!(action_for(&instances, RowEvent::ToggleVisible(99)), None);
}

#[test]
fn the_price_axis_hints_say_what_each_choice_does() {
    assert!(decimals_hint(None).contains("Picks the precision"));
    assert_eq!(
        decimals_hint(Some(1)),
        "Shows 1 decimal place on the price axis."
    );
    assert_eq!(
        decimals_hint(Some(0)),
        "Shows 0 decimal places on the price axis."
    );
    assert_eq!(
        decimals_hint(Some(MAX_DECIMALS)),
        "Shows 12 decimal places on the price axis."
    );
    for style in SmallPrices::ALL {
        let hint = small_prices_hint(style);
        assert!(hint.contains("0.001") && !hint.contains("  "), "{hint}");
    }
    assert!(small_prices_hint(SmallPrices::ZeroCount).contains(SmallPrices::ZeroCount.example()));
}

#[test]
fn the_example_prices_follow_the_chosen_format() {
    let write = |format: PriceFormat| PRICE_SAMPLES.map(|(_, price)| format.format(price));
    assert_eq!(write(PriceFormat::AUTO), ["67,432", "0.1235", "0.0₅278"]);
    let pinned = PriceFormat {
        decimals: Some(2),
        small: SmallPrices::Decimals,
        in_units: false,
    };
    assert_eq!(write(pinned), ["67,432.19", "0.12", "0.00"]);
}

fn shape_text(shape: &egui::Shape, out: &mut String) {
    match shape {
        egui::Shape::Text(text) => {
            out.push_str(text.galley.text());
            out.push('\n');
        }
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| shape_text(shape, out)),
        _ => {}
    }
}

/// Every piece of text the Appearance page draws for a chart from `source`.
fn appearance_text(source: DataSource) -> String {
    let ctx = egui::Context::default();
    let store = test_store();
    let mut state = ChartSettingsState {
        tab: Tab::Appearance,
        ..ChartSettingsState::default()
    };
    let mut card = ChartCard::default();
    let mut indicators = IndicatorConfig::default();
    let mut text = String::new();
    for _ in 0..2 {
        text.clear();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = show(
                ui.ctx(),
                &mut state,
                ChartSettingsContext {
                    preview: Default::default(),
                    title: "Chart",
                    symbol: "SYM",
                    source,
                    indicators: &mut indicators,
                    card: &mut card,
                    scale_mode: PriceScaleMode::Regular,
                    scale_inverted: false,
                    store: &store,
                    event_data: EventData::default(),
                },
            );
        });
        for clipped in &output.shapes {
            shape_text(&clipped.shape, &mut text);
        }
        output.textures_delta.clear();
    }
    text
}

#[test]
fn the_time_format_hints_say_what_each_choice_does() {
    let time_hints: Vec<&str> = TimeFormat::ALL.into_iter().map(time_format_hint).collect();
    for (index, hint) in time_hints.iter().enumerate() {
        assert!(!hint.is_empty());
        assert!(time_hints.iter().skip(index + 1).all(|other| other != hint));
    }
}

/// Everything the Time axis section writes for `format`, and what it asked to change.
fn time_axis_text(format: MomentFormat) -> (String, Option<MomentFormat>) {
    let ctx = egui::Context::default();
    let mut text = String::new();
    let mut picked = None;
    for _ in 0..2 {
        text.clear();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            picked = time_axis(ui, format);
        });
        for clipped in &output.shapes {
            shape_text(&clipped.shape, &mut text);
        }
        output.textures_delta.clear();
    }
    (text, picked)
}

#[test]
fn the_time_axis_section_names_its_choices_and_shows_the_example() {
    let (text, picked) = time_axis_text(MomentFormat::DEFAULT);
    for words in [
        "Time axis",
        "Day of week on labels",
        "Date format",
        "Time format",
        time_format_hint(TimeFormat::Hour24),
        TimeFormat::Hour24.label(),
        "22:13",
        "Fri 04 Dec '26",
    ] {
        assert!(text.contains(words), "{words}: {text}");
    }
    assert_eq!(picked, None, "drawing the section picks nothing");
}

#[test]
fn the_time_axis_example_follows_the_date_and_the_weekday() {
    let slashes = MomentFormat {
        date: Some(DateFormat::YearMonthDaySlash),
        ..MomentFormat::DEFAULT
    };
    let (with_weekday, _) = time_axis_text(slashes);
    assert!(with_weekday.contains("Fri 2026/12/04"), "{with_weekday}");
    let (without, _) = time_axis_text(MomentFormat {
        weekday: false,
        ..slashes
    });
    assert!(without.contains("2026/12/04"), "{without}");
    assert!(!without.contains("Fri 2026/12/04"), "{without}");
}

#[test]
fn the_price_axis_section_names_the_scale_and_says_what_each_mode_reads() {
    let hints: Vec<&str> = PriceScaleMode::ALL.into_iter().map(scale_hint).collect();
    for (index, hint) in hints.iter().enumerate() {
        assert!(!hint.is_empty());
        assert!(hints.iter().skip(index + 1).all(|other| other != hint));
    }
    for mode in PriceScaleMode::ALL {
        let ctx = egui::Context::default();
        let mut card = ChartCard::default();
        let mut text = String::new();
        let mut picked = Some(ChartSettingsAction::SetScaleMode(PriceScaleMode::Regular));
        for _ in 0..2 {
            text.clear();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                picked = price_axis(ui, &mut card, mode, false);
            });
            for clipped in &output.shapes {
                shape_text(&clipped.shape, &mut text);
            }
            output.textures_delta.clear();
        }
        assert!(text.contains("Scale"), "{mode:?}: {text}");
        assert!(text.contains(scale_hint(mode)), "{mode:?}: {text}");
        assert_eq!(picked, None, "drawing the section picks nothing");
    }
}

#[test]
fn a_candle_chart_has_one_set_of_colours_and_a_line_chart_keeps_its_own() {
    let candles = appearance_text(DataSource::Binance);
    assert!(candles.contains("Chart type") && candles.contains("Preview"));
    // Rows below the fold are culled in a small test window, so look at the first one.
    assert!(
        candles.contains("Body"),
        "the type's own settings: {candles}"
    );
    assert!(!candles.contains("Bullish candle") && !candles.contains("Bearish candle"));
    assert!(!candles.contains("Reset Colors"));
    let line = appearance_text(DataSource::CoinMarketCap);
    assert!(line.contains("Line up") && line.contains("Reset Colors"));
    assert!(!line.contains("Chart type"));
}

#[test]
#[ignore = "writes chart sheet images for review"]
fn gallery_of_chart_settings() {
    use super::appearance::AxisPage;
    use crate::ui::render_tests::{Screen, gallery_dir};
    if gallery_dir().is_none() {
        return;
    }
    for (name, tab, axis, w, h) in [
        ("look", Tab::Appearance, AxisPage::Price, 1000., 760.),
        ("narrow", Tab::Appearance, AxisPage::Price, 496., 680.),
        ("status", Tab::StatusLine, AxisPage::Price, 1000., 760.),
        ("indicators", Tab::Indicators, AxisPage::Price, 1000., 760.),
        ("price", Tab::Scales, AxisPage::Price, 1000., 760.),
        ("labels", Tab::Scales, AxisPage::Labels, 1000., 760.),
        ("time", Tab::Scales, AxisPage::Time, 1000., 760.),
        ("canvas", Tab::Canvas, AxisPage::Price, 1000., 760.),
        ("events", Tab::Events, AxisPage::Price, 1000., 760.),
        ("small", Tab::Indicators, AxisPage::Price, 376., 520.),
    ] {
        let mut screen = Screen::new(egui::vec2(w, h));
        let mut state = ChartSettingsState {
            tab,
            axis,
            ..Default::default()
        };
        let mut card = ChartCard::default();
        let mut indicators = IndicatorConfig {
            visible_volume_profile: true,
            show_volume: true,
            ..Default::default()
        };
        let mut last = None;
        let store = test_store();
        for _ in 0..4 {
            last = Some(screen.run(Vec::new(), |ui| {
                let _ = show(
                    ui.ctx(),
                    &mut state,
                    ChartSettingsContext {
                        preview: Default::default(),
                        title: "NVDA",
                        symbol: "NVDA",
                        source: DataSource::Ibkr,
                        indicators: &mut indicators,
                        card: &mut card,
                        scale_mode: PriceScaleMode::Regular,
                        scale_inverted: false,
                        store: &store,
                        event_data: missing_event_sources(),
                    },
                );
            }));
        }
        screen.save(&format!("sheet-{name}"), last.unwrap());
    }
}

/// The Scripts page as a picture. Run by hand with `DEGENVIEW_GALLERY_DIR` set.
#[test]
#[ignore = "writes images for a person to look at"]
fn gallery_of_the_scripts_page() {
    use crate::ui::render_tests::{Screen, gallery_dir};
    if gallery_dir().is_none() {
        return;
    }
    for (name, typed, applied) in [
        ("scripts-page", "", 2),
        ("scripts-page-search", "sq", 2),
        ("scripts-page-none", "", 0),
    ] {
        let mut screen = Screen::new(egui::vec2(820.0, 780.0));
        script_catalog::publish(&screen.ctx, library());
        let mut state = ChartSettingsState {
            tab: Tab::Scripts,
            script_query: typed.to_owned(),
            ..ChartSettingsState::default()
        };
        let mut card = ChartCard::default();
        let saved = script_catalog::scripts(&screen.ctx);
        for script in saved.iter().take(applied) {
            card.add_pine_instance(Some(script.id.clone()), &script.name, &script.source);
        }
        if applied > 1 {
            card.set_pine_visible(2, false);
        }
        let mut indicators = IndicatorConfig::default();
        let store = test_store();
        let mut last = None;
        for _ in 0..4 {
            last = Some(screen.run(Vec::new(), |ui| {
                let _ = show(
                    ui.ctx(),
                    &mut state,
                    ChartSettingsContext {
                        preview: Default::default(),
                        title: "BTC/USDT",
                        symbol: "BTCUSDT",
                        source: DataSource::Binance,
                        indicators: &mut indicators,
                        card: &mut card,
                        scale_mode: PriceScaleMode::Regular,
                        scale_inverted: false,
                        store: &store,
                        event_data: EventData::default(),
                    },
                );
            }));
        }
        screen.save(name, last.expect("a frame"));
    }
}

/// A card comparing `count` markets, a few of them in trouble, for the Compare page's pictures.
fn card_with_overlays(count: usize) -> ChartCard {
    use crate::model::overlay::feed::{OverlayFeed, OverlayStatus};
    use crate::model::overlay::{OverlayCommand, OverlayList, ScaleChoice};
    let main = local_charts_market_core::InstrumentId::new(DataSource::Binance, "BTCUSDT");
    let names = [
        "ETHUSDT",
        "SOLUSDT",
        "BNBUSDT",
        "DOGEUSDT",
        "XRPUSDT",
        "ADAUSDT",
        "AVAXUSDT",
        "LINKUSDT",
        "DOTUSDT",
        "MATICUSDT",
        "LTCUSDT",
        "ATOMUSDT",
    ];
    let mut list = OverlayList::new();
    for n in 0..count {
        let name = names
            .get(n)
            .map_or_else(|| format!("COIN{n}USDT"), |name| (*name).to_owned());
        list.add(
            &main,
            local_charts_market_core::InstrumentId::new(DataSource::Binance, name),
            None,
        );
    }
    let ids: Vec<_> = list.iter().map(|overlay| overlay.id).collect();
    if let Some(id) = ids.get(3) {
        list.apply(OverlayCommand::SetScale(*id, ScaleChoice::Own));
    }
    if let Some(id) = ids.get(4) {
        list.apply(OverlayCommand::SetScale(
            *id,
            ScaleChoice::SharedWith(ids[3]),
        ));
    }
    if let Some(id) = ids.get(1) {
        list.apply(OverlayCommand::SetVisible(*id, false));
    }
    let feeds = list
        .iter()
        .enumerate()
        .map(|(n, _)| {
            let mut feed = OverlayFeed::empty(match n {
                2 => OverlayStatus::Error("HTTP 429: rate limited".into()),
                5 => OverlayStatus::Loading,
                6 => OverlayStatus::Queued,
                7 => OverlayStatus::Blocked("Same market as the chart".into()),
                _ => OverlayStatus::Ready,
            });
            feed.candles = std::sync::Arc::new(vec![local_charts_market_core::Kline {
                open_time: 0,
                close_time: 1,
                open: 1.0,
                high: 1.0,
                low: 1.0,
                close: 100.0 / (n as f64 + 1.0),
                volume: 1.0,
            }]);
            feed
        })
        .collect();
    let mut card = ChartCard::default();
    card.set_overlays(list, feeds, 1, DataSource::Binance, "BTCUSDT");
    card
}

/// The Compare page as a picture. Run by hand with `DEGENVIEW_GALLERY_DIR` set.
#[test]
#[ignore = "writes images for a person to look at"]
fn gallery_of_the_compare_page() {
    use crate::ui::render_tests::{Screen, gallery_dir};
    if gallery_dir().is_none() {
        return;
    }
    for (name, count, mode) in [
        ("compare-empty", 0, PriceScaleMode::Percent),
        ("compare-few", 3, PriceScaleMode::Percent),
        ("compare-regular", 2, PriceScaleMode::Regular),
        ("compare-many", 12, PriceScaleMode::Percent),
    ] {
        let mut screen = Screen::new(egui::vec2(820.0, 860.0));
        let mut state = ChartSettingsState {
            tab: Tab::Overlays,
            ..ChartSettingsState::default()
        };
        let mut card = card_with_overlays(count);
        let mut indicators = IndicatorConfig::default();
        let store = test_store();
        let mut last = None;
        for _ in 0..4 {
            last = Some(screen.run(Vec::new(), |ui| {
                let _ = show(
                    ui.ctx(),
                    &mut state,
                    ChartSettingsContext {
                        preview: Default::default(),
                        title: "BTC/USDT",
                        symbol: "BTCUSDT",
                        source: DataSource::Binance,
                        indicators: &mut indicators,
                        card: &mut card,
                        scale_mode: mode,
                        scale_inverted: false,
                        store: &store,
                        event_data: EventData::default(),
                    },
                );
            }));
        }
        screen.save(name, last.expect("a frame"));
    }
}

/// Every page of the chart settings in the pseudo-locale, in both appearances: the headings,
/// descriptions, hints and controls all go through `tr!`, and the longer text still fits.
/// `DEGENVIEW_GALLERY_DIR=<dir>` writes the pictures.
#[test]
fn every_page_draws_in_the_pseudo_locale() {
    use crate::i18n::{Locale, with_locale};
    use crate::ui::chart::painted_text;
    use crate::ui::render_tests::{Screen, gallery_dir};

    let _theme = crate::ui::theme::RestoreDefaultTheme;
    for (theme_name, app_theme) in [
        ("dark", crate::ui::theme::AppTheme::Dark),
        ("light", crate::ui::theme::AppTheme::Light),
    ] {
        for (name, tab) in [
            ("indicators", Tab::Indicators),
            ("scripts", Tab::Scripts),
            ("compare", Tab::Overlays),
            ("appearance", Tab::Appearance),
            ("scales", Tab::Scales),
            ("status", Tab::StatusLine),
            ("canvas", Tab::Canvas),
        ] {
            let mut screen = Screen::new(egui::vec2(820.0, 900.0));
            crate::ui::theme::apply(&screen.ctx, app_theme);
            script_catalog::publish(&screen.ctx, library());
            let mut state = ChartSettingsState {
                tab,
                ..ChartSettingsState::default()
            };
            let mut card = card_with_overlays(if tab == Tab::Overlays { 3 } else { 0 });
            let mut indicators = IndicatorConfig::default();
            let store = test_store();
            let mut last = None;
            with_locale(Locale::PSEUDO, || {
                for _ in 0..4 {
                    last = Some(screen.run(Vec::new(), |ui| {
                        let _ = show(
                            ui.ctx(),
                            &mut state,
                            ChartSettingsContext {
                                preview: Default::default(),
                                title: "BTC/USDT",
                                symbol: "BTCUSDT",
                                source: DataSource::Binance,
                                indicators: &mut indicators,
                                card: &mut card,
                                scale_mode: PriceScaleMode::Regular,
                                scale_inverted: false,
                                store: &store,
                                event_data: EventData::default(),
                            },
                        );
                    }));
                }
            });
            let last = last.take().expect("a frame");
            let texts = painted_text::of(&last);
            assert!(
                texts.iter().filter(|text| text.starts_with('[')).count() >= 5,
                "{name} wrote little through tr!: {texts:#?}"
            );
            if gallery_dir().is_some() {
                eprintln!("{name}: {:?}", painted_text::unbracketed(&texts));
                screen.save(&format!("pseudo-chart-settings-{name}-{theme_name}"), last);
            }
        }
    }
}

/// The first Esc in a number field leaves the field and the sheet stays; the next one closes it.
#[test]
fn escape_in_a_number_field_leaves_the_field_before_the_sheet() {
    use crate::ui::kit::focus::testing::{key, type_into};
    let ctx = egui::Context::default();
    let store = test_store();
    let mut state = ChartSettingsState {
        tab: Tab::Canvas,
        ..Default::default()
    };
    let mut card = ChartCard::default();
    let mut indicators = IndicatorConfig::default();
    let before = card.appearance().canvas.margins.right;
    let mut actions = Vec::new();
    let mut frame = |events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            actions.extend(show(
                ui.ctx(),
                &mut state,
                ChartSettingsContext {
                    preview: Default::default(),
                    title: "BTC/USDT",
                    symbol: "BTCUSDT",
                    source: DataSource::Binance,
                    indicators: &mut indicators,
                    card: &mut card,
                    scale_mode: PriceScaleMode::Regular,
                    scale_inverted: false,
                    store: &store,
                    event_data: EventData::default(),
                },
            ));
        });
        output.textures_delta.clear();
        (actions.len(), card.appearance().canvas.margins.right)
    };
    let edit = egui::Id::unique(("chart-canvas", "BTCUSDT"))
        .with("margin-right")
        .with("edit");
    let escape = || vec![key(egui::Key::Escape, egui::Modifiers::NONE)];

    type_into(&ctx, edit, Some("33"), |events| {
        frame(events);
    });
    frame(escape());
    let after = frame(Vec::new());
    assert_eq!(
        after,
        (0, before),
        "the sheet stays and the margin is as it was"
    );
    assert_eq!(
        frame(escape()),
        (1, before),
        "the next Esc closes the sheet"
    );

    type_into(&ctx, edit, Some("33"), |events| {
        frame(events);
    });
    frame(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert_eq!(frame(Vec::new()).1, 33, "Return keeps it");
}

/// A switch that needs another sits inside that one's card, its words under the words above, not
/// in a narrower card of its own. `DEGENVIEW_GALLERY_DIR=<dir>` writes the picture.
#[test]
fn a_nested_status_line_switch_shares_its_parents_card_and_left_edge() {
    use crate::ui::render_tests::Screen;

    let mut screen = Screen::new(egui::vec2(620.0, 1000.0));
    let mut card = ChartCard::default();
    let mut last = None;
    for _ in 0..4 {
        last = Some(screen.run(Vec::new(), |ui| super::status_line::page(ui, &mut card)));
    }
    let last = last.expect("a frame");
    let left = |words: &str| {
        last.shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == words => Some(text.pos.x),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{words} is not drawn"))
    };
    assert_eq!(left("Indicator inputs"), left("Indicator titles"));
    assert_eq!(left("Indicator values"), left("Indicator titles"));
    screen.save("status-line-page", last);
}

#[test]
fn status_line_format_picker_restores_a_hidden_title_without_resetting_other_choices() {
    use crate::model::chart::canvas::TitleFormat;
    use crate::ui::render_tests::Clicker;
    let mut card = ChartCard::default();
    card.appearance_mut().canvas.status_line.symbol_title = false;
    card.appearance_mut().canvas.status_line.exchange = false;
    let mut screen = Clicker::new(egui::vec2(570., 930.));
    let mut page = |ui: &mut egui::Ui| super::status_line::page(ui, &mut card);
    for _ in 0..3 {
        screen.frame(vec![], &mut page);
    }
    screen.click_text("Name", &mut page);
    screen.save("status-line-title-format", &mut page);
    screen.click_text("Symbol and name", &mut page);
    let status = card.appearance().canvas.status_line;
    assert_eq!(status.title_format, TitleFormat::SymbolAndName);
    assert!(status.symbol_title);
    assert!(!status.exchange);
}

/// The switches of the Status line page work wherever they sit: the nested one toggles while
/// the one above it is on, and is dead while it is off.
#[test]
fn the_nested_status_line_switch_answers_only_while_titles_are_on() {
    use crate::model::chart::canvas::StatusItem;
    use crate::ui::render_tests::Screen;

    let mut screen = Screen::new(egui::vec2(620.0, 1000.0));
    let mut card = ChartCard::default();
    let mut frame =
        |card: &mut ChartCard, events| screen.run(events, |ui| super::status_line::page(ui, card));
    frame(&mut card, Vec::new());
    let output = frame(&mut card, Vec::new());
    // The switches' tracks, top to bottom: each is painted as several rects in one place.
    let mut switches: Vec<egui::Pos2> = output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(36.0, 20.0) => {
                Some(rect.rect.center())
            }
            _ => None,
        })
        .collect();
    switches.dedup();
    let mut click = |card: &mut ChartCard, pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(card, vec![egui::Event::PointerMoved(pos)]);
        frame(card, vec![button(true)]);
        frame(card, vec![button(false)]);
    };
    let shows = |card: &ChartCard, item| card.appearance().canvas.shows(item);
    let switch = |item| switches[StatusItem::ALL.iter().position(|&i| i == item).unwrap()];
    for item in [
        StatusItem::SymbolTitle,
        StatusItem::Logo,
        StatusItem::Interval,
        StatusItem::Exchange,
        StatusItem::ChartValues,
        StatusItem::Volume,
        StatusItem::DayChange,
        StatusItem::MarketSession,
        StatusItem::TradeButtons,
    ] {
        let original = shows(&card, item);
        click(&mut card, switch(item));
        assert_ne!(shows(&card, item), original, "{item:?}");
        click(&mut card, switch(item));
        assert_eq!(shows(&card, item), original, "{item:?}");
    }
    let (titles, inputs) = (switch(StatusItem::Titles), switch(StatusItem::Inputs));

    click(&mut card, inputs);
    assert!(!shows(&card, StatusItem::Inputs));
    assert!(shows(&card, StatusItem::Titles));
    click(&mut card, inputs);
    assert!(shows(&card, StatusItem::Inputs));

    click(&mut card, titles);
    assert!(!shows(&card, StatusItem::Titles));
    click(&mut card, inputs);
    assert!(shows(&card, StatusItem::Inputs));
}
