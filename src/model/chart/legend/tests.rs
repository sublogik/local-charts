use super::*;
use crate::model::IndicatorConfig;
use crate::model::chart::value_format::NO_VALUE;
use crate::store::scripts::registry::LibraryRegistry;
use local_charts_pine::compiler;
use local_charts_pine::syntax::token::Limits;

fn schema(source: &str) -> InputSchema {
    compiler::compile(source, Limits::default(), &LibraryRegistry).input_schema
}

fn candle(close: f64, volume: f64) -> Kline {
    Kline {
        open_time: 0,
        close_time: 59_999,
        open: 100.0,
        high: 110.0,
        low: 90.0,
        close,
        volume,
    }
}

#[test]
fn inputs_are_listed_as_declared_but_bools_and_colors_only_when_asked() {
    let schema = schema(
        r#"//@version=6
indicator("T")
length = input.int(14, "Length")
source = input.source(close, "Source")
filled = input.bool(true, "Filled")
tint = input.color(color.red, "Tint")
shown = input.bool(true, "Shown", display = display.status_line)
quiet = input.int(3, "Quiet", display = display.none)
note = input.string("", "Note")
plot(close)
"#,
    );
    assert_eq!(inputs_text(&schema, &HashMap::new()), "14 close true");
    let stored = HashMap::from([("length".to_owned(), InputValue::Int(9))]);
    assert_eq!(inputs_text(&schema, &stored), "9 close true");
}

#[test]
fn a_built_in_reads_the_bar_it_is_asked_for() {
    let config = IndicatorConfig {
        show_ema: true,
        show_volume: true,
        ema_period: 9,
        ..IndicatorConfig::default()
    };
    let series = IndicatorSeries {
        ema: vec![None, Some(101.5)],
        ..IndicatorSeries::default()
    };
    let price = PriceFormat::AUTO;
    let ema = |index| built_in_row(BuiltIn::Ema, &config, &series, index, None, price);
    assert_eq!(ema(Some(1)).inputs, "9 close");
    assert_eq!(ema(Some(1)).values[0].text, price.format(101.5));
    assert_eq!(ema(Some(0)).values[0].text, NO_VALUE);

    let bar = candle(95.0, 1_500.0);
    let volume = built_in_row(
        BuiltIn::Volume,
        &config,
        &series,
        Some(1),
        Some((&bar, false)),
        price,
    );
    assert_eq!(
        volume.values,
        [Value {
            text: "1.5K".to_owned(),
            ink: Ink::Down
        }]
    );
}

#[test]
fn vrvp_reads_price_rows_from_visible_bars_only_and_reports_missing_volume() {
    let mut config = IndicatorConfig::default();
    BuiltIn::Vrvp.set_applied(&mut config, true);
    config.profile.rows = 2;
    let mut row = built_in_row(
        BuiltIn::Vrvp,
        &config,
        &IndicatorSeries::default(),
        None,
        None,
        PriceFormat::AUTO,
    );
    assert!(row.has_settings && row.visible && row.removable);
    let bars = [candle(101., 100.), candle(99., 60.), candle(101., 600.)];
    let profile = config.profile.calculate(&bars[..2]).unwrap();
    row.read_profile(Some((&profile, 110.)), &config.profile);
    assert_eq!(
        row.values
            .iter()
            .map(|value| value.text.as_str())
            .collect::<Vec<_>>(),
        ["50", "30", "80"]
    );
    assert_eq!(
        row.values[0].ink,
        Ink::Plot(u32::from_be_bytes(config.profile.up))
    );
    use crate::model::forecast::style::ProfileVolume;
    config.profile.volume = ProfileVolume::Delta;
    row.read_profile(Some((&profile, 110.)), &config.profile);
    assert_eq!(row.values[0].text, "20");
    assert_eq!(row.values.len(), 1);
    config.profile.volume = ProfileVolume::Total;
    row.read_profile(Some((&profile, 110.)), &config.profile);
    assert_eq!(row.values[0].text, "80");
    config.profile.status_values = false;
    config.profile.status_inputs = false;
    row.read_profile(Some((&profile, 110.)), &config.profile);
    assert!(row.values.is_empty() && BuiltIn::Vrvp.legend_inputs(&config).is_empty());
    row.read_profile(Some((&profile, 200.)), &config.profile);
    assert!(row.values.is_empty() && row.mark.is_none());
    assert!(config.profile.calculate(&[candle(95., 0.)]).is_none());
    row.read_profile(None, &config.profile);
    assert_eq!(row.mark, Some(Mark::NoVolume));
}

#[test]
fn a_hidden_built_in_keeps_its_row_without_values() {
    let mut config = IndicatorConfig {
        show_ema: true,
        ..IndicatorConfig::default()
    };
    BuiltIn::Ema.toggle_visible(&mut config);
    let row = built_in_row(
        BuiltIn::Ema,
        &config,
        &IndicatorSeries::default(),
        Some(0),
        None,
        PriceFormat::AUTO,
    );
    assert!(!row.visible && row.values.is_empty());
}

fn plot(
    id: usize,
    values: Vec<Option<f64>>,
    display: u32,
) -> local_charts_pine::outputs::PlotOutput {
    use local_charts_pine::outputs::{PlotOutput, PlotStyle};
    PlotOutput {
        ahead: Default::default(),
        id,
        title: None,
        values: values.into(),
        color: 0xff00_00ff,
        line_width: 1,
        style: PlotStyle::Line,
        colors: Default::default(),
        display,
        hist_base: 0.0,
        offset: 0,
        force_overlay: false,
        editable: true,
        show_last: None,
        drawn_from: 0,
    }
}

#[test]
fn fixed_history_marks_only_missing_visible_lengths_at_the_selected_bar() {
    use crate::model::chart::ib_desk::history_study;
    use local_charts_pine::outputs::{DISPLAY_ALL, DISPLAY_PANE};
    for (period, study) in [
        ("D", HistoryStudy::Daily),
        ("W", HistoryStudy::Weekly),
        ("M", HistoryStudy::Monthly),
    ] {
        let source = include_str!("../ib_desk/averages.pine").replace("PERIOD", period);
        assert_eq!(history_study(&source), Some(study));
        assert_eq!(
            history_study(&source.lines().collect::<Vec<_>>().join("\r\n")),
            Some(study)
        );
        assert_eq!(history_study(&format!("{source}\nplot(close)")), None);
        let schema = schema(&source);
        let inputs = HashMap::from([(schema.inputs[2].id.clone(), InputValue::Int(75))]);
        let output = VisualOutput {
            plots: vec![
                plot(0, vec![None, Some(10.)], DISPLAY_ALL),
                plot(1, vec![None, None], DISPLAY_PANE),
                plot(2, vec![None, Some(11.)], DISPLAY_ALL),
                plot(3, vec![None, None], DISPLAY_ALL),
            ],
            ..VisualOutput::default()
        };
        assert_eq!(
            history_mark(study, &schema, &inputs, &output, 2, 0),
            Some(Mark::HistoryNeeded(study, [20, 0, 75, 200]))
        );
        assert_eq!(
            history_mark(study, &schema, &inputs, &output, 2, 1),
            Some(Mark::HistoryNeeded(study, [0, 0, 0, 200]))
        );
        // A truncated output does not diagnose bars the script never evaluated.
        assert_eq!(history_mark(study, &schema, &inputs, &output, 10, 0), None);
    }
    let adr = include_str!("../ib_desk/adr.pine");
    let study = history_study(adr).unwrap();
    assert_eq!(study, HistoryStudy::Adr);
    let schema = schema(adr);
    let output = VisualOutput {
        plots: vec![plot(0, vec![None, Some(5.3)], DISPLAY_ALL)],
        ..VisualOutput::default()
    };
    let inputs = HashMap::from([(schema.inputs[0].id.clone(), InputValue::Int(32))]);
    assert_eq!(
        history_mark(study, &schema, &inputs, &output, 2, 0),
        Some(Mark::HistoryNeeded(study, [32, 0, 0, 0]))
    );
    assert_eq!(history_mark(study, &schema, &inputs, &output, 2, 1), None);
}

#[test]
fn a_scripts_values_follow_the_bar_and_a_hidden_plot_is_left_out() {
    use local_charts_pine::outputs::{DISPLAY_ALL, DISPLAY_PANE};
    let output = VisualOutput {
        plots: vec![
            plot(0, vec![Some(1.0), Some(2.0)], DISPLAY_ALL),
            plot(1, vec![Some(3.0), Some(4.0)], DISPLAY_PANE),
        ],
        ..VisualOutput::default()
    };
    let at = |index| script_values(&output, 2, index, ValueFormat::Fixed(0));
    assert_eq!(at(0).len(), 1);
    assert_eq!(at(0)[0].text, "1");
    assert_eq!(at(1)[0].text, "2");

    // A bar `show_last` leaves out reads as one without a value.
    let mut output = output;
    output.plots[0].drawn_from = 1;
    let at = |index| script_values(&output, 2, index, ValueFormat::Fixed(0));
    assert_eq!(at(0)[0].text, NO_VALUE);
    assert_eq!(at(1)[0].text, "2");
}
