use super::*;
use crate::host::portfolio::bench::Fixture;
use crate::service::work_queue::wait_until;
use crate::store::{SharedStore, Store};
use crate::ui::render_tests::Screen;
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
