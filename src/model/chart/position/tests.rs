use super::*;

#[test]
fn profitable_short_keeps_direction_and_profit_independent() {
    let pos = ChartPosition {
        id: "p1".into(),
        origin: PositionOrigin::Paper,
        paper_account_id: Some(1),
        instrument_key: "ibkr:MES".into(),
        signed_quantity: -2.0,
        average_entry_price: 5000.0,
        multiplier: 5.0,
        tick_size: 0.25,
        quantity_increment: 1.0,
        currency: "USD".into(),
        unrealized_pnl: PnlState::Live(25.0),
        mark_price: Some(4997.5),
        realized_pnl: None,
        exits: Vec::new(),
    };
    assert_eq!(pos.side(), PositionSide::Short);
    assert_eq!(
        format_signed_size(pos.signed_quantity, pos.quantity_increment, false),
        format!("{MINUS}2")
    );
    assert_eq!(format_pnl(pos.unrealized_pnl, &pos.currency, false), "+25.00 USD");
    assert_eq!(pos.unrealized_pnl.sign(&pos.currency, false), PnlSign::Profit);
}

#[test]
fn flat_pnl_has_no_sign_and_neutral_tone() {
    assert_eq!(format_pnl(PnlState::Live(0.0), "USD", false), "0.00 USD");
    assert_eq!(format_pnl(PnlState::Live(-0.001), "USD", false), "0.00 USD");
    assert_eq!(PnlState::Live(-0.001).sign("USD", false), PnlSign::Flat);
    assert_eq!(format_money_with_currency(-0.004, "USD"), "0.00 USD");
}

#[test]
fn stale_quote_never_reads_as_live_profit_or_loss() {
    let state = PnlState::Stale(Some(125.0));
    assert_eq!(format_pnl(state, "USD", false), "Stale");
    assert_eq!(state.sign("USD", false), PnlSign::Stale);
}

#[test]
fn privacy_mode_masks_sizes_and_money_without_color_leak() {
    assert_eq!(format_signed_size(-2.0, 1.0, true), PRIVACY_MASK);
    assert_eq!(format_exit_size(2.0, 1.0, true), PRIVACY_MASK);
    assert_eq!(format_pnl(PnlState::Live(25.0), "USD", true), PRIVACY_MASK);
    assert_eq!(PnlState::Live(25.0).sign("USD", true), PnlSign::Masked);
    assert_eq!(
        format_projected_pnl(Some(-150.0), "USD", true),
        PRIVACY_MASK
    );
}

#[test]
fn projected_pnl_and_distances_work_for_long_short_and_partial_exits() {
    // Short 2 @ 100.00, target at 95.00 (partial qty 1), stop at 102.50 (qty 2)
    assert_eq!(
        projected_pnl(PositionSide::Short, 100.0, 95.0, 1.0, 10.0),
        Some(50.0)
    );
    assert_eq!(
        projected_pnl(PositionSide::Short, 100.0, 102.5, 2.0, 10.0),
        Some(-50.0)
    );

    let tp_dist = level_distance(PositionSide::Short, 100.0, 95.0, 0.25).unwrap();
    assert!((tp_dist.favorable_percent - 5.0).abs() < 1e-9);
    assert!((tp_dist.favorable_ticks.unwrap() - 20.0).abs() < 1e-9);
    assert_eq!(format_distance_percent(tp_dist.favorable_percent), "+5.00%");
    assert_eq!(format_distance_ticks(tp_dist.favorable_ticks.unwrap()), "+20 ticks");

    let sl_dist = level_distance(PositionSide::Short, 100.0, 102.5, 0.25).unwrap();
    assert!((sl_dist.favorable_percent + 2.5).abs() < 1e-9);
    assert!((sl_dist.favorable_ticks.unwrap() + 10.0).abs() < 1e-9);
    assert_eq!(
        format_distance_percent(sl_dist.favorable_percent),
        format!("{MINUS}2.50%")
    );
    assert_eq!(
        format_distance_ticks(sl_dist.favorable_ticks.unwrap()),
        format!("{MINUS}10 ticks")
    );
}

#[test]
fn linked_grid_resolution_respects_explicit_choices_when_focus_changes() {
    // Unset: single chart is always Compact.
    assert_eq!(
        resolve_display_mode(None, false, false),
        PositionDisplayMode::Compact
    );
    // Unset in linked grid: Compact on active chart, MarkerOnly on unfocused charts.
    assert_eq!(
        resolve_display_mode(None, true, true),
        PositionDisplayMode::Compact
    );
    assert_eq!(
        resolve_display_mode(None, true, false),
        PositionDisplayMode::MarkerOnly
    );
    // Explicit choices always survive focus changes.
    assert_eq!(
        resolve_display_mode(Some(PositionDisplayMode::Compact), true, false),
        PositionDisplayMode::Compact
    );
    assert_eq!(
        resolve_display_mode(Some(PositionDisplayMode::MarkerOnly), true, true),
        PositionDisplayMode::MarkerOnly
    );
    assert_eq!(
        resolve_display_mode(Some(PositionDisplayMode::Hidden), true, true),
        PositionDisplayMode::Hidden
    );
    assert_eq!(
        resolve_display_mode(Some(PositionDisplayMode::Hidden), true, false),
        PositionDisplayMode::Hidden
    );
}

#[test]
fn ibkr_origin_never_allows_editing() {
    assert!(PositionOrigin::Paper.allows_editing());
    assert!(!PositionOrigin::Ibkr { paper: true }.allows_editing());
    assert!(!PositionOrigin::Ibkr { paper: false }.allows_editing());
}
