use super::super::canvas_tests::{Drawn, Harness, series, wait_for_run};
use super::super::{DrawingFrame, ReplayChartFrame, Timeframe};
use super::*;
use crate::model::chart::countdown::Countdown;
use crate::model::{ChartCanvas, IndicatorConfig};
use eframe::egui::vec2;
use local_charts_market_core::DataSource;

fn quiet() -> ChartCanvas {
    let mut canvas = ChartCanvas {
        ohlc_readout: false,
        last_price_label: false,
        ..ChartCanvas::default()
    };
    canvas.status_line.titles = false;
    canvas.status_line.inputs = false;
    canvas.status_line.values = false;
    canvas
}

fn has(drawn: &Drawn, label: &str) -> bool {
    drawn.texts.iter().any(|(_, shown, _)| shown == label)
}

#[test]
fn symbol_and_last_price_are_independent_even_with_a_countdown() {
    for left in [false, true] {
        let mut rig = Harness::new(quiet());
        let symbol = rig.source.display_symbol(rig.symbol);
        rig.card.appearance_mut().axis_decimals = Some(4);
        let last = rig
            .card
            .price_format()
            .format(rig.candles.last().unwrap().close);
        for name in [false, true] {
            for value in [false, true] {
                let canvas = &mut rig.card.appearance_mut().canvas;
                canvas.scale_left = left;
                canvas.symbol_price_name = name;
                canvas.last_price_label = value;
                for count in [false, true] {
                    rig.card.set_countdown(count.then_some(Countdown {
                        close_ms: 1_125_000,
                        remaining_ms: 125_000,
                    }));
                    let (drawn, _) = rig.draw();
                    assert_eq!(has(&drawn, &symbol), name);
                    assert_eq!(has(&drawn, &last), value);
                    assert_eq!(has(&drawn, "02:05"), count);
                }
            }
        }
    }
}

#[test]
fn plot_tags_obey_display_and_visibility_and_do_not_need_the_symbol_price() {
    let mut rig = Harness::new(quiet());
    rig.card.appearance_mut().axis_decimals = Some(4);
    let script = r#"//@version=6
indicator("Axis tests", overlay=true)
plot(close + 0.637, title="Fast level", color=color.red)
plot(close, title="Chart only", display=display.pane)
plot(close, title="Invisible", color=color.new(color.red, 100))
plot(close[499], title="Insufficient history")
"#;
    let id = rig.card.add_pine_instance(None, "Studies", script);
    wait_for_run(&mut rig, id);
    let expected = rig
        .card
        .price_format()
        .format(rig.candles.last().unwrap().close + 0.637);
    for names in [false, true] {
        for values in [false, true] {
            let canvas = &mut rig.card.appearance_mut().canvas;
            canvas.indicator_price_names = names;
            canvas.indicator_price_values = values;
            canvas.scale_left = values;
            let (drawn, _) = rig.draw();
            assert_eq!(has(&drawn, "Fast level"), names);
            assert_eq!(has(&drawn, &expected), values);
            for omitted in ["Chart only", "Invisible", "Insufficient history"] {
                assert!(!has(&drawn, omitted), "{omitted}");
            }
        }
    }
    rig.card.set_pine_visible(id, false);
    let (drawn, _) = rig.draw();
    assert!(!has(&drawn, "Fast level"));
    assert!(!has(&drawn, &expected));
}

#[test]
fn native_labels_follow_the_visible_studies_only() {
    let mut rig = Harness::new(ChartCanvas {
        indicator_price_names: true,
        indicator_price_values: false,
        ..quiet()
    });
    rig.indicators.show_ema = true;
    rig.indicators.ema_period = 20;
    rig.indicators.show_bollinger = true;
    let (drawn, _) = rig.draw();
    assert!(has(&drawn, "EMA 20"));
    assert!(has(&drawn, "BB basis"));
    rig.indicators.hide_ema = true;
    rig.indicators.hide_bollinger = true;
    let (drawn, _) = rig.draw();
    assert!(!has(&drawn, "EMA 20"));
    assert!(!has(&drawn, "BB basis"));
}

#[test]
fn overlapping_prices_are_preserved_when_separation_is_disabled() {
    let mut style = CanvasStyle::resolve(&quiet());
    let plot = Rect::from_min_size(Pos2::ZERO, vec2(360.0, 240.0));
    let levels = vec![(100.0, Color32::WHITE, 1), (100.0, Color32::WHITE, 2)];
    let separated = place(levels.clone(), plot, &style, None);
    assert_ne!(separated[0].0, separated[1].0);
    style.spread_price_labels = false;
    assert_eq!(place(levels.clone(), plot, &style, None), levels);
    assert!(
        TagBand::room(plot, &style, None) > 1000,
        "no capacity cut when overlapping"
    );
}

#[test]
#[ignore = "writes pictures; run by hand"]
fn gallery_of_axis_label_modes() {
    use crate::ui::render_tests::{Screen, gallery_dir};
    if gallery_dir().is_none() {
        return;
    }
    let candles = series(300);
    let indicators = IndicatorConfig {
        show_ema: true,
        show_bollinger: true,
        ..IndicatorConfig::default()
    };
    for (name, left, names, values, separate) in [
        ("right", false, true, true, true),
        ("left", true, true, true, true),
        ("names", false, true, false, true),
        ("values", true, false, true, true),
        ("unstacked", false, true, true, false),
    ] {
        let mut screen = Screen::new(vec2(760.0, 440.0));
        let mut card = ChartCard::default();
        card.set_timeframe(Timeframe::HOUR_1);
        card.appearance_mut().canvas = ChartCanvas {
            scale_left: left,
            symbol_price_name: names,
            last_price_label: values,
            indicator_price_names: names,
            indicator_price_values: values,
            spread_price_labels: separate,
            high_low_label: true,
            previous_close_label: true,
            ..ChartCanvas::default()
        };
        let mut frame = |ui: &mut eframe::egui::Ui| {
            let mut drawing = DrawingFrame::new(&[], crate::model::Tool::Cursor, None, 1)
                .with_view(Timeframe::HOUR_1, false);
            let mut replay = ReplayChartFrame {
                selecting: false,
                active: false,
                picked_ms: None,
                picked_range: None,
            };
            card.body(
                ui,
                "BTCUSDT",
                &candles,
                None,
                None,
                PriceScaleMode::Regular,
                DataSource::Binance,
                &indicators,
                None,
                1,
                &mut drawing,
                &mut replay,
            );
        };
        let mut last = screen.run(Vec::new(), &mut frame);
        for _ in 0..5 {
            last = screen.run(Vec::new(), &mut frame);
        }
        screen.save(&format!("axis-labels-{name}"), last);
    }
}
