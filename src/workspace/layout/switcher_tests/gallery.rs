//! Offscreen comparison with the two saved layout drawings in weak.html, part 3.
use super::*;
use crate::i18n::{Locale, tr, with_locale};
use crate::model::chart::ib_desk::{CandlePreset, stock_chart};
use crate::ui::{render_tests::Clicker, theme};
use crate::workspace::test_support::{candle, empty_workspace};
use egui::{Key, vec2};

fn sample() -> ChartWorkspace {
    let mut tab = empty_workspace(8);
    tab.sync.symbol = true;
    for (id, tf) in [
        (1, Timeframe::MINUTE_3),
        (2, Timeframe::MINUTE_15),
        (3, Timeframe::DAY_1),
    ] {
        let saved = stock_chart(id, DataSource::Yahoo, "DEMO", tf, 96, CandlePreset::Classic);
        let mut chart = Chart::from_session(saved, tab.shared_timeframe);
        let price =
            |i: f64| 104.0 + (i * 0.18).sin() * 2.1 + (i * 1.41 + id as f64).cos() + i * 0.07;
        for i in 0..100 {
            let mut bar = candle(i * tf.nominal_ms(), price(i as f64));
            bar.open = price(i as f64 - 1.0);
            bar.high = bar.open.max(bar.close) + 0.35;
            bar.low = bar.open.min(bar.close) - 0.23;
            bar.volume = 100.0 + (i % 17) as f64 * 35.0;
            chart.candles.push(bar);
        }
        chart.note_arrival(tf, 100 * tf.nominal_ms());
        tab.charts.push(chart);
    }
    tab.columns = vec![
        grid::ChartColumn::new(4, vec![1, 2]),
        grid::ChartColumn::new(5, vec![3]),
    ];
    grid::set_widths(&mut tab.columns, &[48, 52]);
    assert!(tab.save_named("Opening range".into(), Some(true)));
    for (i, name) in [
        "Sector pairs",
        "Breakouts",
        "Semiconductors",
        "Energy & metals",
        "Health care",
        "A particularly long layout name with multiple symbols and intervals",
    ]
    .into_iter()
    .enumerate()
    {
        let mut view = tab.build_view(20 + i as u64, name.into(), 1, None, None);
        view.sync.symbol = false;
        view.charts.truncate(2 + i % 2);
        view.charts[0].symbol = "TEST".into();
        view.columns = Some(
            view.charts
                .iter()
                .map(|c| grid::ChartColumn::new(10 + c.id, vec![c.id]))
                .collect(),
        );
        tab.insert_view(view).unwrap();
    }
    tab
}

#[test]
#[ignore = "writes synthetic layout switcher pictures to DEGENVIEW_GALLERY_DIR"]
fn gallery_of_saved_layouts() {
    if crate::ui::render_tests::gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    for (look, mode) in [
        ("dark", theme::AppTheme::Dark),
        ("light", theme::AppTheme::Light),
    ] {
        for (width, height) in [(1280., 800.), (960., 620.), (620., 440.), (1920., 1080.)] {
            for (scale, locale) in [
                (1., Locale::ENGLISH),
                (1.5, Locale::PSEUDO),
                (2., Locale::from_tag("de").unwrap()),
            ] {
                with_locale(locale, || {
                    let mut tab = sample();
                    let mut screen = Clicker::new(vec2(width, height));
                    theme::apply(&screen.context(), mode);
                    let mut body = draw(&mut tab);
                    // Let Screen's initial scale take effect before overriding it.
                    screen.frame(vec![], &mut body);
                    screen.context().set_pixels_per_point(scale);
                    screen.frame(vec![], &mut body);
                    screen.press_key(Key::Period, &mut body);
                    let prefix = format!("layouts-{look}-{width}-{scale}");
                    screen.save(&prefix, &mut body);
                    screen.press_key(Key::ArrowDown, &mut body);
                    screen.save(&format!("{prefix}-other"), &mut body);
                    screen.click(tr!("Make a copy"), &mut body);
                    screen.save(&format!("{prefix}-copy"), &mut body);
                });
            }
        }
    }
}
