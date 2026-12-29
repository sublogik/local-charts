//! Paper-trading storage. `PaperTradingEngine` persists whole snapshots, so each save makes the
//! paper tables equal to one, in one transaction, and writes only the rows that differ. Ported
//! from `AppDatabase+PaperTrading.swift`.

use crate::model::paper::{PaperAccount, PaperTradingSnapshot};
use crate::store::{Document, Store};
use rusqlite::params;
use rusqlite::types::ValueRef;
use serde::Serialize;

const KEY_SELECTED_ACCOUNT: &str = "paper.selectedAccountID";
const KEY_QUOTES: &str = "paper.quotes";

impl Document for PaperAccount {
    fn document_id(&self) -> String {
        self.id.to_string()
    }
}

impl Store {
    /// A row that no longer decodes fails the read: dropping a fill or order would silently
    /// change the account's cash and positions.
    pub fn paper_trading(&self) -> rusqlite::Result<PaperTradingSnapshot> {
        Ok(PaperTradingSnapshot {
            accounts: self.documents_strict("paper_account")?,
            orders: self.payloads_strict("SELECT payload FROM paper_order ORDER BY rowid")?,
            fills: self.payloads_strict("SELECT payload FROM paper_fill ORDER BY rowid")?,
            positions: self.payloads_strict("SELECT payload FROM paper_position ORDER BY rowid")?,
            order_events: self
                .payloads_strict("SELECT payload FROM paper_order_event ORDER BY rowid")?,
            closed_trades: self
                .payloads_strict("SELECT payload FROM paper_closed_trade ORDER BY rowid")?,
            journal: self.payloads_strict("SELECT payload FROM paper_journal ORDER BY rowid")?,
            selected_account_id: self.setting_strict(KEY_SELECTED_ACCOUNT)?,
            quotes: self.setting_strict(KEY_QUOTES)?.unwrap_or_default(),
        })
    }

    pub fn save_paper_trading(&self, snapshot: &PaperTradingSnapshot) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            self.replace_documents("paper_account", &snapshot.accounts)?;
            self.replace_paper_rows("paper_order", &snapshot.orders, |order| order.account_id)?;
            self.replace_paper_rows("paper_fill", &snapshot.fills, |fill| fill.account_id)?;
            self.replace_paper_rows("paper_position", &snapshot.positions, |position| {
                position.account_id
            })?;
            self.replace_paper_rows("paper_order_event", &snapshot.order_events, |event| {
                event.account_id
            })?;
            self.replace_paper_rows("paper_closed_trade", &snapshot.closed_trades, |trade| {
                trade.account_id
            })?;
            self.replace_paper_rows("paper_journal", &snapshot.journal, |entry| entry.account_id)?;

            match snapshot.selected_account_id {
                Some(id) => self.set_setting(KEY_SELECTED_ACCOUNT, &id)?,
                None => self.remove_setting(KEY_SELECTED_ACCOUNT)?,
            }
            if snapshot.quotes.is_empty() {
                self.remove_setting(KEY_QUOTES)?;
            } else {
                self.set_setting(KEY_QUOTES, &snapshot.quotes)?;
            }
            self.track_paper(snapshot)?;
            Ok(())
        })
    }

    /// Makes `items` the rows of one account-scoped collection, kept in engine order via the
    /// rowid. The history only grows at its end, so the stored rows are compared in place and an
    /// order costs the few rows it adds or changes, not the whole history again.
    fn replace_paper_rows<T: Serialize>(
        &self,
        table: &str,
        items: &[T],
        account_id: impl Fn(&T) -> u64,
    ) -> rusqlite::Result<()> {
        let mut wanted = items.iter();
        let mut changed = Vec::new();
        let mut surplus: Option<i64> = None;
        {
            let mut statement = self.connection.prepare(&format!(
                "SELECT rowid, account_id, payload FROM {table} ORDER BY rowid"
            ))?;
            let mut stored = statement.query([])?;
            while let Some(row) = stored.next()? {
                let rowid: i64 = row.get(0)?;
                let Some(item) = wanted.next() else {
                    surplus = Some(rowid);
                    break;
                };
                let (account, payload) = (account_id(item).to_string(), json(item)?);
                if row.get_ref(1)? != ValueRef::Text(account.as_bytes())
                    || row.get_ref(2)? != ValueRef::Text(payload.as_bytes())
                {
                    changed.push((rowid, account, payload));
                }
            }
        }
        if let Some(first) = surplus {
            self.connection
                .execute(&format!("DELETE FROM {table} WHERE rowid >= ?1"), [first])?;
        }
        let mut update = self.connection.prepare(&format!(
            "UPDATE {table} SET account_id = ?2, payload = ?3 WHERE rowid = ?1"
        ))?;
        for (rowid, account, payload) in changed {
            update.execute(params![rowid, account, payload])?;
        }
        let mut insert = self.connection.prepare(&format!(
            "INSERT INTO {table} (account_id, payload) VALUES (?1, ?2)"
        ))?;
        for item in wanted {
            insert.execute(params![account_id(item).to_string(), json(item)?])?;
        }
        Ok(())
    }
}

fn json<T: Serialize>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::paper::PaperQuote;
    use std::collections::HashMap;

    #[test]
    fn paper_snapshot_round_trips() {
        let store = Store::open_in_memory().expect("open");
        let snapshot = PaperTradingSnapshot {
            accounts: vec![PaperAccount::new(3, "Main", 1_000)],
            selected_account_id: Some(3),
            quotes: HashMap::from([(
                "binance:BTCUSDT".to_owned(),
                PaperQuote {
                    instrument_key: "binance:BTCUSDT".to_owned(),
                    bid: Some(49_999.0),
                    ask: Some(50_001.0),
                    last: Some(50_000.0),
                    timestamp: 2_000,
                    is_market_open: true,
                },
            )]),
            ..Default::default()
        };
        store.save_paper_trading(&snapshot).expect("save");

        let loaded = store.paper_trading().expect("load");
        assert_eq!(loaded.accounts.len(), 1);
        assert_eq!(loaded.accounts[0].id, 3);
        assert_eq!(loaded.selected_account_id, Some(3));
        assert_eq!(loaded.quotes.len(), 1);
        assert_eq!(loaded.quotes["binance:BTCUSDT"].last, Some(50_000.0));
    }

    // MARK: Sync tracking

    use crate::model::paper::engine::PaperTradingEngine;
    use crate::model::paper::{
        PaperCurrency, PaperInstrument, PaperOrderRequest, PaperOrderSide, PaperOrderType,
        PaperTimeInForce,
    };
    use crate::store::sync::{Load, OutboxOp, OutboxState};
    use crate::sync::record::policy::EntityKind;

    fn syncing_store() -> Store {
        let store = Store::open_in_memory().expect("open");
        let mut state = store.ensure_sync_state("Mac", "hw").expect("state");
        state.enabled = true;
        store.save_sync_state(&state).expect("enable");
        store
    }

    fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i64)
    }

    fn quote(last: f64, timestamp: i64) -> PaperQuote {
        PaperQuote {
            instrument_key: "Binance:BTCUSDT".to_owned(),
            bid: Some(last - 0.5),
            ask: Some(last + 0.5),
            last: Some(last),
            timestamp,
            is_market_open: true,
        }
    }

    fn market_buy(account_id: u64) -> PaperOrderRequest {
        PaperOrderRequest {
            account_id,
            instrument: PaperInstrument::chart(
                "BTCUSDT",
                "BTCUSDT",
                local_charts_market_core::DataSource::Binance,
            ),
            side: PaperOrderSide::Buy,
            kind: PaperOrderType::Market,
            quantity: 1.0,
            limit_price: None,
            stop_price: None,
            time_in_force: PaperTimeInForce::GoodTilCanceled,
            take_profit: None,
            stop_loss: None,
        }
    }

    /// A snapshot with `names` as accounts, the first one holding a fill.
    fn traded(names: &[&str]) -> (PaperTradingSnapshot, Vec<u64>) {
        let mut engine = PaperTradingEngine::new(PaperTradingSnapshot::default());
        let accounts: Vec<u64> = names
            .iter()
            .map(|name| {
                engine
                    .create_account(name, PaperCurrency::Usd, 100_000.0, Default::default())
                    .unwrap()
            })
            .collect();
        engine.process(quote(100.0, now())).unwrap();
        engine.submit(market_buy(accounts[0])).unwrap();
        (engine.snapshot().clone(), accounts)
    }

    fn outbox_ids(store: &Store) -> Vec<(String, OutboxOp, OutboxState)> {
        store
            .outbox()
            .unwrap()
            .into_iter()
            .filter(|row| row.kind == EntityKind::PaperAccount)
            .map(|row| (row.sync_id, row.op, row.state))
            .collect()
    }

    fn bundle(store: &Store, local: u64) -> serde_json::Value {
        let sync_id = store.id_space().to_global(local).to_string();
        let Load::Found(entity) = store
            .load_projected(EntityKind::PaperAccount, &sync_id)
            .unwrap()
        else {
            panic!("account {local} has no bundle");
        };
        serde_json::from_slice(&entity.payload).unwrap()
    }

    #[test]
    fn an_account_syncs_as_one_bundle_under_shared_ids() {
        let store = syncing_store();
        let (snapshot, accounts) = traded(&["Paper"]);
        store.save_paper_trading(&snapshot).unwrap();
        let ids = store.id_space();
        let shared = ids.to_global(accounts[0]).to_string();
        assert_eq!(
            outbox_ids(&store),
            [(shared, OutboxOp::Upsert, OutboxState::Pending)]
        );
        let bundle = bundle(&store, accounts[0]);
        let device = store.sync_state().unwrap().unwrap().device_id;
        assert_eq!(bundle["owner"], device.as_str());
        assert_eq!(bundle["account"]["id"], ids.to_global(accounts[0]));
        assert_eq!(bundle["orders"].as_array().unwrap().len(), 1);
        assert_eq!(
            bundle["orders"][0]["account_id"],
            ids.to_global(accounts[0])
        );
        assert_eq!(bundle["fills"][0]["order_id"], bundle["orders"][0]["id"]);
        assert!(bundle["orders"][0]["id"].as_u64().unwrap() >= crate::model::ids::GLOBAL_BASE);
        // The tables keep the small ids.
        assert_eq!(store.paper_trading().unwrap().accounts[0].id, accounts[0]);
    }

    #[test]
    fn a_save_that_changes_nothing_about_an_account_queues_nothing() {
        let store = syncing_store();
        let (snapshot, _) = traded(&["Paper"]);
        store.save_paper_trading(&snapshot).unwrap();
        let before = store.outbox().unwrap();
        // A quote moving is not a change to the account.
        let mut moved = snapshot.clone();
        moved
            .quotes
            .insert("Binance:BTCUSDT".into(), quote(150.0, 5));
        store.save_paper_trading(&moved).unwrap();
        assert_eq!(store.outbox().unwrap(), before);
    }

    #[test]
    fn a_burst_of_fills_uploads_once_after_the_first_deadline() {
        let store = syncing_store();
        let (snapshot, _) = traded(&["Paper"]);
        store.save_paper_trading(&snapshot).unwrap();
        let first = store.outbox().unwrap()[0]
            .next_attempt_ms
            .expect("debounced");
        let mut changed = snapshot.clone();
        changed.accounts[0].cash_balance -= 1.0;
        store.save_paper_trading(&changed).unwrap();
        let rows = store.outbox().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].next_attempt_ms, Some(first), "the deadline holds");
        assert!(first >= now());
    }

    #[test]
    fn deleting_an_account_queues_its_delete_and_keeps_the_others() {
        let store = syncing_store();
        let (snapshot, accounts) = traded(&["One", "Two"]);
        store.save_paper_trading(&snapshot).unwrap();
        for row in store.outbox().unwrap() {
            store.remove_outbox(row.seq).unwrap();
            store
                .ack_saved(
                    row.seq,
                    row.kind,
                    &row.sync_id,
                    "h",
                    crate::store::sync::CloudVersion {
                        system_fields: &[1],
                        server_modified_ms: None,
                    },
                    0,
                )
                .unwrap();
        }
        let mut after = snapshot.clone();
        after.accounts.retain(|a| a.id != accounts[1]);
        store.save_paper_trading(&after).unwrap();
        let ids = store.id_space();
        let deleted: Vec<_> = outbox_ids(&store)
            .into_iter()
            .filter(|row| row.1 == OutboxOp::Delete)
            .collect();
        assert_eq!(
            deleted,
            [(
                ids.to_global(accounts[1]).to_string(),
                OutboxOp::Delete,
                OutboxState::Pending
            )]
        );
    }

    #[test]
    fn the_owner_is_part_of_the_bundle_and_absent_means_this_mac() {
        let store = syncing_store();
        let (snapshot, accounts) = traded(&["Paper"]);
        store.save_paper_trading(&snapshot).unwrap();
        store
            .set_paper_owner(&accounts[0].to_string(), Some("other-mac"))
            .unwrap();
        assert_eq!(bundle(&store, accounts[0])["owner"], "other-mac");
        // Taking it back: absent means this Mac.
        store
            .set_paper_owner(&accounts[0].to_string(), None)
            .unwrap();
        let device = store.sync_state().unwrap().unwrap().device_id;
        assert_eq!(bundle(&store, accounts[0])["owner"], device.as_str());
    }

    #[test]
    fn reconcile_finds_accounts_written_before_sync_was_on() {
        let store = Store::open_in_memory().unwrap();
        let (snapshot, accounts) = traded(&["Paper"]);
        store.save_paper_trading(&snapshot).unwrap();
        let mut state = store.ensure_sync_state("Mac", "hw").unwrap();
        state.enabled = true;
        store.save_sync_state(&state).unwrap();
        assert!(outbox_ids(&store).is_empty());
        let done = store.reconcile_stored().unwrap();
        assert_eq!(done.upserts, 1);
        assert_eq!(
            outbox_ids(&store)[0].0,
            store.id_space().to_global(accounts[0]).to_string()
        );
    }

    #[test]
    fn the_paper_trading_switch_stops_tracking() {
        let store = syncing_store();
        store
            .set_category_enabled(crate::sync::record::policy::Category::PaperTrading, false)
            .unwrap();
        let (snapshot, _) = traded(&["Paper"]);
        store.save_paper_trading(&snapshot).unwrap();
        assert!(outbox_ids(&store).is_empty());
    }

    /// What a save did when it deleted and inserted every row.
    fn save_by_rewriting(store: &Store, snapshot: &PaperTradingSnapshot) -> rusqlite::Result<()> {
        store.in_transaction(|| {
            for table in OWNED {
                store
                    .connection
                    .execute(&format!("DELETE FROM {table}"), [])?;
            }
            store.save_paper_trading(snapshot)
        })
    }

    const OWNED: [&str; 6] = [
        "paper_order",
        "paper_fill",
        "paper_position",
        "paper_order_event",
        "paper_closed_trade",
        "paper_journal",
    ];

    /// The rows as text, in the order a load reads them.
    fn rows(store: &Store, sql: &str) -> Vec<Vec<String>> {
        let mut statement = store.connection.prepare(sql).unwrap();
        let columns = statement.column_count();
        statement
            .query_map([], |row| {
                (0..columns)
                    .map(|at| Ok(format!("{:?}", row.get_ref(at)?)))
                    .collect()
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn everything(store: &Store) -> Vec<Vec<Vec<String>>> {
        OWNED
            .iter()
            .map(|table| format!("SELECT account_id, payload FROM {table} ORDER BY rowid"))
            .chain([
                "SELECT * FROM paper_account ORDER BY position".to_owned(),
                "SELECT * FROM setting WHERE key <> 'paper.quotes' ORDER BY key".to_owned(),
                "SELECT * FROM sync_entity ORDER BY entity_type, sync_id".to_owned(),
                "SELECT * FROM sync_outbox ORDER BY seq".to_owned(),
            ])
            .map(|sql| rows(store, &sql))
            .collect()
    }

    /// Rows are written in place, so a save must leave what deleting and inserting all of them
    /// left: also after rows went from the middle, and over rows this build cannot read.
    #[test]
    fn a_save_leaves_the_rows_and_the_uploads_that_rewriting_everything_left() {
        use crate::model::paper::PaperOrderChanges;
        let clock = crate::clock::stopped::Stopped::new(1_700_000_000_000);
        let path = crate::store::other_writer::database("paper-rows");
        {
            let store = Store::open(&path).unwrap();
            let mut state = store.ensure_sync_state("Mac", "hw").unwrap();
            state.enabled = true;
            store.save_sync_state(&state).unwrap();
        }
        // The same device twice, so that both stores name everything alike.
        let copy = path.with_file_name("copy.sqlite");
        std::fs::copy(&path, &copy).unwrap();
        let (store, rewriting) = (Store::open(&path).unwrap(), Store::open(&copy).unwrap());

        let mut engine = PaperTradingEngine::new(PaperTradingSnapshot::default());
        let mut accounts = Vec::new();
        for step in 0..400i64 {
            let now = 1_700_000_000_000 + step * 1_000;
            clock.set(now);
            let price = 100.0 + (step * 37 % 23) as f64;
            if accounts.len() < 3 {
                let id = engine.create_account("T", PaperCurrency::Usd, 1e5, Default::default());
                accounts.push(id.unwrap());
            }
            let account = accounts[(step % 3) as usize];
            engine.process(quote(price, now)).unwrap();
            let working = engine
                .snapshot()
                .orders
                .iter()
                .filter(|order| order.status.is_working())
                .map(|order| order.id)
                .nth((step % 4) as usize);
            let mut order = market_buy(account);
            match (step % 11, working) {
                (0 | 5, _) => {
                    order.take_profit = Some(price + 9.0);
                    order.stop_loss = Some(price - 9.0);
                    engine.submit(order).unwrap();
                }
                (1 | 6, _) => {
                    order.side = PaperOrderSide::Sell;
                    engine.submit(order).unwrap();
                }
                (2 | 7, _) => {
                    order.kind = PaperOrderType::Limit;
                    order.limit_price = Some(price - 5.0);
                    engine.submit(order).unwrap();
                }
                (3, Some(id)) => engine.cancel(id).unwrap(),
                (4, Some(id)) => {
                    let changes = PaperOrderChanges {
                        quantity: Some(2.0),
                        ..Default::default()
                    };
                    engine.modify(id, changes).unwrap();
                }
                _ => {}
            }
            // The rows of the one between two others go, and those after them move up.
            if step % 90 == 44 {
                let settings = Default::default();
                let currency = PaperCurrency::Usd;
                engine
                    .reset_account(accounts[1], currency, 1e5, settings)
                    .unwrap();
            }
            if step % 90 == 89 {
                engine.delete_account(accounts.remove(1)).unwrap();
            }
            if step % 70 == 69 {
                for store in [&store, &rewriting] {
                    store
                        .connection
                        .execute_batch(
                            "UPDATE paper_fill SET payload = '{' WHERE rowid % 5 = 0;
                             UPDATE paper_journal SET payload = x'00' WHERE rowid % 7 = 0;
                             DELETE FROM paper_order_event WHERE rowid % 3 = 0;",
                        )
                        .unwrap();
                }
            }
            store.save_paper_trading(engine.snapshot()).unwrap();
            save_by_rewriting(&rewriting, engine.snapshot()).unwrap();
            assert_eq!(everything(&store), everything(&rewriting), "step {step}");
            let loaded = store.paper_trading().unwrap();
            assert_eq!(&loaded, engine.snapshot(), "step {step}");
        }
        assert!(engine.snapshot().closed_trades.len() > 20);
    }

    /// A disk that fills up or a table that locks midway: the rows already written go back too.
    #[test]
    fn a_save_that_fails_halfway_leaves_every_row_as_it_was() {
        let store = Store::open_in_memory().unwrap();
        let mut engine = PaperTradingEngine::new(PaperTradingSnapshot::default());
        let settings = Default::default();
        let account = engine
            .create_account("T", PaperCurrency::Usd, 1e5, settings)
            .unwrap();
        engine
            .process(quote(100.0, crate::clock::now_ms()))
            .unwrap();
        for _ in 0..3 {
            let mut order = market_buy(account);
            order.kind = PaperOrderType::Limit;
            order.limit_price = Some(90.0);
            engine.submit(order).unwrap();
        }
        store.save_paper_trading(engine.snapshot()).unwrap();
        let before = everything(&store);

        let first = engine.snapshot().orders[0].id;
        engine.cancel(first).unwrap();
        // FAIL, unlike a full disk, undoes nothing by itself. The orders come before the events.
        store
            .connection
            .execute_batch(
                "CREATE TEMP TRIGGER stop BEFORE INSERT ON main.paper_order_event
                 WHEN (SELECT count(*) FROM main.paper_order WHERE payload LIKE '%\"canceled\"%') > 0
                 BEGIN SELECT RAISE(FAIL, 'the disk is full'); END",
            )
            .unwrap();
        let error = store.save_paper_trading(engine.snapshot()).unwrap_err();
        assert!(error.to_string().contains("the disk is full"), "{error}");
        assert_eq!(everything(&store), before);
        store
            .connection
            .execute_batch("DROP TRIGGER temp.stop")
            .unwrap();
        store.save_paper_trading(engine.snapshot()).unwrap();
        assert_eq!(&store.paper_trading().unwrap(), engine.snapshot());
    }

    #[test]
    fn an_empty_snapshot_is_clean() {
        let store = Store::open_in_memory().expect("open");
        store
            .save_paper_trading(&PaperTradingSnapshot::default())
            .expect("save empty");
        let loaded = store.paper_trading().expect("load");
        assert!(loaded.accounts.is_empty());
        assert_eq!(loaded.selected_account_id, None);
        assert!(loaded.quotes.is_empty());
    }

    #[test]
    fn unreadable_paper_setting_fails_the_load() {
        let store = Store::open_in_memory().expect("open");
        store
            .connection
            .execute(
                "INSERT INTO setting (key, value) VALUES ('paper.selectedAccountID', 'bad')",
                [],
            )
            .expect("seed");
        assert!(store.paper_trading().is_err());
    }
}
