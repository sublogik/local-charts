//! This step reads. These tests go over the source itself, so that an order function cannot slip in
//! with a later change without someone taking a test out.

use std::path::{Path, PathBuf};

/// Everything the account pages are made of.
const OURS: &[&str] = &[
    "src/service/wiring/gateway_trading",
    "src/service/flex",
    "src/trading/ibkr",
    "src/host/account",
    "src/store/trade",
    "src/ui/account",
];

/// Every `ibapi` function that places, changes, cancels, previews or exercises, or that changes
/// the program's settings or order numbers.
const FORBIDDEN: &[&str] = &[
    "place_order",
    "submit_order",
    "submit_oca",
    "modify_order",
    "replace_order",
    "cancel_order",
    "cancel_all_orders",
    "global_cancel",
    "analyze_order",
    "what_if",
    "exercise_options",
    "auto_open_orders",
    "next_valid_order_id",
    "next_order_id",
    "replace_fa",
    "update_config",
    "client.order(",
    "order_builder",
    "encode_place",
    "OrderBuilder",
];

/// All that may be called on the client.
const QUESTIONS: &[&str] = &[
    "account_summary",
    "account_updates_multi",
    "all_open_orders",
    "completed_orders",
    "config",
    "executions",
    "handshake_managed_accounts",
    "is_connected",
    "link_state",
    "order_update_stream",
    "pnl",
    "pnl_single",
    "positions",
    "server_time",
];

fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

fn sources() -> Vec<(String, String)> {
    sources_in(OURS)
}

fn sources_in(dirs: &[&str]) -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    for dir in dirs {
        files(&root.join(dir), &mut found);
    }
    found
        .into_iter()
        .map(|path| {
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&path).unwrap();
            (name, text)
        })
        .filter(|(name, _)| !name.ends_with("tests/source.rs"))
        .collect()
}

#[test]
fn nothing_in_the_account_reader_can_send_change_or_cancel_an_order() {
    let sources = sources();
    assert!(sources.len() > 20, "the folders were found");
    check_read_only(sources);
}

#[test]
fn neither_market_data_nor_the_ibkr_ticket_or_ladder_can_write_an_order() {
    let sources = sources_in(&[
        "src/service/ibkr",
        "src/service/net/gateway",
        "src/service/wiring/gateway",
        "src/service/wiring/desktop",
        "src/model/book",
        "src/model/ticket",
        "src/ui/book",
        "src/ui/trade/ticket",
    ]);
    // The loopback server and its client tests deliberately exercise the order protocol.
    check_read_only(sources.into_iter().filter(|(name, _)| {
        !matches!(
            name.as_str(),
            "src/service/wiring/gateway/fake_tws.rs"
                | "src/service/wiring/gateway/trading_tests.rs"
        )
    }));
}

fn check_read_only(sources: impl IntoIterator<Item = (String, String)>) {
    for (name, text) in sources {
        // The one setting that is read has an order function's name inside its own.
        let text = text.replace("maintain_and_resubmit_orders_on_reconnect", "");
        for forbidden in FORBIDDEN {
            assert!(!text.contains(forbidden), "{name} has `{forbidden}`");
        }
    }
}

#[test]
fn only_one_file_holds_a_client_and_it_only_asks() {
    for (name, text) in sources() {
        if name.ends_with("gateway_trading/client.rs") {
            let flat: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            assert_eq!(
                flat.matches("self.client").count(),
                flat.matches("self.client.").count(),
                "the client is handed on"
            );
            for call in flat.split("self.client.").skip(1) {
                let function: String = call
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                assert!(
                    QUESTIONS.contains(&function.as_str()),
                    "client.rs calls `{function}`"
                );
            }
        } else {
            assert!(
                !text.contains("ibapi::client") && !text.contains("ibapi::Client"),
                "{name} names an ibapi client"
            );
        }
    }
}

#[test]
fn the_client_keeps_to_its_share_and_never_connects_again_by_itself() {
    let client = sources()
        .into_iter()
        .find(|(name, _)| name.ends_with("gateway_trading/client.rs"))
        .map(|(_, text)| text)
        .unwrap();
    for needed in [
        ".client_id(READER_CLIENT)",
        ".max_reconnect_attempts(0)",
        ".rate_limiter(message_rate::trading())",
        ".connect_with_notice_stream()",
    ] {
        assert_eq!(
            client.matches(needed).count(),
            1,
            "client.rs lacks `{needed}`"
        );
    }
}
