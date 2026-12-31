//! Pure conversion from [`PaperTradingSnapshot`] into Order Chains [`RawExecution`] and
//! [`RawPosition`] inputs.

use super::{
    AssetType, ChainOrigin, RawExecution, RawPosition, TradeSide, normalize_underlying,
};
use crate::model::paper::{
    PaperAssetClass, PaperInstrument, PaperOrderSide, PaperTradingSnapshot,
};
use local_charts_market_core::market::option;
use std::collections::HashMap;

/// Converts a [`PaperTradingSnapshot`] into broker-agnostic executions, open positions, and mark
/// prices ready for [`super::build_snapshot`].
pub fn extract_paper_inputs(
    snapshot: &PaperTradingSnapshot,
) -> (Vec<RawExecution>, Vec<RawPosition>, HashMap<String, f64>) {
    let accounts: HashMap<u64, &str> = snapshot
        .accounts
        .iter()
        .map(|a| (a.id, a.name.as_str()))
        .collect();

    let mut marks = HashMap::new();
    for (key, quote) in &snapshot.quotes {
        if let Some(mark) = quote_mark(quote.bid, quote.ask, quote.last) {
            marks.insert(key.clone(), mark);
        }
    }

    let executions = snapshot
        .fills
        .iter()
        .map(|fill| {
            let (underlying, asset) = classify_paper_instrument(&fill.instrument);
            let account = accounts
                .get(&fill.account_id)
                .copied()
                .unwrap_or("Paper")
                .to_owned();
            RawExecution {
                id: format!("paper-fill-{}", fill.id),
                origin: ChainOrigin::Paper,
                account,
                underlying,
                instrument_key: fill.instrument.key.clone(),
                display_symbol: fill.instrument.written(),
                asset,
                multiplier: fill.instrument.contract_multiplier.max(1.0),
                side: match fill.side {
                    PaperOrderSide::Buy => TradeSide::Buy,
                    PaperOrderSide::Sell => TradeSide::Sell,
                },
                quantity: fill.quantity,
                price: fill.price,
                commission: fill.commission,
                realized_pnl: None,
                timestamp_ms: fill.timestamp,
                order_group_key: Some(format!("paper-order-{}", fill.order_id)),
            }
        })
        .collect();

    let positions = snapshot
        .positions
        .iter()
        .filter(|pos| pos.signed_quantity.abs() > 1e-6)
        .map(|pos| {
            let (underlying, asset) = classify_paper_instrument(&pos.instrument);
            let account = accounts
                .get(&pos.account_id)
                .copied()
                .unwrap_or("Paper")
                .to_owned();
            let mark_price = marks.get(&pos.instrument.key).copied();
            RawPosition {
                origin: ChainOrigin::Paper,
                account,
                underlying,
                instrument_key: pos.instrument.key.clone(),
                display_symbol: pos.instrument.written(),
                asset,
                multiplier: pos.instrument.contract_multiplier.max(1.0),
                signed_quantity: pos.signed_quantity,
                avg_price: pos.average_entry_price,
                mark_price,
                unrealized_pnl: None,
                opened_at_ms: pos.opened_at,
            }
        })
        .collect();

    (executions, positions, marks)
}

fn quote_mark(bid: Option<f64>, ask: Option<f64>, last: Option<f64>) -> Option<f64> {
    match (bid, ask) {
        (Some(b), Some(a)) if b.is_finite() && a.is_finite() && b > 0.0 && a > 0.0 => {
            Some((b + a) * 0.5)
        }
        _ => last.filter(|p| p.is_finite() && *p >= 0.0),
    }
}

fn classify_paper_instrument(instrument: &PaperInstrument) -> (String, AssetType) {
    if let Some(occ) = instrument
        .source
        .option(&instrument.symbol)
        .or_else(|| option::parse(&instrument.symbol))
    {
        return (
            occ.root.to_ascii_uppercase(),
            AssetType::Option {
                expiry_day: Some(occ.expiry_day),
                strike: occ.strike(),
                is_call: occ.right == option::Right::Call,
            },
        );
    }
    let underlying = normalize_underlying(&instrument.written());
    let asset = match instrument.asset_class {
        PaperAssetClass::Stock => AssetType::Stock,
        PaperAssetClass::Futures => AssetType::Future,
        PaperAssetClass::Crypto => AssetType::Crypto,
        PaperAssetClass::Forex => AssetType::Forex,
        PaperAssetClass::Prediction => AssetType::Other,
    };
    (underlying, asset)
}
