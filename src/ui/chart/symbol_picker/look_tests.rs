//! Exercise the real modal against synthetic listings, a private book and canned bars.

use super::*;
use crate::model::watchlist::quote::ChangeBasis;
use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};

fn book() -> QuoteAccess {
    let book = WatchlistQuoteBook::default();
    let coordinator = WatchlistQuoteCoordinator::with_provider(
        book.clone(),
        Arc::new(|| {}),
        Arc::new(NoPrices),
        Config::default(),
    );
    QuoteAccess { book, coordinator }
}

fn shares() -> Vec<SearchResult> {
    ["ALDR", "ALTO", "ARVO", "AXLY", "AVEN", "AMBR"]
        .into_iter()
        .zip([
            "Alder Systems",
            "Alto Energy",
            "Arvo Materials",
            "Axley Robotics",
            "Aven Health",
            "Amberline Foods",
        ])
        .enumerate()
        .map(|(i, (symbol, name))| {
            let ex = ["NASDAQ", "NYSE", "NYSE", "NASDAQ", "NASDAQ", "NYSE"][i];
            SearchResult::new(
                DataSource::Ibkr,
                format!("{symbol} — {name} · {ex} · USD"),
                format!("{symbol}@{ex}.USD.{}", 100 + i),
            )
        })
        .collect()
}

fn listings() -> Vec<SearchResult> {
    let mut rows = vec![shares().remove(0)];
    for (ticker, exchange, currency) in [
        ("ALDR", "NYSE", "USD"),
        ("ALDR", "TSE", "CAD"),
        ("ALDR", "VENTURE", "CAD"),
        ("ALDR", "IBIS", "EUR"),
        ("ALDR", "SBF", "EUR"),
    ] {
        rows.push(SearchResult::new(
            DataSource::Ibkr,
            format!("{ticker} — Alder Systems · {exchange} · {currency}"),
            format!("{ticker}@{exchange}.{currency}.{}", 100 + rows.len()),
        ));
    }
    rows
}

fn values(i: usize) -> (f64, f64) {
    [
        (128.03, 5.24),
        (48.72, -2.18),
        (63.14, 1.36),
        (213.69, 3.72),
        (91.56, -0.84),
        (34.28, 0.65),
    ][i % 6]
}

fn bars(
    _source: DataSource,
    symbol: &str,
    timeframe: Timeframe,
    limit: u32,
) -> Result<Vec<Kline>, ProviderError> {
    assert_eq!(timeframe, Timeframe::MINUTE_15);
    assert!(limit <= 96);
    let index = symbol
        .rsplit('.')
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(100)
        % 100;
    let (last, moved) = if let Some(contract) = option::parse(symbol) {
        let chain = named_chain(_source, &contract.root, Some(contract.expiry_day))?;
        let Some(last) = chain
            .calls
            .iter()
            .chain(&chain.puts)
            .find(|q| q.symbol == symbol)
            .and_then(|q| q.last)
        else {
            return Ok(vec![]);
        };
        (last, -2.15)
    } else if symbol.contains(".FUT.") {
        month_values(index.saturating_sub(1) % 7)
    } else {
        values(index)
    };
    let start = (crate::clock::now_ms().div_euclid(day::STEP) - 25) * day::STEP;
    let value = |n: usize| {
        let t = n as f64 / 26.;
        let noise =
            ((n as f64 * 5.7 + index as f64).cos() * 0.35 + (n as f64 * 9.).sin() * 0.17) * 0.012;
        if n == 26 {
            last
        } else {
            last * (1. + noise + (t - 1.) * moved * 0.008)
        }
    };
    Ok((0..26)
        .map(|n| {
            let open_time = start + n as i64 * day::STEP;
            let (open, close) = (value(n), value(n + 1));
            Kline {
                open_time,
                close_time: open_time + day::STEP - 1,
                open,
                close,
                low: open.min(close),
                high: open.max(close),
                volume: ((n * 17 + index) % 13 + 1) as f64 * 28200.,
            }
        })
        .collect())
}

fn shown(i: usize, status: Freshness) -> WatchlistQuote {
    let (last, percent) = values(i);
    let mut q = quote(last, last - last / (1. + percent / 100.), percent, status);
    q.change_basis = Some(ChangeBasis::PreviousClose);
    q.timestamp_ms = Some(crate::clock::now_ms());
    q.delivery = Some(QuoteDelivery {
        kind: if status == Freshness::Delayed {
            MarketDataKind::Delayed
        } else {
            MarketDataKind::Realtime
        },
        received_at_ms: crate::clock::now_ms(),
    });
    q.volume = Some(9_553_600.);
    q
}

fn stock_rig(slot: bool, same: bool) -> (Rig, QuoteAccess) {
    let mut rig = Rig::new(1100., "");
    rig.picker.backend.candles = bars;
    for change in [
        feeds::Change::All(false),
        feeds::Change::Set(DataSource::Ibkr, true),
        feeds::Change::Set(DataSource::Yahoo, true),
        feeds::Change::Set(DataSource::Alpaca, true),
    ] {
        assert!(rig.picker.feeds.save(&rig.store, change));
    }
    let query = if same { "ALDR" } else { "A" };
    rig.picker.open_typed(query);
    if same || slot {
        rig.picker.set_scope(Scope::Stocks);
    }
    if slot {
        rig.picker.set_chart_slot(Some(Rect::from_center_size(
            pos2(520., 371.),
            vec2(748., 562.),
        )));
    }
    rig.can_overlay = true;
    rig.replacing = Some("SYLO".into());
    rig.picker.offer_dismissed = true;
    let data = book();
    rig.picker.attach_quotes(data.clone(), 23);
    let rows = if same { listings() } else { shares() };
    rig.picker
        .search
        .receive(DataSource::Ibkr, &query.to_lowercase(), Ok(rows.clone()));
    rig.settle();
    data.book.apply(
        rows.iter()
            .enumerate()
            .map(|(i, hit)| {
                let status = if same {
                    [
                        Freshness::Live,
                        Freshness::Delayed,
                        Freshness::Live,
                        Freshness::Delayed,
                        Freshness::MarketClosed,
                        Freshness::MarketClosed,
                    ][i]
                } else {
                    Freshness::Live
                };
                (cells::market(hit).key(), shown(i, status))
            })
            .collect(),
    );
    (rig, data)
}

#[test]
fn a_country_and_a_company_belong_to_the_qualified_listing() {
    let ca = SearchResult::new(
        DataSource::Ibkr,
        "AAA — North · Group · TSE · CAD",
        "AAA@TSE.CAD.1",
    );
    let jp = SearchResult::new(DataSource::Yahoo, "AAA.T — East", "AAA.T");
    assert_eq!(listing::venue(&jp), listing::venue(&ca));
    assert_eq!(listing::market(&jp).unwrap().0, "JP");
    assert_eq!(listing::market(&ca).unwrap().0, "CA");
    assert_eq!(describe::column(&ca, &Default::default()), "North · Group");
    let unknown = SearchResult::new(DataSource::Ibkr, "AAPL", "AAPL@TSE.CAD.3");
    assert!(describe::column(&unknown, &Default::default()).is_empty());
    let misleading = local_charts_market_core::market::asset_name::AssetNames {
        base: Some("An American company".to_owned()),
        quote: None,
    };
    assert_eq!(describe::headline(&ca, &misleading), "North · Group");
    let suffix = SearchResult::new(DataSource::Yahoo, "AAPL", "AAPL.TO");
    assert!(describe::column(&suffix, &misleading).is_empty());
    assert_eq!(listing::market(&suffix).unwrap().0, "CA");
    assert_eq!(
        listing::market(&SearchResult::new(DataSource::Yahoo, "X.SR", "X.SR"))
            .unwrap()
            .0,
        "SA"
    );
    assert_eq!(
        listing::market(&SearchResult::new(DataSource::Yahoo, "X.CL", "X.CL"))
            .unwrap()
            .0,
        "CO"
    );
    assert_eq!(
        listing::market(&SearchResult::new(DataSource::Vci, "ABC", "ABC"))
            .unwrap()
            .0,
        "VN"
    );
    assert!(listing::market(&SearchResult::new(DataSource::Yahoo, "X.OTHER", "X.OTHER")).is_none());
    assert!(listing::same_ticker(&jp, "AAA"));
    assert!(!listing::same_ticker(
        &SearchResult::new(DataSource::Yahoo, "BRK.B", "BRK.B"),
        "BRK"
    ));
}

#[test]
fn prices_and_history_follow_visible_qualified_instruments_and_are_returned_on_close() {
    let (mut rig, data) = stock_rig(false, true);
    rig.frame(vec![]);
    let ids = listings().iter().map(cells::market).collect::<Vec<_>>();
    let visible = rig.picker.prices.visible();
    assert_eq!(visible.len(), ids.len());
    assert!(ids.iter().all(|id| visible.contains(id)));
    assert_eq!(rig.picker.days.wanted(), [ids[0].key()]);
    assert!(data.coordinator.has_subscriptions());
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(rig.picker.days.wanted(), [ids[1].key()]);
    assert_eq!(
        rig.picker.prices.read(&ids[1]).unwrap().last,
        Some(values(1).0)
    );
    rig.frame(vec![egui::Event::Text("Z".into())]);
    assert!(rig.picker.prices.visible().is_empty());
    assert!(rig.picker.days.wanted().is_empty());
    assert!(!data.coordinator.has_subscriptions());
    rig.picker.close();
    assert!(!data.coordinator.has_subscriptions());
}

#[test]
fn a_broker_price_needs_a_recent_trade_and_verified_delivery() {
    let id = cells::market(&shares()[0]);
    let now = crate::clock::now_ms();
    let mut q = shown(0, Freshness::Live);
    let read = |q: &WatchlistQuote| quotes::status(&id, Some(q), now + 20);
    assert_eq!(read(&q), Freshness::Live);
    let mut overnight = q.clone();
    let close_at = now - 3_600_000;
    use local_charts_market_core::market::quote::{ExtendedQuote, ExtendedSession};
    overnight.extended = Some(ExtendedQuote {
        session: ExtendedSession::Post,
        price: 128.03,
        timestamp_ms: now,
        regular_close: 124.,
        previous_close: Some(122.),
        regular_close_ms: close_at,
    });
    assert_eq!(read(&overnight), Freshness::MarketClosed);
    assert_eq!(quotes::shown_at(&overnight), Some(close_at));
    let candles = bars(id.source, &id.symbol, Timeframe::MINUTE_15, 96).unwrap();
    let f = cells::Figures::new(
        id.clone(),
        Some(overnight.clone()),
        Some(candles.clone().into()),
    );
    assert_eq!(graph::previous(&f), Some(122.));
    overnight.extended.as_mut().unwrap().regular_close_ms = now - 86_400_000;
    let f = cells::Figures::new(id.clone(), Some(overnight), Some(candles.into()));
    assert_eq!(graph::reference(&f), None);
    let old = q.timestamp_ms;
    q.timestamp_ms = Some(now - 7_200_000);
    assert_eq!(read(&q), Freshness::Unverified);
    q.timestamp_ms = Some(now + 1_000_000);
    assert_eq!(read(&q), Freshness::Unverified);
    q.timestamp_ms = old;
    q.delivery.as_mut().unwrap().kind = MarketDataKind::DelayedFrozen;
    assert_eq!(read(&q), Freshness::Frozen);
    q.delivery = None;
    assert_eq!(read(&q), Freshness::Unverified);
    q.delayed = true;
    assert_eq!(read(&q), Freshness::Delayed);
    q.freshness = Freshness::MarketClosed;
    assert_eq!(read(&q), Freshness::MarketClosed);
    q.last = Some(f64::NAN);
    assert_eq!(read(&q), Freshness::Unavailable);
    assert_eq!(quotes::status(&id, None, now), Freshness::Unavailable);
}

#[test]
fn reverse_tab_venue_feeds_preview_and_close_are_reachable() {
    let mut rig = Rig::new(1100., "btc");
    rig.key(Key::Tab, Modifiers::SHIFT);
    assert_eq!(rig.picker.scope, Scope::Watchlists);
    rig.key(Key::Tab, Modifiers::NONE);
    assert_eq!(rig.picker.scope, Scope::All);
    let preview = rig.picker.caches.preview;
    rig.key(Key::P, Modifiers::ALT);
    assert_ne!(rig.picker.caches.preview, preview);
    rig.key(Key::V, Modifiers::ALT);
    assert!(egui::Popup::is_any_open(&rig.screen.ctx));
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(rig.picker.is_open());
    rig.key(Key::F, Modifiers::ALT);
    assert!(rig.picker.feeds.editing);
    rig.key(Key::Escape, Modifiers::NONE);
    rig.settle();
    let x = rig
        .screen
        .ctx
        .read_response(Id::unique("symbol_picker_close"))
        .unwrap()
        .rect
        .center();
    rig.frame(vec![egui::Event::PointerMoved(x)]);
    rig.frame(click_at(x));
    assert!(!rig.picker.is_open());
}

fn wait_for_bars(rig: &mut Rig) {
    let timeout = Instant::now() + Duration::from_secs(10);
    while !rig.picker.days.loaded() {
        rig.frame(vec![]);
        assert!(Instant::now() < timeout);
        std::thread::yield_now();
    }
}

fn scene(n: u8) -> (Rig, QuoteAccess) {
    match n {
        3 => saved_rig(),
        4 => months(),
        5 => named_option(),
        6 => comparing(),
        8 => miss(),
        _ => stock_rig(n == 7, n == 2),
    }
}

/// DEGENVIEW_GALLERY_ONLY selects names containing a string, e.g. en-dark-100.
/// Polish has the longest combined tab and venue labels of the shipped locales.
#[test]
#[ignore = "write synthetic picker states into DEGENVIEW_GALLERY_DIR"]
fn search_look_gallery() {
    use crate::i18n::{Locale, with_locale};
    use crate::ui::theme::{self, AppTheme};
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    for language in ["en", "pl"] {
        with_locale(Locale::from_tag(language).unwrap(), || {
            for n in 1..=8 {
                let name = |appearance: &str, percent: u16| {
                    format!("state-{n}-{language}-{appearance}-{percent}")
                };
                let mut rig = None;
                for (appearance, theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
                    for percent in [100, 150, 200] {
                        let file = name(appearance, percent);
                        if std::env::var("DEGENVIEW_GALLERY_ONLY")
                            .is_ok_and(|only| !file.contains(&only))
                        {
                            continue;
                        }
                        let (rig, _) = rig.get_or_insert_with(|| {
                            let (mut rig, data) = scene(n);
                            if n == 2 {
                                rig.key(Key::ArrowDown, Modifiers::NONE);
                                rig.key(Key::ArrowDown, Modifiers::NONE);
                            }
                            (rig, data)
                        });
                        theme::apply(&rig.screen.ctx, theme);
                        rig.screen
                            .ctx
                            .set_pixels_per_point(f32::from(percent) / 100.);
                        rig.settle();
                        wait_for_bars(rig);
                        let (_, frame) = rig.frame_with_output(vec![]);
                        rig.screen.save(&file, frame);
                    }
                }
            }
        });
    }
}

fn portfolio() -> crate::model::portfolio::PortfolioLedgerSnapshot {
    use crate::model::portfolio::{
        Portfolio, PortfolioAsset, PortfolioCurrency, PortfolioLedgerSnapshot,
        PortfolioTransaction, PortfolioTransactionType,
    };
    let tx = |index: usize, portfolio_id: u64, quantity: f64| {
        let hit = &shares()[index];
        PortfolioTransaction {
            id: index as u64 + 1,
            portfolio_id,
            asset: PortfolioAsset {
                key: cells::market(hit).key(),
                symbol: hit.ticker().into(),
                name: hit.symbol.clone(),
                source: hit.source,
                quote_currency: PortfolioCurrency::Usd,
                metadata: Default::default(),
            },
            kind: PortfolioTransactionType::Buy,
            quantity,
            price: Some(25.),
            price_currency: PortfolioCurrency::Usd,
            fee: 0.,
            fee_currency: PortfolioCurrency::Usd,
            timestamp: 1_000,
            notes: String::new(),
            source: Default::default(),
            external_transaction_id: None,
            created_at: 1000,
            updated_at: 1000,
        }
    };
    let mut archived = Portfolio::new(3, "Archived", 1000);
    archived.is_archived = true;
    let mut future = tx(3, 2, 777.);
    future.timestamp = crate::clock::now_ms() + 86_400_000;
    PortfolioLedgerSnapshot {
        portfolios: vec![
            Portfolio::new(1, "Main", 1000),
            Portfolio::new(2, "Other", 1000),
            archived,
        ],
        selected_portfolio_id: Some(1),
        transactions: vec![
            tx(2, 1, 40.),
            tx(4, 1, 120.),
            tx(5, 1, 75.),
            tx(1, 2, 333.),
            tx(0, 3, 555.),
            future,
        ],
        ..Default::default()
    }
}

fn set_portfolio(rig: &mut Rig, ledger: &crate::model::portfolio::PortfolioLedgerSnapshot) {
    rig.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(ledger)
        .unwrap();
}

fn saved_rig() -> (Rig, QuoteAccess) {
    let (mut rig, data) = stock_rig(false, false);
    set_portfolio(&mut rig, &portfolio());
    let rows = shares();
    let mut recent = Vec::new();
    for hit in rows.iter().take(4).rev() {
        recents::record_recent(&mut recent, hit);
    }
    recents::store_recents(&rig.store.lock().unwrap(), &recent);
    rig.picker.open("", None);
    rig.picker.set_watchlists(
        ["Favorites", "Chipmakers", "Opening range"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| WatchlistGroup {
                name: name.to_owned(),
                markets: rows[i..].to_vec(),
            })
            .collect(),
    );
    rig.picker.attach_quotes(data.clone(), 23);
    rig.picker.offer_dismissed = true;
    rig.settle();
    (rig, data)
}

fn words(rig: &mut Rig) -> Vec<String> {
    Screen::words(&rig.frame_with_output(vec![]).1)
}

#[test]
fn an_initially_empty_movers_panel_fills_without_reordering_on_later_ticks() {
    let (mut rig, data) = saved_rig();
    let ids = shares()
        .iter()
        .map(|hit| cells::market(hit).key())
        .collect::<Vec<_>>();
    data.book.remove(&ids);
    rig.picker.home = Default::default();
    rig.settle();
    let occurrences =
        |rig: &mut Rig, word: &str| words(rig).iter().filter(|s| s.as_str() == word).count();
    assert_eq!(occurrences(&mut rig, "ALDR"), 1);
    data.book
        .apply([(ids[0].clone(), shown(0, Freshness::Live))].into());
    rig.picker.home.recheck();
    rig.settle();
    assert_eq!(occurrences(&mut rig, "ALDR"), 2);
    data.book
        .apply([(ids[1].clone(), shown(3, Freshness::MarketClosed))].into());
    rig.picker.home.recheck();
    rig.settle();
    assert_eq!(occurrences(&mut rig, "ALDR"), 2);
    assert_eq!(occurrences(&mut rig, "ALTO"), 1);
}

#[test]
fn confirmed_ibkr_holdings_in_search_follow_the_account_without_reopening() {
    let (mut rig, data) = stock_rig(false, false);
    rig.picker.open("", None);
    rig.picker.attach_quotes(data.clone(), 23);
    rig.picker.offer_dismissed = true;
    rig.settle();
    let mut view = crate::ui::account::example_holdings();
    rig.picker.set_account(Some(&view));
    let frame = words(&mut rig);
    assert!(
        frame.iter().any(|s| s == "OMBR") && frame.iter().any(|s| s == "× 12.5"),
        "{frame:?}"
    );
    assert!(frame.iter().any(|s| s.contains("PAPER")), "{frame:?}");
    assert!(!frame.iter().any(|s| s == "× 77"));
    view.choices.hides_amounts = true;
    rig.picker.set_account(Some(&view));
    assert!(!words(&mut rig).iter().any(|s| s == "× 12.5"));
    view.choices.hides_amounts = false;
    view.state = crate::trading::ibkr::snapshot::State::Connecting;
    rig.picker.set_account(Some(&view));
    assert!(!words(&mut rig).iter().any(|s| s == "OMBR"));
}

#[test]
fn positions_refresh_without_reopening_and_never_show_masked_quantities() {
    let (mut rig, _data) = saved_rig();
    let has = |list: &[String], qty: &str| list.iter().any(|w| w == &format!("× {qty}"));
    let frame = words(&mut rig);
    assert!(
        has(&frame, "40") && has(&frame, "120") && has(&frame, "75"),
        "{frame:?}"
    );
    assert!(!has(&frame, "333") && !has(&frame, "555"));
    for value in [serde_json::json!(true), serde_json::json!("unknown")] {
        rig.store
            .lock()
            .unwrap()
            .set_setting("portfolio.privacyMode", &value)
            .unwrap();
        assert!(!has(&words(&mut rig), "40"));
        rig.settle();
        let frame = words(&mut rig);
        assert!(
            !has(&frame, "40")
                && !frame
                    .iter()
                    .any(|w| w.contains("2525") || w.contains("2,525")),
            "{frame:?}"
        );
    }
    rig.store
        .lock()
        .unwrap()
        .set_setting("portfolio.privacyMode", &false)
        .unwrap();
    let mut ledger = portfolio();
    ledger.selected_portfolio_id = Some(2);
    set_portfolio(&mut rig, &ledger);
    rig.settle();
    let frame = words(&mut rig);
    assert!(
        has(&frame, "333") && !has(&frame, "777") && !has(&frame, "40"),
        "{frame:?}"
    );
    let mut sale = ledger.transactions[3].clone();
    sale.kind = crate::model::portfolio::PortfolioTransactionType::Sell;
    sale.id = 100;
    sale.timestamp += 1;
    ledger.transactions.push(sale);
    set_portfolio(&mut rig, &ledger);
    assert!(!has(&words(&mut rig), "333"));
    rig.settle();
    rig.at_text("No open positions");
    ledger.selected_portfolio_id = None;
    set_portfolio(&mut rig, &ledger);
    rig.settle();
    let frame = words(&mut rig);
    assert!(
        has(&frame, "40") && !has(&frame, "555") && !has(&frame, "777"),
        "{frame:?}"
    );
}

#[test]
fn the_empty_view_links_to_the_chosen_watchlist_and_its_exact_first_market() {
    let (mut rig, _data) = saved_rig();
    let at = rig.at_text("Chipmakers");
    rig.frame(vec![egui::Event::PointerMoved(at)]);
    assert!(rig.frame(click_at(at)).is_none());
    rig.settle();
    assert_eq!(rig.picker.scope, Scope::Watchlists);
    assert_eq!(rig.picker.highlight, 6);
    assert_eq!(rig.picker.highlighted(), Some(cells::market(&shares()[1])));
    assert!(
        matches!(rig.key(Key::Enter,Modifiers::NONE),Some(Output::Replace(m)) if m==shares()[1])
    );
}

fn comparing() -> (Rig, QuoteAccess) {
    let (mut rig, data) = stock_rig(false, false);
    let hits = shares();
    let mut recent = Vec::new();
    for h in hits.iter().take(5).rev() {
        recents::record_recent(&mut recent, h);
    }
    recents::store_recents(&rig.store.lock().unwrap(), &recent);
    rig.picker.open_compare();
    rig.picker.attach_quotes(data.clone(), 23);
    rig.picker.offer_dismissed = true;
    let main = cells::market(&hits[5]);
    rig.replacing = Some(hits[5].ticker().to_owned());
    let overlay = cells::market(&hits[1]);
    rig.overlays.add(&main, overlay.clone(), None);
    // Use a private style on the test chart, independent of the app's default palette.
    let id = rig.overlays.as_slice()[0].id;
    rig.overlays.get_mut(id).unwrap().color = crate::model::editor_theme::Rgba::hex(0xDEAF57);
    rig.overlaid = vec![main, overlay];
    rig.settle();
    (rig, data)
}

#[test]
fn compare_removes_an_existing_line_by_pointer_or_key_and_protects_the_main_market() {
    let (mut rig, _data) = comparing();
    let id = &rig.overlaid[1].clone();
    let remove_id = Id::unique("symbol_picker_remove_overlay").with(id.key());
    let x = rig
        .screen
        .ctx
        .read_response(remove_id)
        .expect("removable comparison")
        .rect
        .center();
    rig.frame(vec![egui::Event::PointerMoved(x)]);
    assert!(matches!(rig.frame(click_at(x)),Some(Output::RemoveOverlay(got)) if got==*id));
    assert!(rig.picker.is_open());
    assert!(rig.key(Key::Backspace, Modifiers::ALT).is_none());
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(rig.picker.highlighted().as_ref(), Some(id));
    assert!(
        matches!(rig.key(Key::Backspace,Modifiers::ALT),Some(Output::RemoveOverlay(got)) if got==*id)
    );
    rig.overlaid.swap(0, 1);
    assert!(rig.key(Key::Backspace, Modifiers::ALT).is_none());
    assert!(rig.picker.is_open());
}

#[test]
fn compare_preview_never_draws_a_hidden_or_unrelated_line() {
    let (mut rig, _data) = comparing();
    let hidden = InstrumentId::new(DataSource::Ibkr, "ABC@TSE.CAD.900");
    rig.overlaid.push(hidden.clone());
    rig.overlays.add(&rig.overlaid[0], hidden.clone(), None);
    let id = rig.overlays.as_slice()[1].id;
    rig.overlays.set_visible(id, false);
    rig.settle();
    assert!(!rig.picker.prices.visible().contains(&hidden));
    assert!(rig.picker.prices.visible().contains(&rig.overlaid[0]));
    rig.overlays.set_visible(id, true);
    rig.settle();
    assert!(rig.picker.prices.visible().contains(&hidden));
    rig.key(Key::P, Modifiers::ALT);
    assert!(!rig.picker.prices.visible().contains(&hidden));
    let id = cells::market(&shares()[0]);
    let mut history = bars(id.source, &id.symbol, Timeframe::MINUTE_15, 96).unwrap();
    let mut q = shown(0, Freshness::Live);
    q.freshness = Freshness::MarketClosed;
    q.timestamp_ms = Some(history.last().unwrap().close_time);
    let read = |q: &WatchlistQuote, bars: &[Kline]| {
        graph::previous(&cells::Figures::new(
            id.clone(),
            Some(q.clone()),
            Some(bars.into()),
        ))
    };
    assert_eq!(
        read(&q, &history),
        Some(q.last.unwrap() - q.change.unwrap())
    );
    let saved = q.clone();
    q.change_basis = Some(ChangeBasis::Rolling24h);
    assert_eq!(read(&q, &history), None);
    q = saved.clone();
    q.change = q.last;
    assert_eq!(read(&q, &history), None);
    for bar in &mut history {
        bar.open_time -= 86_400_000;
        bar.close_time -= 86_400_000;
    }
    assert_eq!(read(&saved, &history), None);
}

fn miss() -> (Rig, QuoteAccess) {
    let (mut rig, data) = saved_rig();
    rig.picker.open_typed("ADLR");
    rig.picker.set_scope(Scope::Stocks);
    rig.picker.attach_quotes(data.clone(), 23);
    rig.picker.offer_dismissed = true;
    rig.settle();
    (rig, data)
}

#[test]
fn a_correction_requires_a_choice_and_always_goes_through_search() {
    let (mut rig, data) = miss();
    let frame = words(&mut rig);
    for expected in ["ALDR", "IBKR:ALDR", "Alder Systems"] {
        assert!(frame.iter().any(|name| name == expected), "{frame:?}");
    }
    assert!(rig.picker.highlighted().is_none());
    assert!(rig.picker.days.wanted().is_empty());
    assert!(!data.coordinator.has_subscriptions());
    assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
    assert_eq!(rig.picker.query(), "ADLR");
    rig.key(Key::ArrowDown, Modifiers::NONE);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
    assert_eq!(rig.picker.query(), "IBKR:ALDR");
    assert!(rig.picker.is_open());
    assert_eq!(rig.picker.lookup().venue, Some(DataSource::Ibkr));
    let (mut rig, _data) = miss();
    let at = rig.at_text("Alder Systems");
    rig.frame(vec![egui::Event::PointerMoved(at)]);
    assert!(rig.frame(click_at(at)).is_none());
    assert_eq!(rig.picker.query(), "Alder Systems");
    assert!(rig.picker.is_open());
}

#[test]
fn spelling_never_reveals_another_feeds_company_or_reuses_a_late_choice() {
    let (mut rig, _data) = miss();
    rig.picker.set_venue(Some(DataSource::Yahoo));
    rig.settle();
    let frame = words(&mut rig);
    assert!(
        !frame
            .iter()
            .any(|w| w.contains("ALDR") || w.contains("Alder Systems")),
        "{frame:?}"
    );
    rig.key(Key::ArrowDown, Modifiers::NONE);
    rig.frame(vec![
        egui::Event::Text("X".into()),
        press(Key::Enter, Modifiers::NONE),
    ]);
    rig.settle();
    assert_eq!(rig.picker.query(), "ADLRX");
    assert_eq!(rig.picker.lookup().venue, Some(DataSource::Yahoo));
    assert!(rig.picker.is_open());
}

fn month_values(i: usize) -> (f64, f64) {
    (
        [5894.25, 5942.5, 5990.75, 6042., 6083.5, 6124.25, 6200.][i],
        [0.81, 0.77, 0.73, 0.68, 0.63, 0.59, 0.54][i],
    )
}
fn months() -> (Rig, QuoteAccess) {
    let (mut rig, data) = stock_rig(false, false);
    rig.picker.open_typed("MES");
    rig.picker.set_scope(Scope::Futures);
    rig.picker.attach_quotes(data.clone(), 23);
    rig.picker.offer_dismissed = true;
    rig.settle();
    rig.key(Key::ArrowRight, Modifiers::NONE);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    rig.settle();
    let mut quotes = std::collections::HashMap::new();
    for hit in micro_contracts().iter().filter(|m| futures::is_dated(m)) {
        let i = hit
            .full_symbol
            .rsplit('.')
            .next()
            .unwrap()
            .parse::<usize>()
            .unwrap()
            - 1;
        let mut q = shown(i, Freshness::Live);
        q.volume = Some([391042., 38670., 12736., 5609., 1894., 610., 250.][i]);
        let (price, percent) = month_values(i);
        q.last = Some(price);
        q.change_percent = Some(percent);
        q.change = Some(price - price / (1. + percent / 100.));
        quotes.insert(cells::market(hit).key(), q);
    }
    data.book.apply(quotes);
    (rig, data)
}

#[test]
fn a_month_is_not_an_expiry_and_unqualified_terms_are_never_invented() {
    let mut hit = micro_contracts().remove(1);
    let terms = contracts::terms(&hit).unwrap();
    assert_eq!(
        (terms.point, terms.tick, terms.currency),
        (5., 0.25, "USD".into())
    );
    hit.full_symbol = hit.full_symbol.replace("CME.USD", "EUREX.EUR");
    assert!(contracts::terms(&hit).is_none());
    let info = hit.future.as_mut().unwrap();
    info.month = Some(202704);
    info.expiry = Some(20270319);
    let now = 1798552800000;
    let dates = contracts::dates(info, now);
    assert_eq!(dates.delivery.as_deref(), Some("April 2027"));
    assert_eq!(dates.expiry.as_deref(), Some("Mar 19, 2027"));
    assert_eq!(dates.remaining, Some(80));
    for bad in [None, Some(20270229), Some(20260300), Some(20271331)] {
        info.expiry = bad;
        let dates = contracts::dates(info, now);
        assert!(dates.expiry.is_none() && dates.remaining.is_none());
        assert!(dates.delivery.is_some());
    }
    info.month = Some(202713);
    assert!(contracts::dates(info, now).delivery.is_none());
}

#[test]
fn monthly_rows_price_only_returned_visible_dates_and_collapse_releases_them() {
    let (mut rig, data) = months();
    rig.screen.size.y = 520.;
    rig.settle();
    let frame = words(&mut rig);
    assert!(frame.iter().any(|w| w == "391,042"), "{frame:?}");
    let visible = rig.picker.prices.visible();
    assert!(!visible.is_empty() && visible.len() < 7, "{visible:?}");
    assert!(visible.iter().all(|id| id.symbol.contains(".FUT.")));
    assert_eq!(visible.len(), rig.picker.days.wanted().len());
    rig.key(Key::ArrowLeft, Modifiers::NONE);
    rig.settle();
    assert!(!data.coordinator.has_subscriptions());
    assert!(rig.picker.prices.visible().is_empty());
    assert!(rig.picker.days.wanted().is_empty());
}

fn named_chain(_: DataSource, root: &str, _: Option<i64>) -> Result<OptionChain, ProviderError> {
    let day = option::parse("ALDR270115C00130000").unwrap().expiry_day;
    let spot = 128.03;
    let side = |call: bool| {
        (0..7)
            .map(|i| {
                let amount = 120_000 + 2_500 * i;
                let strike = amount as f64 / 1000.;
                let letter = if call { 'C' } else { 'P' };
                let bid = if call {
                    [9.60, 7.46, 5.52, 3.86, 2.51, 1.54, 0.89][i]
                } else {
                    [1.33, 1.69, 2.25, 3.09, 4.24, 5.77, 7.62][i]
                };
                OptionQuote {
                    symbol: format!("{root}270115{letter}{amount:08}"),
                    strike,
                    last: Some(bid + 0.02),
                    close: None,
                    bid: Some(bid),
                    ask: Some(bid + 0.05),
                    volume: Some(if call {
                        [226, 751, 1825, 3044, 6170, 2211, 1248][i]
                    } else {
                        [310, 451, 3692, 2074, 1443, 878, 418][i]
                    }),
                    open_interest: Some(if call {
                        [1853, 2821, 4924, 6410, 10752, 3624, 3157][i]
                    } else {
                        [1664, 2210, 6384, 5413, 3657, 2412, 1079][i]
                    }),
                    implied_volatility: Some(0.325 + 0.006 * (i as f64 - 4.).abs()),
                    in_the_money: call == (strike < spot),
                }
            })
            .collect()
    };
    Ok(OptionChain {
        underlying: root.to_owned(),
        underlying_price: Some(spot),
        expiries: vec![day, day + 7],
        expiry: Some(day),
        calls: side(true),
        puts: side(false),
    })
}

fn named_option() -> (Rig, QuoteAccess) {
    let (mut rig, data) = stock_rig(false, false);
    rig.screen.size.x = 1420.;
    rig.picker.backend.chain = named_chain;
    rig.picker.open_typed("ALDR Jan 15 2027 130 call");
    rig.picker.attach_quotes(data.clone(), 23);
    rig.picker.offer_dismissed = true;
    rig.settle();
    (rig, data)
}

#[test]
fn a_contract_name_selects_only_the_returned_leg_and_keeps_the_chain_navigable() {
    let (mut rig, _) = named_option();
    assert_eq!(rig.picker.scope, Scope::Options);
    assert_eq!(rig.picker.query(), "ALDR Jan 15 2027 130 call");
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "ALDR270115C00130000"
    );
    assert_eq!(rig.names().len(), 7);
    let preview = rig.picker.caches.preview;
    rig.key(Key::P, Modifiers::ALT);
    assert!(rig.picker.chain_preview);
    let view = words(&mut rig);
    assert!(!view.iter().any(|s| s.contains("Index charts")), "{view:?}");
    assert!(
        view.iter().filter(|s| s.as_str() == "2.53").count() >= 1,
        "{view:?}"
    );
    assert!(view.iter().any(|s| s.as_str() == "Delayed"), "{view:?}");
    assert_eq!(rig.picker.caches.preview, preview);
    rig.key(Key::P, Modifiers::ALT);
    assert!(!rig.picker.chain_preview);
    // Resizing must leave the exact contract in reach, without another key press.
    rig.screen.size = vec2(600., 496.);
    rig.settle();
    rig.at_text("130");
    rig.key(Key::ArrowRight, Modifiers::NONE);
    rig.key(Key::ArrowUp, Modifiers::NONE);
    let Some(Output::Replace(picked)) = rig.key(Key::Enter, Modifiers::NONE) else {
        panic!("choose a neighbour")
    };
    assert_eq!(picked.full_symbol, "ALDR270115P00127500");

    let mut rig = Rig::new(1100., "");
    rig.picker.open_typed("YAHOO:AAPL 2026-12-18 210 put");
    // The first frame can start but cannot have collected the chain.
    assert!(
        rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
            .is_none()
    );
    let until = Instant::now() + Duration::from_secs(5);
    let picked = loop {
        if let Some(picked) = rig.frame(vec![]) {
            break picked;
        }
        assert!(Instant::now() < until, "the pending choice never completed");
        std::thread::yield_now();
    };
    let Output::Replace(picked) = picked else {
        panic!("pick a contract")
    };
    assert_eq!(picked.source, DataSource::Yahoo);
    assert_eq!(picked.full_symbol, "AAPL261218P00210000");
}

#[test]
fn bad_dates_amounts_and_ambiguous_contract_names_cannot_open_a_chain() {
    let expected = option::parse("ALDR270115P00127500").unwrap();
    for name in [
        "ALDR270115P00127500",
        "aldr January 15, 2027 127.50 Put",
        "ALDR 15 Jan 2027 127.500 put",
        " ALDR 2027-01-15 127.5 put ",
    ] {
        assert_eq!(
            contracts::option_request(name).as_ref(),
            Some(&expected),
            "{name}"
        );
    }
    for name in [
        "ALDR Feb 29 2027 130 call",
        "ALDR Jan 0 2027 130 put",
        "ALDR 2027-01-15 -30 call",
        "ALDR Jan 15 2027 NaN call",
        "ALDR Jan 15 2027 0 call",
        "ALDR Jan 15 2027 127.5001 put",
        "ALDR Jan 15 2027 1e5 put",
        "ALDR Jan 15 2027 100000 call",
        "ALDR Jan 15 2027 130",
        "ALDR Jan 15 2027 130 calls extra",
        "ALDR Jan 15 2027 130. put",
        "ALDR 01/15/2027 130 call",
    ] {
        assert!(contracts::option_request(name).is_none(), "{name}");
    }
}

#[test]
fn mismatched_expiries_legs_and_invalid_figures_are_discarded_before_rendering() {
    let source = DataSource::Yahoo;
    let mut chain = named_chain(source, "ALDR", None).unwrap();
    let day = chain.expiry.unwrap();
    for (root, date) in [("DIFF", day), ("ALDR", day + 7)] {
        let mut other = chain.clone();
        contracts::check_chain(&mut other, source, root, Some(date));
        assert!(other.calls.is_empty() && other.puts.is_empty());
        assert!(other.underlying_price.is_none() && other.expiry.is_none());
    }
    let mut bad_days = chain.clone();
    bad_days.expiries = vec![i64::MAX, day + 7, day, day, i64::MIN];
    bad_days.expiry = Some(i64::MAX);
    contracts::check_chain(&mut bad_days, source, "ALDR", None);
    assert_eq!(bad_days.expiries, [day, day + 7]);
    assert_eq!(bad_days.expiry, None);
    assert!(bad_days.calls.is_empty() && bad_days.puts.is_empty());
    let mut duplicates = chain.clone();
    duplicates.calls.push(duplicates.calls[1].clone());
    let mut disputed = duplicates.calls[2].clone();
    disputed.ask = Some(9.);
    duplicates.calls.push(disputed);
    contracts::check_chain(&mut duplicates, source, "ALDR", Some(day));
    assert_eq!(duplicates.calls.len(), 6);
    assert!(!duplicates.calls.iter().any(|q| q.strike == 125.));
    assert_eq!(duplicates.puts.len(), 7);
    chain.underlying_price = Some(f64::INFINITY);
    chain.puts[0].symbol = "OTHER270115P00120000".into();
    chain.puts[1].symbol = "ALDR270116P00122500".into();
    chain.puts[2].symbol = "ALDR270115C00125000".into();
    chain.puts[3].strike = 128.;
    chain.calls[0].ask = Some(-1.);
    chain.calls[0].last = Some(f64::NAN);
    contracts::check_chain(&mut chain, source, "ALDR", Some(day));
    assert_eq!(chain.puts.len(), 3);
    assert!(chain.puts.iter().all(|q| q.strike >= 130.));
    assert!(chain.underlying_price.is_none());
    assert!(chain.calls[0].ask.is_none() && chain.calls[0].last.is_none());
    assert!(chain.calls[0].bid.is_some());
}

#[test]
fn a_missing_call_cannot_open_a_put_or_the_nearest_strike_even_with_a_pending_return() {
    let mut rig = Rig::new(1100., "");
    rig.picker.backend.chain = |source, root, day| {
        let mut answer = named_chain(source, root, day)?;
        answer.calls.retain(|c| c.strike != 130.);
        Ok(answer)
    };
    for name in [
        "ALDR Jan 15 2027 130 call",
        "ALDR Jan 15 2027 129 put",
        "ALDR Jan 22 2027 130 put",
    ] {
        rig.picker.open_typed(name);
        assert!(
            rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
                .is_none()
        );
        rig.settle();
        assert!(rig.picker.is_open() && rig.picker.in_chain());
        assert!(rig.picker.highlighted().is_none());
        assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
        rig.key(Key::Escape, Modifiers::NONE);
        assert_eq!(rig.picker.options.underlying(), None);
    }
}

#[test]
fn editing_a_named_option_cancels_its_pending_pick_and_old_broker_answers_expire() {
    let mut rig = Rig::new(1100., "");
    rig.picker.open_typed("AAPL Dec 18 2026 210 put");
    assert!(
        rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
            .is_none()
    );
    rig.frame(vec![egui::Event::Text("s".into())]);
    rig.settle();
    assert!(rig.picker.is_open());
    assert!(rig.picker.options.answer().is_none());
    assert!(!rig.picker.in_chain());

    let mut options = Options::new(stub_chain);
    options.open(DataSource::Yahoo, "AAPL");
    assert!(!options.broker_generation(1));
    let deadline = Instant::now() + Duration::from_secs(5);
    while options.answer().is_none() {
        options.refresh(&rig.screen.ctx);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(!options.strikes("").is_empty());
    assert!(options.broker_generation(2));
    assert!(options.answer().is_none());
    assert!(options.strikes("").is_empty());
}

fn compare_menu() -> Rig {
    let mut rig = Rig::new(1100., "");
    rig.can_overlay = true;
    rig.overlaid = vec![InstrumentId::new(DataSource::Binance, "ETHUSDT")];
    rig.picker.open_compare();
    rig.settle();
    rig.type_text("btc");
    rig.settle();
    let at = rig.at_text("BTCUSDC");
    rig.frame(vec![egui::Event::PointerMoved(at)]);
    rig.frame(right_click_at(at));
    rig.settle();
    rig
}

#[test]
fn compare_menu_labels_match_the_chart_action_instead_of_adding_two_kinds_of_chart() {
    for label in ["Compare", "Add to this tab"] {
        let mut rig = compare_menu();
        assert!(
            !words(&mut rig)
                .iter()
                .any(|text| text == "Compare on this chart")
        );
        let at = rig.at_text(label);
        rig.frame(vec![egui::Event::PointerMoved(at)]);
        let out = rig.frame(click_at(at));
        if label == "Compare" {
            assert!(matches!(out,Some(Output::Overlay(m)) if m.full_symbol=="BTCUSDC"));
            assert!(rig.picker.is_open());
        } else {
            assert!(matches!(out,Some(Output::Add(m)) if m.full_symbol=="BTCUSDC"));
            assert!(!rig.picker.is_open());
        }
    }
}

fn other_venues_menu() -> Rig {
    let mut rig = Rig::new(1100., "btc");
    rig.picker.caches.preview = true;
    rig.settle();
    let at = rig.at_text("ALSO TRADES AS");
    rig.frame(vec![egui::Event::PointerMoved(at)]);
    assert!(rig.frame(click_at(at)).is_none());
    rig.settle();
    rig
}

#[test]
fn another_market_in_the_coin_menu_keeps_its_own_feed_and_pair() {
    let mut rig = other_venues_menu();
    let words = words(&mut rig);
    let name = words
        .iter()
        .find(|text| text.starts_with("BTC-USDC · ") && text.contains("Coinbase"))
        .unwrap_or_else(|| panic!("{words:?}"));
    let at = rig.at_text(name);
    rig.frame(vec![egui::Event::PointerMoved(at)]);
    assert!(
        matches!(rig.frame(click_at(at)),Some(Output::Replace(hit)) if hit.source==DataSource::Coinbase && hit.full_symbol=="BTC-USDC")
    );
}

#[test]
#[ignore = "inspect fitted menus and narrow views with synthetic markets"]
fn search_look_controls() {
    use crate::ui::theme::{self, AppTheme};
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    for (appearance, theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let snap = |rig: &mut Rig, name: &str| {
            theme::apply(&rig.screen.ctx, theme);
            rig.screen.ctx.set_pixels_per_point(1.);
            rig.settle();
            let (_, frame) = rig.frame_with_output(vec![]);
            rig.screen
                .save(&format!("control-{name}-{appearance}"), frame);
        };
        snap(&mut compare_menu(), "compare");
        snap(&mut other_venues_menu(), "related");
        let (mut rig, _) = named_option();
        rig.key(Key::V, Modifiers::ALT);
        snap(&mut rig, "expiry");
        rig.key(Key::Escape, Modifiers::NONE);
        rig.key(Key::P, Modifiers::ALT);
        snap(&mut rig, "leg");
        let (mut rig, _) = stock_rig(false, true);
        rig.key(Key::V, Modifiers::ALT);
        snap(&mut rig, "venues");
        rig.key(Key::Escape, Modifiers::NONE);
        rig.key(Key::F, Modifiers::ALT);
        snap(&mut rig, "feeds");
        let (mut rig, _) = named_option();
        rig.screen.size = vec2(600., 496.);
        snap(&mut rig, "narrow-chain");
        let (mut rig, _) = months();
        rig.screen.size = vec2(600., 496.);
        snap(&mut rig, "narrow-months");
        let (mut rig, _) = saved_rig();
        rig.screen.size = vec2(600., 496.);
        snap(&mut rig, "narrow-home");
    }
}

/// Count complete input frames. Include a company name on every listing, a
/// rare fund after 50,000 equities, a venue filter, and the absence of a hit.
#[test]
#[ignore = "extra timing cases with an imbalanced and multilingual directory"]
fn typing_with_broad_filters() {
    let mut rig = Rig::new(1200., "");
    let groups = (0..10)
        .map(|group| WatchlistGroup {
            name: format!("Group {group}"),
            markets: (0..5000)
                .map(|n| {
                    let ticker = format!("Q{group}{n:04}");
                    let feed = if group == 9 {
                        DataSource::Alpaca
                    } else {
                        DataSource::Yahoo
                    };
                    SearchResult::new(feed, format!("{ticker} — Qwest Przemysł {n}"), ticker)
                        .fund(n == 4999 && group == 8)
                })
                .collect(),
        })
        .collect();
    let build = Instant::now();
    rig.picker.set_watchlists(groups);
    eprintln!("Directory construction: {:?}", build.elapsed());
    rig.picker.offer_dismissed = true;
    for (scope, venue, series) in [
        (Scope::All, None, "Qwest"),
        (Scope::Stocks, None, "Q84999"),
        (Scope::Etfs, None, "Q84999"),
        (Scope::Watchlists, None, "Przemysł"),
        (Scope::Watchlists, Some(DataSource::Yahoo), "Qwest"),
        (Scope::Watchlists, Some(DataSource::Alpaca), "Przemysłx"),
    ] {
        rig.picker.set_scope(scope);
        rig.picker.set_venue(venue);
        let mut times = Vec::new();
        for _ in 0..4 {
            rig.picker.query.clear();
            rig.picker.on_edit();
            rig.frame(vec![]);
            for c in series.chars() {
                let now = Instant::now();
                rig.frame(vec![egui::Event::Text(c.to_string())]);
                times.push(now.elapsed());
            }
            assert_eq!(rig.picker.query(), series);
            if scope == Scope::Etfs {
                assert_eq!(rig.picker.highlighted().unwrap().symbol, "Q84999");
            }
            if scope == Scope::Watchlists && series.ends_with('x') {
                assert!(rig.picker.highlighted().is_none());
            }
        }
        times.sort_unstable();
        let n = times.len();
        eprintln!(
            "{scope:?} {venue:?} {series}, {n} events: p50 {:?}, p95 {:?}, max {:?}",
            times[n / 2],
            times[n * 95 / 100],
            times[n - 1]
        );
    }
}

#[test]
fn exact_symbols_outrank_company_aliases_and_hold_their_class_and_venue() {
    let feed = DataSource::Yahoo;
    let mut hints: Vec<_> = (0..120)
        .map(|i| {
            let ticker = format!("S{i}");
            SearchResult::new(feed, format!("{ticker} — ALDR"), ticker)
        })
        .collect();
    let fund = SearchResult::new(feed, "ALDR — A Fund", "ALDR").fund(true);
    hints.push(fund.clone());
    let catalog = local::Catalog::new(hints);
    assert_eq!(catalog.exact_ticker(feed, Scope::All, "aldr"), Some(&fund));
    assert_eq!(catalog.exact_ticker(feed, Scope::Etfs, "aldr"), Some(&fund));
    assert!(catalog.exact_ticker(feed, Scope::Stocks, "aldr").is_none());
    assert!(
        catalog
            .exact_ticker(DataSource::Alpaca, Scope::All, "ALDR")
            .is_none()
    );
}

#[test]
fn closing_or_dropping_an_active_picker_returns_only_its_own_quote_lease() {
    let (mut first, data) = stock_rig(false, true);
    first.frame(vec![]);
    assert!(data.coordinator.has_subscriptions());
    let (mut other, _) = stock_rig(false, false);
    other.picker.attach_quotes(data.clone(), 99);
    other.frame(vec![]);
    assert!(!first.picker.days.wanted().is_empty());
    first.picker.close();
    assert!(first.picker.days.wanted().is_empty());
    assert!(first.picker.prices.visible().is_empty());
    assert!(data.coordinator.has_subscriptions());
    drop(other);
    assert!(!data.coordinator.has_subscriptions());
}

fn deep_chain(
    source: DataSource,
    root: &str,
    day: Option<i64>,
) -> Result<OptionChain, ProviderError> {
    let mut chain = named_chain(source, root, day)?;
    let prototype = chain.calls[0].clone();
    let expiry = chain.expiry.unwrap();
    let second = day == Some(expiry + 7);
    let date = if second { "270122" } else { "270115" };
    if second {
        chain.expiry = Some(expiry + 7);
        chain.expiries = vec![expiry + 7, expiry + 14];
    }
    let side = |right| {
        (1..=2000)
            .map(|strike| {
                let mut leg = prototype.clone();
                leg.symbol = format!("{root}{date}{right}{:08}", strike * 1000);
                leg.strike = strike as f64;
                leg.in_the_money = (right == 'C') == (strike <= 128);
                leg
            })
            .collect()
    };
    chain.calls = side('C');
    chain.puts = side('P');
    Ok(chain)
}

fn long_options() -> Rig {
    let mut rig = Rig::new(1420., "");
    rig.picker.backend.chain = deep_chain;
    rig.picker.open_typed("ALDR Jan 15 2027 1850 call");
    rig.picker.offer_dismissed = true;
    rig.settle();
    rig
}

#[test]
fn a_distant_strike_is_reachable_and_expiry_choices_follow_the_latest_answer() {
    let mut rig = long_options();
    rig.at_text("1850");
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "ALDR270115C01850000"
    );
    rig.key(Key::ArrowRight, Modifiers::NONE);
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "ALDR270115P01850000"
    );
    let expiry = rig.picker.options.expiry().unwrap();
    assert_eq!(rig.picker.options.expiries(), [expiry, expiry + 7]);
    rig.picker.set_filter(Filter::Expiry(expiry + 7));
    rig.settle();
    assert_eq!(rig.picker.options.expiries(), [expiry + 7, expiry + 14]);
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "ALDR270122P00128000"
    );
    rig.frame(vec![egui::Event::Text("1999".into())]);
    rig.settle();
    rig.at_text("1999");
    assert!(
        matches!(rig.key(Key::Enter,Modifiers::NONE),Some(Output::Replace(hit)) if hit.full_symbol=="ALDR270122P01999000")
    );
}

#[test]
#[ignore = "timing with two thousand strikes and four thousand option legs"]
fn typing_in_loaded_option_chain() {
    let mut rig = long_options();
    let mut times = Vec::new();
    for _ in 0..6 {
        rig.picker.options.browse();
        rig.picker.query.clear();
        rig.picker.on_edit();
        rig.frame(vec![]);
        for c in "1999".chars() {
            let start = Instant::now();
            rig.frame(vec![egui::Event::Text(c.to_string())]);
            times.push(start.elapsed());
        }
        assert_eq!(
            rig.picker.highlighted().unwrap().symbol,
            "ALDR270115C01999000"
        );
    }
    times.sort_unstable();
    let n = times.len();
    eprintln!(
        "{n} option edits, 4,000 legs: p50 {:?}, p95 {:?}, max {:?}",
        times[n / 2],
        times[n * 95 / 100],
        times[n - 1]
    );
}
