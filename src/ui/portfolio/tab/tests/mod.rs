use super::*;
mod gallery;
use crate::host::portfolio::bench::Fixture;
use crate::store::{SharedStore, Store};
use std::sync::{Arc, Mutex};

fn store() -> SharedStore {
    Arc::new(Mutex::new(Store::open_in_memory().expect("open store")))
}

/// A host with one portfolio per entry of `archived`, and "All Portfolios" selected.
fn host_with(archived: &[bool]) -> (PortfolioHost, Vec<u64>) {
    let mut host = PortfolioHost::load(store());
    let ids: Vec<u64> = archived
        .iter()
        .enumerate()
        .map(|(index, _)| {
            host.create_portfolio(&format!("Portfolio {index}"), PortfolioCurrency::Usd)
                .expect("create")
        })
        .collect();
    for (id, archived) in ids.iter().zip(archived) {
        let mut portfolio = host
            .snapshot()
            .portfolios
            .iter()
            .find(|portfolio| portfolio.id == *id)
            .cloned()
            .expect("portfolio");
        portfolio.is_archived = *archived;
        host.update_portfolio(portfolio).expect("update");
    }
    host.select(None).expect("select all");
    (host, ids)
}

#[test]
fn the_header_is_hidden_only_when_there_are_no_portfolios() {
    let (host, _) = host_with(&[]);
    assert!(!shows_header(host.snapshot()));

    let (host, _) = host_with(&[true, true]);
    assert!(
        shows_header(host.snapshot()),
        "all archived: the picker is the way back"
    );

    let (host, _) = host_with(&[false]);
    assert!(shows_header(host.snapshot()));
}

#[test]
fn transaction_controls_need_a_portfolio_in_scope() {
    let (host, _) = host_with(&[]);
    assert!(!has_portfolio_scope(host.snapshot()), "no portfolios");

    let (host, _) = host_with(&[true, true]);
    assert!(
        !has_portfolio_scope(host.snapshot()),
        "everything archived and All selected is the empty page"
    );

    let (host, _) = host_with(&[false]);
    assert!(has_portfolio_scope(host.snapshot()));

    let (host, _) = host_with(&[true, false]);
    assert!(has_portfolio_scope(host.snapshot()), "one active is enough");

    let (mut host, ids) = host_with(&[true, true]);
    host.select(Some(ids[0])).expect("select archived");
    assert!(
        has_portfolio_scope(host.snapshot()),
        "a selected portfolio is in scope even when archived"
    );
}

#[test]
fn a_cmc_import_lands_in_the_selected_portfolio_only() {
    let (mut host, ids) = host_with(&[false, false]);
    assert_eq!(cmc_destination(host.snapshot()), None, "All Portfolios");
    host.select(Some(ids[1])).expect("select");
    assert_eq!(
        cmc_destination(host.snapshot()),
        Some((ids[1], PortfolioCurrency::Usd))
    );
}

use crate::model::portfolio::Portfolio;
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::service::fx::Conversion;
use crate::service::portfolio::quotes::{PortfolioFxRates, instrument_for};
use crate::service::watchlist_quotes::{
    Config, QuoteAccess, QuoteProvider, Supply, WatchlistQuoteBook, WatchlistQuoteCoordinator,
};
use crate::service::work_queue::wait_until;
use crate::ui::render_tests::Screen;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::quotes::{Outcome, QuoteRequest};
use local_charts_market_core::{DataSource, Listing};
use std::time::Instant;

struct Prices;

impl QuoteProvider for Prices {
    fn supply(&self, _: Listing) -> Supply {
        Supply::Polled
    }

    fn quotes(&self, _: Listing, requests: &[QuoteRequest]) -> Result<Outcome, ProviderError> {
        Ok(Outcome::from_quotes(
            requests
                .iter()
                .map(|request| {
                    (
                        request.symbol.as_str().to_owned(),
                        gallery::quote(request.symbol.as_str()),
                    )
                })
                .collect(),
        ))
    }

    fn batch_size(&self, _: Listing) -> usize {
        usize::MAX
    }

    fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
        None
    }
}

impl PortfolioFxRates for Prices {
    fn conversion(
        &self,
        _: PortfolioCurrency,
        _: PortfolioCurrency,
        on: Option<i64>,
    ) -> Result<Conversion, String> {
        Ok(Conversion {
            rate: 0.8,
            is_cached: false,
            observation_ms: on.unwrap_or_default(),
        })
    }
    fn conversions(
        &self,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        dates: &[i64],
    ) -> HashMap<i64, Result<Conversion, String>> {
        dates
            .iter()
            .map(|&at| (at, self.conversion(from, to, Some(at))))
            .collect()
    }
}

// The same app-wide book as a real tab, with in-memory prices and a complete daily
// history. The fixture uses markets with neither a ticker socket nor a logo lookup.
pub(super) fn fixture(
    ctx: &egui::Context,
    count: u64,
) -> (PortfolioTab, PortfolioHost, WatchlistQuoteBook) {
    let book = WatchlistQuoteBook::default();
    let coordinator = WatchlistQuoteCoordinator::with_provider(
        book.clone(),
        Arc::new(|| {}),
        Arc::new(Prices),
        Config::default(),
    );
    crate::ui::chart::symbol_picker::install_quotes(
        ctx,
        QuoteAccess {
            book: book.clone(),
            coordinator: coordinator.clone(),
        },
    );
    let feed =
        PortfolioQuoteFeed::new(book.clone(), coordinator, Arc::new(Prices), Arc::new(|| {}));
    let store = store();
    let now = now_ms();
    let day = 86_400_000;
    let transactions = (0..count)
        .map(|index| {
            let ticker = format!("SIM{}", index % 8);
            let asset = PortfolioAsset {
                key: format!("coinmarketcap:{ticker}"),
                symbol: ticker.clone(),
                name: format!("Sample {ticker}"),
                source: DataSource::CoinMarketCap,
                quote_currency: PortfolioCurrency::Usd,
                metadata: HashMap::new(),
            };
            if index < 8 {
                book.apply(HashMap::from([(
                    instrument_for(&asset).key(),
                    WatchlistQuote {
                        last: Some(125.),
                        change: Some(5.),
                        timestamp_ms: Some(now),
                        freshness: Freshness::Live,
                        ..WatchlistQuote::default()
                    },
                )]));
            }
            let timestamp = now - day * (365 - (index * 365 / count) as i64);
            PortfolioTransaction {
                id: index + 10,
                portfolio_id: 1,
                asset,
                kind: PortfolioTransactionType::Buy,
                quantity: 1.,
                price: Some(100.),
                price_currency: PortfolioCurrency::Usd,
                fee: 0.25,
                fee_currency: PortfolioCurrency::Usd,
                timestamp,
                notes: format!("Test entry {index}"),
                source: PortfolioSource::Manual,
                external_transaction_id: None,
                created_at: timestamp,
                updated_at: timestamp,
            }
        })
        .collect();
    let historical_snapshots = (0..=365)
        .map(|i| PortfolioSnapshot {
            portfolio_id: 1,
            timestamp: now - (365 - i) * day,
            value: i as f64 * 3000.,
            net_contributions: i as f64 * 2700.,
            realized_pnl: 0.,
            unrealized_pnl: i as f64 * 300.,
            is_complete: true,
        })
        .collect();
    store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&PortfolioLedgerSnapshot {
            selected_portfolio_id: Some(1),
            portfolios: vec![Portfolio::new(1, "Core", now - 365 * day)],
            transactions,
            historical_snapshots,
            ..Default::default()
        })
        .unwrap();
    (
        PortfolioTab::new(123, feed),
        PortfolioHost::load(store),
        book,
    )
}

#[test]
#[ignore = "measures complete warm egui frames with simulated prices"]
fn measure_portfolio_frames() {
    let mut screen = Screen::new(egui::vec2(1280., 800.));
    // Keep Screen’s native test scale (2x) for both builds.
    let (mut tab, mut host, _book) = fixture(&screen.ctx, 10_000);
    assert_eq!(host.snapshot().transactions.len(), 10_000);
    wait_until("the first projection", || {
        screen.run(vec![], |ui| tab.ui(ui, &mut host));
        tab.quote_feed.state().projection.is_some()
    });
    for section in PortfolioSection::ALL {
        tab.section = section;
        let mut samples = Vec::new();
        for i in 0..55 {
            let at = Instant::now();
            let output = screen.run(
                vec![egui::Event::PointerMoved(egui::pos2(110., 310. + i as f32))],
                |ui| tab.ui(ui, &mut host),
            );
            std::hint::black_box(output);
            if i >= 5 {
                samples.push(at.elapsed().as_secs_f64() * 1000.);
            }
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "{section:?} (10,000 transactions, 50 frames) median {:.3} ms, mean {:.3} ms, p95 {:.3} ms",
            samples[25],
            samples.iter().sum::<f64>() / 50.,
            samples[47]
        );
    }
}

/// What `tab` paints on `section` once nothing is at work for it.
fn settled(
    tab: &mut PortfolioTab,
    screen: &mut Screen,
    fixture: &Fixture,
    section: PortfolioSection,
) -> Vec<String> {
    tab.section = section;
    let mut seen = Vec::new();
    wait_until("the tab never settled", || {
        let idle = !tab.quote_feed.is_working() && !tab.intraday.is_working();
        tab.quote_feed.refresh_now();
        tab.valuation.refresh_now();
        let generation = tab.quote_feed.generation();
        let mut host = fixture.host.lock().expect("the host");
        let revision = host.revision();
        let words = Screen::words(&screen.run(Vec::new(), |ui| tab.ui(ui, &mut host)));
        let same = std::mem::replace(&mut seen, words) == seen;
        idle && same
            && generation == tab.quote_feed.generation()
            && revision == host.revision()
            && !host.is_rebuilding_history(&portfolio_scope(host.snapshot()))
    });
    seen
}

/// Changes the stored ledger and reads it again, as a sync does. The host's own edits refuse the
/// made-up assets, whose source never touches the network.
fn rewrite(host: &mut PortfolioHost, change: &dyn Fn(&mut PortfolioLedgerSnapshot)) {
    let mut snapshot = host.snapshot().clone();
    change(&mut snapshot);
    host.store()
        .lock()
        .expect("the store")
        .save_portfolio_ledger(&snapshot)
        .expect("save");
    host.reload();
}

#[test]
fn a_tab_open_through_every_change_shows_what_a_new_one_shows() {
    use PortfolioCurrency::{Eur, Usd};
    let mut fixture = Fixture::new(130);
    let open = |fixture: &Fixture| {
        let screen = Screen::new(egui::vec2(1_400.0, 900.0));
        (PortfolioTab::new(1, fixture.quotes.sibling()), screen)
    };
    let (mut kept, mut kept_screen) = open(&fixture);
    let mut pages = HashSet::new();
    for step in 0..14 {
        let mut host = fixture.host.lock().expect("the host");
        let trades = host.snapshot().transactions.clone();
        let mut portfolio = host.snapshot().portfolios[0].clone();
        let last = trades.last().expect("a trade").clone();
        match step {
            1 => host.delete_transaction(last.id).expect("delete"),
            2 => rewrite(&mut host, &|ledger| {
                ledger.transactions.last_mut().expect("a trade").quantity += 1.0;
            }),
            3 => rewrite(&mut host, &|ledger| {
                ledger.transactions.push(PortfolioTransaction {
                    id: 9_001,
                    kind: PortfolioTransactionType::Buy,
                    quantity: 12.5,
                    ..last.clone()
                });
            }),
            4 => host.set_reporting_currency(None, Eur),
            5 => host.select(None).expect("all of them"),
            6 => {
                let second = host.create_portfolio("Second", Eur).expect("create");
                rewrite(&mut host, &|ledger| {
                    ledger.transactions.push(PortfolioTransaction {
                        id: 9_002,
                        portfolio_id: second,
                        kind: PortfolioTransactionType::Buy,
                        ..last.clone()
                    });
                });
            }
            7 => {
                portfolio.is_archived = true;
                host.update_portfolio(portfolio).expect("archive");
            }
            8 => host.select(Some(1)).expect("the archived one"),
            9 => {
                portfolio.base_currency = Usd;
                portfolio.name = "Renamed".to_owned();
                portfolio.is_archived = false;
                host.update_portfolio(portfolio).expect("rename");
            }
            10 => host.reload(),
            // A sale of more than there is: the ledger cannot be replayed.
            11 => rewrite(&mut host, &|ledger| {
                ledger.transactions.push(PortfolioTransaction {
                    id: 9_003,
                    portfolio_id: 1,
                    kind: PortfolioTransactionType::Sell,
                    quantity: 1e6,
                    ..last.clone()
                });
            }),
            12 => rewrite(&mut host, &|ledger| {
                ledger.transactions.retain(|trade| trade.id != 9_003);
            }),
            _ => {}
        }
        drop(host);
        if step % 3 == 0 {
            fixture.tick(7);
        }
        for section in PortfolioSection::ALL {
            let shown = settled(&mut kept, &mut kept_screen, &fixture, section);
            let (mut new, mut screen) = open(&fixture);
            let expected = settled(&mut new, &mut screen, &fixture, section);
            assert_eq!(shown, expected, "{section:?} after step {step}");
            pages.insert(shown);
        }
    }
    assert!(pages.len() > 30, "the changes show: {} pages", pages.len());
}
