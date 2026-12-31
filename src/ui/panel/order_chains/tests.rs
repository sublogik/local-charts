use super::*;
use crate::model::panel::order_chains::{
    AssetType, ChainOrigin, DAY_MS, PRIVACY_MASK, RawExecution, TradeSide, build_snapshot,
};
use crate::ui::render_tests::{Screen, gallery_dir};
use crate::ui::theme::{self, AppTheme};
use eframe::egui::vec2;
use std::collections::HashMap;

const SAMPLE_NOW: i64 = 1_760_864_000_000;

pub(crate) fn sample_snapshot() -> ChainSnapshot {
    let exp1 = SAMPLE_NOW / DAY_MS + 18;
    let exp2 = SAMPLE_NOW / DAY_MS + 46;
    let execs = vec![
        // AAPL rolled short put (open winner, 1 roll)
        RawExecution {
            id: "1".into(),
            origin: ChainOrigin::Paper,
            account: "Paper Main".into(),
            underlying: "AAPL".into(),
            instrument_key: "AAPL_200P".into(),
            display_symbol: "AAPL 20 Jun 26 200 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp1), strike: 200.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Sell,
            quantity: 2.0,
            price: 3.15,
            commission: 1.30,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 14 * DAY_MS,
            order_group_key: Some("ord-1".into()),
        },
        RawExecution {
            id: "2".into(),
            origin: ChainOrigin::Paper,
            account: "Paper Main".into(),
            underlying: "AAPL".into(),
            instrument_key: "AAPL_200P".into(),
            display_symbol: "AAPL 20 Jun 26 200 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp1), strike: 200.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Buy,
            quantity: 2.0,
            price: 1.85,
            commission: 1.30,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 6 * DAY_MS,
            order_group_key: Some("ord-2".into()),
        },
        RawExecution {
            id: "3".into(),
            origin: ChainOrigin::Paper,
            account: "Paper Main".into(),
            underlying: "AAPL".into(),
            instrument_key: "AAPL_195P".into(),
            display_symbol: "AAPL 18 Jul 26 195 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp2), strike: 195.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Sell,
            quantity: 2.0,
            price: 3.60,
            commission: 1.30,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 6 * DAY_MS,
            order_group_key: Some("ord-2".into()),
        },
        // SPY Iron Condor (open slight loser)
        RawExecution {
            id: "4".into(),
            origin: ChainOrigin::Ibkr,
            account: "U1234567".into(),
            underlying: "SPY".into(),
            instrument_key: "SPY_520P".into(),
            display_symbol: "SPY 18 Jul 26 520 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp2), strike: 520.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Buy,
            quantity: 1.0,
            price: 1.40,
            commission: 0.65,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 4 * DAY_MS,
            order_group_key: Some("ic-1".into()),
        },
        RawExecution {
            id: "5".into(),
            origin: ChainOrigin::Ibkr,
            account: "U1234567".into(),
            underlying: "SPY".into(),
            instrument_key: "SPY_530P".into(),
            display_symbol: "SPY 18 Jul 26 530 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp2), strike: 530.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Sell,
            quantity: 1.0,
            price: 2.85,
            commission: 0.65,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 4 * DAY_MS,
            order_group_key: Some("ic-1".into()),
        },
        RawExecution {
            id: "6".into(),
            origin: ChainOrigin::Ibkr,
            account: "U1234567".into(),
            underlying: "SPY".into(),
            instrument_key: "SPY_580C".into(),
            display_symbol: "SPY 18 Jul 26 580 C".into(),
            asset: AssetType::Option { expiry_day: Some(exp2), strike: 580.0, is_call: true },
            multiplier: 100.0,
            side: TradeSide::Sell,
            quantity: 1.0,
            price: 2.50,
            commission: 0.65,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 4 * DAY_MS,
            order_group_key: Some("ic-1".into()),
        },
        RawExecution {
            id: "7".into(),
            origin: ChainOrigin::Ibkr,
            account: "U1234567".into(),
            underlying: "SPY".into(),
            instrument_key: "SPY_590C".into(),
            display_symbol: "SPY 18 Jul 26 590 C".into(),
            asset: AssetType::Option { expiry_day: Some(exp2), strike: 590.0, is_call: true },
            multiplier: 100.0,
            side: TradeSide::Buy,
            quantity: 1.0,
            price: 1.15,
            commission: 0.65,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 4 * DAY_MS,
            order_group_key: Some("ic-1".into()),
        },
        // NVDA Vertical (closed winner)
        RawExecution {
            id: "8".into(),
            origin: ChainOrigin::Paper,
            account: "Paper Main".into(),
            underlying: "NVDA".into(),
            instrument_key: "NVDA_120P".into(),
            display_symbol: "NVDA 20 Jun 26 120 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp1), strike: 120.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Sell,
            quantity: 3.0,
            price: 2.60,
            commission: 1.95,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 20 * DAY_MS,
            order_group_key: Some("nvda-1".into()),
        },
        RawExecution {
            id: "9".into(),
            origin: ChainOrigin::Paper,
            account: "Paper Main".into(),
            underlying: "NVDA".into(),
            instrument_key: "NVDA_115P".into(),
            display_symbol: "NVDA 20 Jun 26 115 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp1), strike: 115.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Buy,
            quantity: 3.0,
            price: 1.25,
            commission: 1.95,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 20 * DAY_MS,
            order_group_key: Some("nvda-1".into()),
        },
        RawExecution {
            id: "10".into(),
            origin: ChainOrigin::Paper,
            account: "Paper Main".into(),
            underlying: "NVDA".into(),
            instrument_key: "NVDA_120P".into(),
            display_symbol: "NVDA 20 Jun 26 120 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp1), strike: 120.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Buy,
            quantity: 3.0,
            price: 0.90,
            commission: 1.95,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 10 * DAY_MS,
            order_group_key: Some("nvda-2".into()),
        },
        RawExecution {
            id: "11".into(),
            origin: ChainOrigin::Paper,
            account: "Paper Main".into(),
            underlying: "NVDA".into(),
            instrument_key: "NVDA_115P".into(),
            display_symbol: "NVDA 20 Jun 26 115 P".into(),
            asset: AssetType::Option { expiry_day: Some(exp1), strike: 115.0, is_call: false },
            multiplier: 100.0,
            side: TradeSide::Sell,
            quantity: 3.0,
            price: 0.35,
            commission: 1.95,
            realized_pnl: None,
            timestamp_ms: SAMPLE_NOW - 10 * DAY_MS,
            order_group_key: Some("nvda-2".into()),
        },
    ];
    let mut marks = HashMap::new();
    marks.insert("AAPL_195P".into(), 2.40);
    marks.insert("SPY_520P".into(), 1.30);
    marks.insert("SPY_530P".into(), 3.10);
    marks.insert("SPY_580C".into(), 2.95);
    marks.insert("SPY_590C".into(), 1.25);
    build_snapshot(&execs, &[], &marks, SAMPLE_NOW, true, true)
}

fn frame_texts(output: &egui::FullOutput) -> Vec<String> {
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn privacy_mode_masks_all_currency_and_account_strings() {
    let snap = sample_snapshot();
    let mut view = OrderChainsView::default();
    view.expand(snap.chains[0].id.clone());
    view.expand(snap.chains[1].id.clone());

    let mut screen = Screen::new(vec2(860.0, 560.0));
    let ctx_info = OrderChainsContext {
        linked_symbol: Some("AAPL"),
        linked: true,
        privacy_mode: true,
        now_ms: SAMPLE_NOW,
    };
    let mut last = None;
    for _ in 0..2 {
        last = Some(screen.run(vec![], |ui| {
            view.show(ui, &snap, &ctx_info);
        }));
    }
    let frame = last.unwrap();
    let texts = frame_texts(&frame);
    assert!(texts.iter().any(|t| t.contains(PRIVACY_MASK)));
    assert!(
        !texts.iter().any(|t| t.contains('$')),
        "no dollar figure may leak in privacy mode: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("U1234567") || t.contains("Paper Main")),
        "no account name/number may leak in privacy mode: {texts:?}"
    );
}

#[test]
fn renders_empty_state_cleanly_in_both_widths() {
    let empty = ChainSnapshot::default();
    let mut view = OrderChainsView::default();
    for size in [vec2(320.0, 520.0), vec2(840.0, 520.0)] {
        let mut screen = Screen::new(size);
        let ctx_info = OrderChainsContext {
            linked_symbol: None,
            linked: false,
            privacy_mode: false,
            now_ms: SAMPLE_NOW,
        };
        let frame = screen.run(vec![], |ui| {
            view.show(ui, &empty, &ctx_info);
        });
        let texts = frame_texts(&frame);
        assert!(texts.iter().any(|t| t == "No order chains yet"));
    }
}

#[test]
#[ignore = "writes gallery PNGs when DEGENVIEW_GALLERY_DIR is set"]
fn gallery_of_order_chains() {
    if gallery_dir().is_none() {
        return;
    }
    let _theme = theme::RestoreDefaultTheme;
    let snap = sample_snapshot();
    for (look, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        // Wide view (880x580) with expanded roll chain
        {
            let mut view = OrderChainsView::default();
            view.expand(snap.chains[0].id.clone());
            let mut screen = Screen::new(vec2(880.0, 580.0));
            theme::apply(&screen.ctx, app_theme);
            let ctx_info = OrderChainsContext {
                linked_symbol: Some("AAPL"),
                linked: true,
                privacy_mode: false,
                now_ms: SAMPLE_NOW,
            };
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(vec![], |ui| {
                    egui::Frame::new().fill(theme::chrome()).show(ui, |ui| {
                        view.show(ui, &snap, &ctx_info);
                    });
                }));
            }
            screen.save(&format!("order-chains-wide-{look}"), last.unwrap());
        }
        // Narrow 320px sidebar/grid cell view with expanded roll chain
        {
            let mut view = OrderChainsView::default();
            view.expand(snap.chains[0].id.clone());
            let mut screen = Screen::new(vec2(320.0, 620.0));
            theme::apply(&screen.ctx, app_theme);
            let ctx_info = OrderChainsContext {
                linked_symbol: Some("AAPL"),
                linked: true,
                privacy_mode: false,
                now_ms: SAMPLE_NOW,
            };
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(vec![], |ui| {
                    egui::Frame::new().fill(theme::chrome()).show(ui, |ui| {
                        view.show(ui, &snap, &ctx_info);
                    });
                }));
            }
            screen.save(&format!("order-chains-narrow-{look}"), last.unwrap());
        }
    }
}
