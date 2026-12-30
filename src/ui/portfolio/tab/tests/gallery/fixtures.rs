//! Stand-in prices, candles, searches and import data for an in-memory Portfolio tab.
use super::*;
use crate::model::portfolio::csv::{CsvPreview, preview_coinmarketcap};
use crate::ui::portfolio::{
    gallery_tests::{CMC_FILE, holding},
    import_preview::ImportPreviewState,
};

use crate::service::discovery::trend::{MONTH_DAYS, TrendLoader};
use local_charts_market_core::market::quote::SourceQuote;
use local_charts_market_core::{Kline, Timeframe};

const MARKETS: [(&str, &str, f64, f64, f64, f64); 8] = [
    ("ALDR", "Alder Systems", 128.03, 5.24, 240., 110.25),
    ("TILA", "Tilia Networks", 114.39, -1.82, 180., 120.80),
    ("SYLO", "Sylo Health", 82.94, 4.66, 215., 72.60),
    ("RVEL", "Ravel Textiles", 161.20, -3.25, 95., 154.40),
    ("PANO", "Panorama Bio", 53.16, 3., 245., 54.40),
    ("LYNX", "Lynx Robotics", 35.83, 1.42, 310., 28.04),
    ("MESA", "Mesa Mining", 44.99, -0.92, 180., 49.45),
    ("BRCH", "Birch Semi", 123.65, 3.17, 54., 104.25),
];

pub(in super::super) fn quote(symbol: &str) -> SourceQuote {
    let (price, previous) = MARKETS
        .iter()
        .find(|x| x.0 == symbol)
        .map(|&(_, _, last, pct, _, _)| (last, last / (1. + pct / 100.)))
        .unwrap_or((125., 120.));
    SourceQuote {
        price,
        previous_day_price: Some(previous),
        ..Default::default()
    }
}

fn candles(
    _: DataSource,
    symbol: &str,
    frame: Timeframe,
    count: u32,
) -> Result<Vec<Kline>, ProviderError> {
    let last = quote(symbol).price;
    let end = now_ms() / frame.nominal_ms() * frame.nominal_ms();
    let seed = symbol
        .bytes()
        .fold(0_u32, |a, x| a.wrapping_mul(31) + u32::from(x));
    let height = |i: i64| {
        let n = i as f64;
        let noise = (seed
            .wrapping_add(i as u32)
            .wrapping_mul(1_664_525)
            .rotate_left(17)
            % 1000) as f64
            / 1000.;
        let trend = if seed.is_multiple_of(3) {
            0.0008
        } else {
            -0.001
        };
        (n * 0.21 + seed as f64).sin() * 0.012
            + (n * 0.07).cos() * 0.021
            + noise * 0.012
            + n * trend
    };
    Ok((0..i64::from(count))
        .rev()
        .map(|n| {
            let start = end - n * frame.nominal_ms();
            let open = last * (1. + height(n + 1) - height(0));
            let close = last * (1. + height(n) - height(0));
            let wick = last * 0.002 * (1. + (n as f64 * 1.16).sin().abs());
            Kline {
                open_time: start,
                close_time: start + frame.nominal_ms() - 1,
                open,
                high: open.max(close) + wick,
                low: open.min(close) - wick,
                close,
                volume: 20. + (open - close).abs() * 120.,
            }
        })
        .collect())
}

fn picker(ctx: &egui::Context, scene: &str) -> AssetPickerState {
    use asset_picker::PickerTab;
    use local_charts_market::venue::search::SearchResult;
    asset_picker::offline_artwork();
    let result = SearchResult {
        symbol: "BTC/USDT".into(),
        full_symbol: "BTCUSDT".into(),
        source: DataSource::Binance,
        etf: false,
        future: None,
        price: Some(93242.5),
        event: None,
        base: None,
        quote: None,
        names: Default::default(),
    };
    let hit = result.clone();
    let mut state = AssetPickerState::with_search(
        tr!("Add Asset"),
        tr!("Choose the asset this transaction is for."),
        tr!("Continue"),
        Arc::new(move |venue, query| {
            Ok(if venue == hit.source && query == "BTC" {
                vec![hit.clone()]
            } else {
                vec![]
            })
        }),
    )
    .for_holdings();
    match scene {
        "picker-stocks" => state.select_tab(PickerTab::Stocks),
        "picker-predictions" => state.select_tab(PickerTab::Predictions),
        "picker-results" | "picker-selected" | "picker-no-results" => {
            state.query = if scene == "picker-no-results" {
                "ZQQX"
            } else {
                "BTC"
            }
            .into();
            state.start(ctx);
            wait_until("local search", || {
                state.receive();
                !state.is_loading()
            });
            if scene == "picker-selected" {
                state.selected = Some(result)
            }
        }
        _ => {}
    }
    state
}

pub(super) fn page(ctx: &egui::Context, scene: &str) -> (PortfolioTab, PortfolioHost) {
    let (mut tab, mut host, book) = fixture(
        ctx,
        if matches!(scene, "paged" | "page-size") {
            128
        } else {
            16
        },
    );
    let mut saved = host.snapshot().clone();
    let now = now_ms();
    let day = 86_400_000;
    for (index, tx) in saved.transactions.iter_mut().enumerate() {
        let (ticker, name, last, _, units, cost) = MARKETS[index % 8];
        tx.asset = PortfolioAsset {
            key: format!("{}:{ticker}", DataSource::Yahoo.display_name()),
            symbol: ticker.to_owned(),
            name: name.to_owned(),
            source: DataSource::Yahoo,
            quote_currency: PortfolioCurrency::Usd,
            metadata: HashMap::new(),
        };
        let previous = quote(ticker).previous_day_price.unwrap();
        book.apply(HashMap::from([(
            instrument_for(&tx.asset).key(),
            WatchlistQuote {
                last: Some(last),
                change: Some(last - previous),
                timestamp_ms: Some(now),
                freshness: Freshness::Live,
                ..Default::default()
            },
        )]));
        let sell = index / 8 % 2 == 1;
        tx.kind = if sell {
            PortfolioTransactionType::Sell
        } else {
            PortfolioTransactionType::Buy
        };
        tx.quantity = if sell { 10. } else { units + 10. };
        tx.price = Some(if sell { last } else { cost });
        tx.fee = 1.;
        tx.notes = if index % 3 == 0 {
            "Rebalance".into()
        } else {
            String::new()
        };
    }
    for (i, p) in saved.historical_snapshots.iter_mut().enumerate() {
        let t = i as f64;
        p.value = 70_000.
            + t * 131.
            + (t * 0.65).cos() * 810.
            + (t * 0.34).sin() * 2000.
            + (t * 4.7).cos() * 770.;
        p.net_contributions = 70_000. + t * 120.;
        p.realized_pnl = t;
        p.unrealized_pnl = p.value - p.net_contributions - p.realized_pnl;
    }
    let mut second = Portfolio::new(2, "Income", now - 4 * day);
    second.base_currency = PortfolioCurrency::Eur;
    saved.portfolios.push(second);
    if scene.starts_with("empty-") {
        saved.transactions.clear();
        saved.historical_snapshots.clear();
        if scene == "empty-portfolios" {
            saved = Default::default();
        }
    }
    if scene == "long-name" {
        saved.portfolios[0].name = "Langfristige Wachstumswerte und Dividenden".into();
    }
    if scene == "day" {
        // The intraday service only fetches bars for portfolios based in USD.
        // This book uses our local history for the one-day chart.
        saved.portfolios[0].base_currency = PortfolioCurrency::Eur;
        for point in &mut saved.historical_snapshots {
            point.value *= 0.8;
            point.net_contributions *= 0.8;
            point.realized_pnl *= 0.8;
            point.unrealized_pnl *= 0.8;
        }
    }
    if scene == "archived" {
        for portfolio in &mut saved.portfolios {
            portfolio.is_archived = true;
        }
    }
    host.store()
        .lock()
        .unwrap()
        .save_portfolio_ledger(&saved)
        .unwrap();
    host.reload();
    if matches!(scene, "all" | "archived") {
        host.select(None).unwrap();
    }
    tab.overview.trends = TrendLoader::new(MONTH_DAYS, candles);
    if !saved.transactions.is_empty() {
        let asset = if scene == "filtered" {
            &saved.transactions[1].asset
        } else {
            &saved.transactions[0].asset
        };
        tab.holdings.preview_with(asset, candles);
    }
    tab.section = match scene
        .trim_start_matches("empty-")
        .trim_start_matches("hidden-")
        .trim_start_matches("loading-")
        .trim_start_matches("closed-")
        .trim_start_matches("missing-")
        .trim_start_matches("failed-")
        .trim_start_matches("partial-")
    {
        "holdings" | "holdings-menu" | "columns" | "no-match" | "asset" | "filtered"
        | "preview" => PortfolioSection::Holdings,
        "transactions" | "transactions-menu" | "types" | "assets" | "page-size" | "paged"
        | "no-entries" | "activity" | "edit" | "delete" => PortfolioSection::Transactions,
        "statistics" | "metrics" => PortfolioSection::Statistics,
        _ => PortfolioSection::Overview,
    };
    tab.load_selection(&host);
    host.set_privacy_mode(scene.starts_with("hidden-"));
    tab.privacy = host.privacy_mode();
    match scene {
        scene if scene.starts_with("picker") => tab.picker = Some(picker(ctx, scene)),
        "notice" => tab.notice = Some(tr!("These Transactions Can't Be Valued").to_owned()),
        "import-notice" => {
            tab.import.notice = Some(tr!("These Transactions Can't Be Valued").to_owned())
        }
        "columns" => tab.holdings.expanded = true,
        "no-match" => tab.holdings.search = "XYZ".to_owned(),
        "filtered" => tab.holdings.search = "TILA".to_owned(),
        "no-entries" => tab.transactions.filters.search = "XYZ".into(),
        "activity" => tab.transactions.filters.kind = Some(PortfolioTransactionType::Sell),
        "week" => tab.overview.range = PortfolioHistoryRange::OneWeek,
        "year" => tab.overview.range = PortfolioHistoryRange::OneYear,
        "all-time" => tab.overview.range = PortfolioHistoryRange::All,
        "asset" => tab.detail_key = Some(saved.transactions[0].asset.key.clone()),
        "manage" => tab.manage = Some(ManageState::default()),
        "csv" | "csv-errors" | "csv-importing" | "csv-empty" | "csv-failed" => {
            let mut preview = CsvPreview::default();
            let mut state = ImportPreviewState::default();
            if scene != "csv-empty" {
                preview.transactions = saved.transactions;
            }
            if scene == "csv-errors" {
                preview.errors.push("ALDR · -250".into());
                preview.warnings.push("TILA · 0".into());
            }
            if scene == "csv-failed" {
                state.failed("ALDR · -250");
            }
            state.is_importing = scene == "csv-importing";
            tab.import.csv = Some((preview, state));
        }
        "matching" | "matching-fees" | "matched" => {
            let mut flow = import_flow::CmcFlow::start(
                preview_coinmarketcap(CMC_FILE),
                &[],
                1,
                PortfolioCurrency::Usd,
                Arc::new(Prices),
                Arc::new(|symbol, _| Some(holding(symbol, symbol, 1., 1., 0.).asset)),
                Arc::new(|| {}),
            );
            wait_until("local import fixtures", || {
                flow.poll();
                !flow.is_busy()
            });
            if scene != "matched" {
                flow.state.skip("SOL");
                flow.state.reset("PEPE");
                let id = flow.preview.rows[1].id.clone();
                flow.state
                    .fee_rate_resolved(&id, Err("EUR · 2024-03-06".to_owned()));
            }
            tab.import.cmc = Some(flow);
        }
        "create" => tab.create = Some(CreateState::default()),
        "delete" => tab.pending_delete_transaction = Some(saved.transactions[0].id),
        _ => {}
    }
    (tab, host)
}

/// Use a full local history for the real host. Make incomplete states by
/// varying the projection that reaches the tab, so none starts a backfill.
pub(super) fn variant(tab: &mut PortfolioTab, host: &PortfolioHost, scene: &str) {
    use crate::model::portfolio::gaps::{HistoryGap, UnpricedAsset};
    let now = now_ms();
    let mut state = tab.quote_feed.state();
    let Some(p) = state.projection.as_mut() else {
        return;
    };
    let p = Arc::make_mut(p);
    match scene {
        "day" => {
            tab.overview.range = PortfolioHistoryRange::OneDay;
            let n = p.history.len() as i64;
            for (i, point) in p.history.iter_mut().enumerate() {
                point.timestamp = now - (n - i as i64) * 300_000;
            }
        }
        "stale" => {
            for quote in p.quotes.values_mut() {
                quote.timestamp -= 500_000;
            }
        }
        "cached" => p.uses_cached_exchange_rates = true,
        "missing-overview" | "missing-holdings" => {
            p.quotes.remove(&p.transactions[0].asset.key);
            p.unpriced_asset_count = 1;
        }
        "partial-overview" | "partial-statistics" => {
            for point in &mut p.history {
                point.is_complete = false;
            }
            tab.unpriced = Default::default();
            tab.unpriced
                .assets(host.revision(), &portfolio_scope(host.snapshot()), || {
                    vec![UnpricedAsset {
                        asset: p.transactions[0].asset.clone(),
                        gap: HistoryGap::NotListed,
                        is_held: true,
                        since: None,
                    }]
                });
        }
        "no-prices" | "missing-statistics" => {
            p.unpriced_asset_count = p.quotes.len();
            p.quotes.clear();
        }
        "no-history" => p.history.clear(),
        "invalid" => Arc::make_mut(&mut p.transactions)[0].kind = PortfolioTransactionType::Sell,
        "closed-overview" | "closed-holdings" | "closed-statistics" => {
            let transactions = Arc::make_mut(&mut p.transactions);
            for i in 0..8 {
                transactions[i + 8].quantity = transactions[i].quantity;
            }
            p.quotes.clear();
        }
        scene if scene.starts_with("loading-") => {
            state = PortfolioQuoteState {
                is_updating: true,
                ..Default::default()
            }
        }
        scene if scene.starts_with("failed-") => {
            state = PortfolioQuoteState {
                error: Some("USD / EUR".into()),
                ..Default::default()
            }
        }
        _ => return,
    }
    tab.valuation.show_fixture(host, state, now);
}
