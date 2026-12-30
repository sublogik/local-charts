use super::*;
use crate::model::alert::message::{DEFAULT_PRICE_ALERT_TEMPLATE, render};
use crate::model::alert::{AlertCurrency, AlertSound, AlertSoundChoice, AlertSoundRepeat};
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;

fn asset() -> AlertAsset {
    AlertAsset::new(
        InstrumentId::new(DataSource::Binance, "BTCUSDT"),
        "BTC",
        "Bitcoin",
    )
}

fn state() -> PriceAlertDraft {
    PriceAlertDraft::new(asset(), None)
}

#[test]
fn an_empty_sheet_cannot_be_saved() {
    let state = state();
    assert!(state.is_new() && !state.can_save());
    assert_eq!(state.summary(), None);
    assert_eq!(state.current_price(), None);
}

#[test]
fn targets_parse_as_positive_finite_numbers() {
    let mut state = state();
    for (text, expected) in [
        ("70000", Some(70_000.0)),
        ("  0.5 ", Some(0.5)),
        ("1e5", Some(100_000.0)),
        ("0", None),
        ("-3", None),
        ("abc", None),
        ("", None),
        ("NaN", None),
        ("inf", None),
    ] {
        state.target = text.into();
        assert_eq!(state.parsed_target(), expected, "{text:?}");
    }
}

#[test]
fn a_crossing_with_an_unusable_level_is_told_the_level_rule() {
    let mut state = state();
    state.direction = Direction::Crossing;
    for level in ["0", "-3"] {
        state.target = level.into();
        assert!(!state.can_save(), "{level:?}");
        assert_eq!(
            state.missing(),
            "An alert level must be above zero.",
            "{level:?} on a market whose prices are above zero"
        );
    }
}

#[test]
fn a_price_level_builds_a_crossing_condition_and_a_summary() {
    let mut state = state();
    state.target = "70000".into();
    assert_eq!(
        state.condition(),
        Some(AlertCondition::CrossesAbove { target: 70_000.0 })
    );
    assert_eq!(
        state.summary().as_deref(),
        Some("BTC crosses above $70,000.00 · once")
    );
    state.direction = Direction::Below;
    state.frequency = AlertFrequency::EveryTime;
    assert_eq!(
        state.summary().as_deref(),
        Some("BTC crosses below $70,000.00 · every time")
    );
}

#[test]
fn crossing_comes_first_and_builds_an_either_way_condition() {
    assert_eq!(Direction::ALL.len(), 5);
    assert_eq!(Direction::ALL[0], Direction::Crossing);
    assert_eq!(
        state().direction,
        Direction::Above,
        "the default is unchanged"
    );
    let mut state = state();
    state.direction = Direction::Crossing;
    state.target = "100".into();
    assert_eq!(
        state.condition(),
        Some(AlertCondition::Crosses { target: 100.0 })
    );
    assert_eq!(
        state.summary().as_deref(),
        Some("BTC crosses $100.00 · once")
    );
    assert_eq!(Direction::Crossing.title(), "Crossing");
    assert!(!Direction::Crossing.is_percent());
}

#[test]
fn a_saved_crossing_alert_reopens_as_a_crossing() {
    let saved = PriceAlert::new(asset(), AlertCondition::Crosses { target: 95.0 }, 3);
    let state = PriceAlertDraft::new(asset(), Some(saved.clone()));
    assert_eq!(state.direction, Direction::Crossing);
    assert_eq!(state.target, "95");
    assert_eq!(state.result(4).unwrap().condition, saved.condition);
}

#[test]
fn editing_a_crossing_target_keeps_it_crossing() {
    let saved = PriceAlert::new(asset(), AlertCondition::Crosses { target: 95.0 }, 3);
    let mut state = PriceAlertDraft::new(asset(), Some(saved));
    state.target = "120".into();
    assert_eq!(
        state.condition(),
        Some(AlertCondition::Crosses { target: 120.0 }),
        "a new level must not turn it into a one-sided alert"
    );
}

#[test]
fn crossing_suggests_levels_on_both_sides_and_warns_about_neither() {
    let mut state = state();
    state.direction = Direction::Crossing;
    state.set_current_price(Some(1_000.0));
    let offsets = state.offset_options();
    assert_eq!(
        offsets.iter().map(TargetOffset::label).collect::<Vec<_>>(),
        ["−5%", "−3%", "−1%", "0%", "+1%", "+3%", "+5%"]
    );
    assert_eq!(
        offsets
            .iter()
            .map(|offset| offset.target_text.as_str())
            .collect::<Vec<_>>(),
        [
            "950.00", "970.00", "990.00", "1000.00", "1010.00", "1030.00", "1050.00"
        ]
    );
    for level in ["900", "1000", "1100"] {
        state.target = level.into();
        let (text, tone) = state.target_hint().unwrap();
        assert_eq!(tone, HintTone::Neutral, "{level}");
        assert!(text.ends_with("from the current price"), "{text}");
    }
}

#[test]
fn percentage_alerts_need_a_reference_price() {
    let mut state = state();
    state.direction = Direction::Rises;
    state.percent = "10".into();
    assert!(!state.can_save(), "no price yet, nothing to count from");
    state.set_current_price(Some(100.0));
    assert_eq!(state.reference, Some(100.0));
    let condition = state.condition().unwrap();
    assert!((condition.target().unwrap() - 110.0).abs() < 1e-9);
    assert_eq!(
        state.summary().as_deref(),
        Some("BTC rises 10% to $110.00 · once")
    );
    // The reference is fixed when first seen; later prices do not move it.
    state.set_current_price(Some(200.0));
    assert_eq!(state.reference, Some(100.0));
    assert_eq!(state.current_price(), Some(200.0));
    state.direction = Direction::Falls;
    state.percent = "25".into();
    assert!((state.condition().unwrap().target().unwrap() - 75.0).abs() < 1e-9);
    assert_eq!(
        state.summary().as_deref(),
        Some("BTC falls 25% to $75.00 · once")
    );
}

#[test]
fn a_saved_alert_reopens_exactly_as_it_was_made() {
    let mut saved = PriceAlert::new(asset(), AlertCondition::rises_by(5.0, 80.0), 7);
    saved.unit = PriceUnit::Converted(AlertCurrency::Eur);
    saved.frequency = AlertFrequency::EveryTime;
    saved.note = "swing".into();
    saved.webhook_endpoint_ids = vec![3, 4];
    saved.webhook_message = Some("{{ticker}} up".into());
    let bell = AlertSoundChoice {
        sound: AlertSound::Bell,
        repeat: AlertSoundRepeat::ThreeTimes,
    };
    saved.sound_choice = Some(bell);
    let state = PriceAlertDraft::new(asset(), Some(saved.clone()));
    assert!(!state.is_new());
    assert_eq!(state.direction, Direction::Rises);
    assert_eq!(state.percent, "5");
    assert_eq!(
        state.reference,
        Some(80.0),
        "a saved percentage alert keeps its price"
    );
    assert_eq!(state.unit(), PriceUnit::Converted(AlertCurrency::Eur));
    assert!(state.sends_to_webhooks);
    assert_eq!(state.webhook_ids, vec![3, 4]);
    assert!(state.sound_enabled);
    assert_eq!(state.picked_sound, bell);
    let result = state.result(99).unwrap();
    assert_eq!(result.id, saved.id);
    assert_eq!(result.created_at_ms, 7, "editing keeps the creation time");
    assert_eq!(result.condition, saved.condition);
    assert_eq!(result.note, "swing");
    assert_eq!(result.sound_choice, Some(bell));
    assert_eq!(
        result.state,
        AlertState::Active,
        "saving re-enables a triggered alert"
    );
}

#[test]
fn switching_a_saved_market_only_carries_over_independent_choices() {
    use local_charts_market_core::market::session::SessionMode;
    let mut saved = PriceAlert::new(asset(), AlertCondition::rises_by(5., 80.), 7);
    saved.unit = PriceUnit::Converted(AlertCurrency::Eur);
    saved.note = "note".into();
    saved.frequency = AlertFrequency::EveryTime;
    saved.watch.session = Some(SessionMode::Regular);
    saved.watch.filters = vec![Filter::Above(90.)];
    saved.previous_value = Some(79.);
    saved.progress.close = Some(79.);
    let mut edit = PriceAlertDraft::new(asset(), Some(saved.clone()));
    edit.set_current_price(Some(83.));
    assert!(!edit.switch_market(asset()));
    assert_eq!(edit.current_price(), Some(83.));
    edit.target = "75".into();
    let other = AlertAsset::from_instrument(InstrumentId::new(DataSource::Coinbase, "ETH-USD"));
    assert!(edit.switch_market(other.clone()));
    assert_eq!(
        edit.existing(),
        Some(&saved),
        "deletion is of the saved rule"
    );
    assert_eq!(edit.unit(), PriceUnit::Quote);
    assert!(edit.current_price().is_none() && edit.target.is_empty());
    assert!(edit.result(9).is_none(), "wait for the new reference");
    edit.set_current_price(Some(200.));
    let changed = edit.result(10).unwrap();
    assert_eq!((changed.id, changed.created_at_ms), (saved.id, 7));
    assert_eq!(changed.asset, other);
    assert_eq!(changed.condition, AlertCondition::rises_by(5., 200.));
    assert_eq!(changed.note, "note");
    assert_eq!(changed.frequency, saved.frequency);
    assert_eq!(changed.watch.session, None);
    assert!(changed.watch.filters.is_empty());
    assert_eq!(changed.previous_value, None);
    assert_eq!(changed.progress.close, None);
}

#[test]
fn a_drawing_or_watchlist_is_not_a_single_replaceable_market() {
    let mut draft = state();
    draft.set_group(Some(1));
    assert!(!draft.can_switch_market());
    draft.set_group(None);
    draft.watch.measure = Measure::Fibonacci {
        level: 42.,
        ratio: 0.5,
    };
    assert!(
        !draft.switch_market(AlertAsset::from_instrument(InstrumentId::new(
            DataSource::Coinbase,
            "ETH-USD"
        )))
    );
    assert_eq!(draft.asset(), &asset());
}

#[test]
fn webhooks_off_means_none_even_if_some_were_picked() {
    let mut state = state();
    state.target = "100".into();
    state.sends_to_webhooks = true;
    state.webhook_ids = vec![6];
    state.webhook_message = "  hello  ".into();
    let on = state.result(1).unwrap();
    assert_eq!(on.webhook_endpoint_ids, vec![6]);
    assert_eq!(
        on.webhook_message.as_deref(),
        Some("  hello  "),
        "kept as typed"
    );
    state.sends_to_webhooks = false;
    assert!(state.result(1).unwrap().webhook_endpoint_ids.is_empty());
    state.sends_to_webhooks = true;
    state.webhook_message = "   ".into();
    assert_eq!(state.result(1).unwrap().webhook_message, None);
}

#[test]
fn quick_targets_use_the_latest_price_on_either_side_for_each_crossing_direction() {
    let mut state = state();
    assert!(
        state.offset_options().is_empty(),
        "no price, no suggestions"
    );
    state.set_current_price(Some(100.));
    state.set_current_price(Some(200.));
    for direction in [Direction::Above, Direction::Below, Direction::Crossing] {
        state.direction = direction;
        let offsets = state.offset_options();
        assert_eq!(
            offsets
                .iter()
                .map(|offset| offset.percent)
                .collect::<Vec<_>>(),
            [-5, -3, -1, 0, 1, 3, 5],
            "{direction:?}"
        );
        for (offset, expected) in offsets
            .into_iter()
            .zip([190., 194., 198., 200., 202., 206., 210.])
        {
            state.target = offset.target_text;
            assert_eq!(state.condition().unwrap().target(), Some(expected));
        }
    }
}

#[test]
fn percentage_shortcuts_save_the_requested_level_even_when_yen_displays_whole_units() {
    let asset = AlertAsset::from_instrument(InstrumentId::new(DataSource::Binance, "DOGEUSDT"));
    let mut draft = PriceAlertDraft::new(asset, None);
    draft.set_unit(PriceUnit::Converted(AlertCurrency::Jpy));
    for (price, percent, expected, direction) in [
        (10.10, 3, 10.403, Direction::Above),
        (10.90, -3, 10.573, Direction::Below),
        (10.00, 1, 10.1, Direction::Crossing),
        (10.00, -1, 9.9, Direction::Above),
        (10.10, -5, 9.595, Direction::Below),
        (10.10, 5, 10.605, Direction::Crossing),
    ] {
        draft.direction = direction;
        draft.set_current_price(Some(price));
        draft.target = draft
            .offset_options()
            .into_iter()
            .find(|choice| choice.percent == percent)
            .unwrap()
            .target_text;
        let saved = draft.result(1).expect("a valid target");
        let level = saved.condition.target().unwrap();
        assert!(
            (level - expected).abs() < 1e-12,
            "{price} {percent}% saved {level}"
        );
        assert_eq!(draft.direction, direction);
    }
}

#[test]
fn zero_percent_keeps_the_whole_quote_even_if_its_display_is_rounded() {
    let mut state = state();
    state.set_current_price(Some(1_234.56789));
    state.target = state
        .offset_options()
        .into_iter()
        .find(|o| o.percent == 0)
        .unwrap()
        .target_text;
    assert_eq!(state.parsed_target(), state.current_price());
}

#[test]
fn the_hint_warns_when_the_price_is_already_past_the_level() {
    let mut state = state();
    state.set_current_price(Some(100.0));
    state.target = "120".into();
    let (text, tone) = state.target_hint().unwrap();
    assert_eq!(tone, HintTone::Neutral);
    assert_eq!(text, "+20.0% from the current price");

    state.target = "90".into();
    let (text, tone) = state.target_hint().unwrap();
    assert_eq!(tone, HintTone::Warning);
    assert!(text.starts_with("−10.0% from now. The price is already above this level"));

    state.direction = Direction::Below;
    state.target = "110".into();
    let (text, tone) = state.target_hint().unwrap();
    assert_eq!(tone, HintTone::Warning);
    assert!(text.contains("already below this level"));

    state.target = "".into();
    assert_eq!(state.target_hint(), None);
    state.target = "90".into();
    state.set_current_price(None);
    assert_eq!(state.target_hint(), None, "no price, no hint");
}

#[test]
fn changing_the_unit_drops_the_old_price_and_reference() {
    let mut state = state();
    state.set_current_price(Some(100.0));
    state.set_unit(PriceUnit::Quote);
    assert_eq!(state.current_price(), Some(100.0), "same unit, kept");
    state.set_unit(PriceUnit::Converted(AlertCurrency::Eur));
    assert_eq!(state.current_price(), None);
    assert_eq!(state.reference, None);
    state.set_current_price(Some(92.0));
    assert_eq!(state.reference, Some(92.0));
}

fn live(last: f64) -> WatchlistQuote {
    WatchlistQuote {
        last: Some(last),
        freshness: Freshness::Live,
        ..WatchlistQuote::default()
    }
}

#[test]
fn the_price_is_the_live_quote_in_the_chosen_unit() {
    let rates = HashMap::from([(AlertCurrency::Eur, 0.9)]);
    let quote = live(100.0);
    let price = |quote, unit| converted_price(quote, &asset(), unit, &rates);
    assert_eq!(price(Some(&quote), PriceUnit::Quote), Some(100.0));
    assert_eq!(
        price(Some(&quote), PriceUnit::Converted(AlertCurrency::Eur)),
        Some(90.0)
    );
    assert_eq!(
        price(Some(&quote), PriceUnit::Converted(AlertCurrency::Gbp)),
        None,
        "no rate yet, no price"
    );
    let stale = WatchlistQuote {
        freshness: Freshness::Stale,
        ..live(100.0)
    };
    assert_eq!(price(Some(&stale), PriceUnit::Quote), None);
    assert_eq!(price(None, PriceUnit::Quote), None);
    let mut draft = state();
    draft.feed_quote(Some(&quote), &rates);
    draft.feed_quote(Some(&stale), &rates);
    assert_eq!(
        draft.current_price(),
        None,
        "stale prices cannot arm a new alert"
    );
    assert_eq!(
        draft.reference,
        Some(100.),
        "the percentage reference stays fixed"
    );
}

#[test]
fn a_euro_market_is_watched_and_written_in_euros() {
    let asset = AlertAsset::new(
        InstrumentId::new(DataSource::Coinbase, "BTC-EUR"),
        "BTC",
        "Bitcoin",
    );
    let mut state = PriceAlertDraft::new(asset, None);
    assert_eq!(state.unit(), PriceUnit::Quote);
    state.feed_quote(Some(&live(55_000.0)), &HashMap::new());
    assert_eq!(
        state.current_price(),
        Some(55_000.0),
        "its own quote needs no rate"
    );
    assert!(!state.needs_fx_rates());
    state.target = "56000".into();
    assert_eq!(
        state.summary().as_deref(),
        Some("BTC crosses above €56,000.00 · once")
    );
}

#[test]
fn the_webhook_preview_renders_with_this_alerts_own_market() {
    let mut state = state();
    state.set_current_price(Some(67_432.5));
    let context = state.example_context(1_714_571_130_000);
    assert_eq!(
        render(DEFAULT_PRICE_ALERT_TEMPLATE, &context),
        "BTCUSDT alert: 67432.5"
    );
    assert_eq!(
        render(
            "{{exchange}} {{ticker}} {{timenow}} {{interval}} {{time}}",
            &context
        ),
        "Binance BTCUSDT 2024-05-01T13:45:30Z {{interval}} {{time}}",
        "a value the alert does not have stays a placeholder"
    );
}

fn series(code: &str, stale_after_secs: Option<u64>) -> PriceAlertDraft {
    use local_charts_market_core::market::custom::{CustomMarket, set};
    set(
        code,
        CustomMarket {
            stale_after_secs,
            ..CustomMarket::default()
        },
    );
    let instrument = InstrumentId::new(DataSource::Custom, code);
    PriceAlertDraft::new(AlertAsset::new(instrument, code, code), None)
}

#[test]
fn a_series_of_your_own_takes_a_level_of_zero_or_less() {
    let mut state = series("ALERT_SIGNED", None);
    for (text, expected) in [("0", Some(0.0)), ("-3.5", Some(-3.5)), ("inf", None)] {
        state.target = text.into();
        assert_eq!(state.parsed_target(), expected, "{text:?}");
    }
    // Percentages are of the value's size: rising from -50 goes towards zero.
    state.set_current_price(Some(-50.0));
    state.percent = "10".into();
    for (direction, expected) in [(Direction::Rises, -45.0), (Direction::Falls, -55.0)] {
        state.direction = direction;
        let target = state
            .condition()
            .and_then(|condition| condition.target())
            .expect("a level");
        assert!((target - expected).abs() < 1e-9, "{direction:?} {target}");
    }
    state.direction = Direction::Above;
    let levels: Vec<String> = state
        .offset_options()
        .into_iter()
        .map(|offset| offset.target_text)
        .collect();
    assert!(levels[0].starts_with("-52.5"), "{levels:?}");
    assert!(levels[4].starts_with("-49.5"), "{levels:?}");
}

#[test]
fn a_percentage_has_nothing_to_count_from_at_zero() {
    let mut state = series("ALERT_ZERO", None);
    state.set_current_price(Some(0.0));
    state.direction = Direction::Rises;
    state.percent = "10".into();
    assert_eq!(state.condition(), None);
    assert_eq!(
        state.percentage_blocker(),
        Some("A percentage alert has nothing to count from while the value is zero.")
    );
    state.direction = Direction::Above;
    assert!(state.offset_options().is_empty());
}

#[test]
fn only_a_series_with_no_schedule_is_told_what_counts_as_current() {
    let note = series("ALERT_NO_SCHEDULE", None).freshness_note();
    assert!(
        note.as_deref()
            .is_some_and(|note| note.contains("5 minutes")),
        "{note:?}"
    );
    assert_eq!(series("ALERT_DAILY", Some(259_200)).freshness_note(), None);
    assert_eq!(state().freshness_note(), None);
}

/// A spread's chart reaches zero and under: the sheet reads its price, and offers no alert there.
#[test]
fn a_spread_below_zero_has_a_price_and_takes_levels_above_zero() {
    let spread = AlertAsset::new(
        InstrumentId::new(DataSource::Formula, "BINANCE:ETHUSDT-BINANCE:BTCUSDT"),
        "ETHUSDT-BTCUSDT",
        "ETHUSDT-BTCUSDT",
    );
    let quote = live(-46_000.0);
    let rates = HashMap::new();
    let price = converted_price(Some(&quote), &spread, PriceUnit::Quote, &rates);
    assert_eq!(price, Some(-46_000.0));
    assert_eq!(
        converted_price(Some(&quote), &asset(), PriceUnit::Quote, &rates),
        None
    );

    let mut state = PriceAlertDraft::new(spread, None);
    state.set_current_price(price);
    assert!(state.offset_options().is_empty());
    assert_eq!(state.missing(), "Set a level to create the alert.");
    state.target = "-50000".into();
    assert!(!state.can_save());
    assert_eq!(state.missing(), "An alert level must be above zero.");
    state.target = "100".into();
    assert!(state.can_save());
    state.direction = Direction::Rises;
    state.percent = "5".into();
    assert_eq!(state.reference, None);
    assert!(!state.can_save());
    assert_eq!(
        state.percentage_blocker(),
        Some("A percentage alert needs a price above zero.")
    );
    state.set_current_price(Some(10.0));
    assert_eq!(state.percentage_blocker(), None);
}

/// The switch off saves a silent alert; the choice stays in the sheet, so switching back on does
/// not lose what was picked.
#[test]
fn a_sound_switched_off_saves_none_and_keeps_the_choice_in_the_sheet() {
    let mut state = PriceAlertDraft::new(asset(), None);
    state.target = "100".into();
    assert_eq!(
        state.result(1).unwrap().sound_choice,
        None,
        "new alerts are silent"
    );
    let tick = AlertSoundChoice {
        sound: AlertSound::Tick,
        repeat: AlertSoundRepeat::Twice,
    };
    state.picked_sound = tick;
    state.sound_enabled = true;
    assert_eq!(state.result(1).unwrap().sound_choice, Some(tick));
    state.sound_enabled = false;
    assert_eq!(state.result(1).unwrap().sound_choice, None);
    assert_eq!(state.picked_sound, tick);
}

#[test]
fn a_watchlist_percentage_needs_no_shared_price_and_editing_preserves_the_policy() {
    use crate::model::alert::watch::Cadence;
    let mut draft = state();
    draft.direction = Direction::Falls;
    draft.percent = "5".into();
    assert!(draft.result(100).is_none());
    draft.set_group(Some(5));
    draft.watch.cadence = Cadence::Close;
    draft.watch.pause_seconds = 300;
    draft.watch.filters.push(Filter::VolumeAtLeast(150.));
    draft.schedule = Some(Default::default());
    draft.expires_in_days = Some(2);
    let saved = draft.result(100).unwrap();
    assert!(saved.watch.scheduled);
    assert_eq!(saved.watch.expires_at_ms, Some(172_800_100));
    let mut edit = PriceAlertDraft::new(asset(), Some(saved.clone()));
    assert_eq!(edit.result(1_000).unwrap().watch, saved.watch);
    assert!(edit.result(172_800_100).is_none());
    edit.set_group(None);
    assert!(edit.result(1_000).is_none());
    edit.set_current_price(Some(10.));
    assert_eq!(edit.result(1_000).unwrap().condition.target(), Some(9.5));
}

#[test]
fn volume_and_filters_require_valid_numbers_and_replayable_bars() {
    let mut draft = state();
    draft.watch.measure = Measure::Volume;
    draft.target = "1200".into();
    assert_eq!(draft.result(20).unwrap().condition.target(), Some(1200.));
    draft.set_unit(PriceUnit::Converted(AlertCurrency::Eur));
    assert!(draft.result(20).is_none());
    draft.set_unit(PriceUnit::Quote);
    for invalid in [
        Filter::VolumeAtLeast(-1.),
        Filter::Below(f64::NAN),
        Filter::Above(f64::INFINITY),
    ] {
        draft.watch.filters = vec![invalid];
        assert!(draft.result(20).is_none());
    }
}
