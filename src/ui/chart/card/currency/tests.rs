use super::super::PriceScale;
use super::*;
use crate::model::PriceFormat;
use crate::model::chart::currency::Rates;
use crate::ui::render_tests::{Clicker, gallery_dir};
use std::cell::Cell;

const DAY: i64 = 20_000 * 86_400_000;
const NOW: i64 = DAY + 27_000_000;

fn ready() -> DisplayRates {
    DisplayRates::Ready(Rates::new(NOW, [(Fiat::Eur, 0.8, DAY)].into_iter()))
}

fn axis(choice: DisplayCurrency, rates: DisplayRates) -> AxisCurrency {
    AxisCurrency::resolve(
        DataSource::Ibkr,
        "NVDA",
        choice,
        rates,
        PriceScaleMode::Regular,
        NOW,
    )
}

#[test]
fn rates_change_only_the_axis_readout_and_preserve_native_hit_testing() {
    let target = DisplayCurrency(Some(Fiat::Eur));
    let shown = axis(target, ready());
    assert_eq!(shown.code(), "EUR");
    assert_eq!(shown.factor(PriceScaleMode::Percent), 1.);
    assert_eq!(shown.factor(PriceScaleMode::IndexedTo100), 1.);
    for rates in [DisplayRates::Loading, DisplayRates::Unavailable] {
        let unavailable = axis(target, rates);
        assert_eq!(unavailable.code(), "USD");
        assert_eq!(unavailable.factor(PriceScaleMode::Regular), 1.);
    }
    for logarithmic in [true, false] {
        for inverted in [true, false] {
            let mode = if logarithmic {
                PriceScaleMode::Logarithmic
            } else {
                PriceScaleMode::Regular
            };
            let original = PriceScale {
                inverted,
                mode,
                logarithmic,
                ..PriceScale::linear(50., 150., 5., 400.)
            };
            let scale = PriceScale {
                display_factor: shown.factor(mode),
                ..original.clone()
            };
            assert_eq!(
                scale.tag_label(PriceFormat::AUTO, 100.),
                PriceFormat::AUTO.format(80.)
            );
            assert_eq!(scale.y(100.), original.y(100.));
            let ticks = scale.axis_ticks(30.);
            assert!(!ticks.prices.is_empty());
            for price in ticks.prices {
                assert!((scale.price(scale.y(price)) - price).abs() < 1e-4);
                assert_eq!(
                    scale.tick_label(PriceFormat::AUTO, price, ticks.step),
                    PriceFormat::AUTO.format_tick(price * 0.8, ticks.step)
                );
            }
        }
    }
    let small = PriceScale {
        display_factor: 0.005,
        ..PriceScale::linear(0., 1., 0., 300.)
    };
    let format = PriceFormat {
        decimals: Some(2),
        ..PriceFormat::AUTO
    };
    assert_eq!(
        small.tag_label(format, 0.001),
        PriceFormat::AUTO.format(0.001 * 0.005)
    );
}

fn menu(save: bool) {
    let choice = Cell::new(DisplayCurrency::default());
    let bulk = Cell::new(None);
    let table = Cell::new(ready());
    let mut screen = Clicker::new(vec2(450., 520.));
    let mut draw = |ui: &mut Ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            let mut action = ChartCardAction::default();
            axis(choice.get(), table.get()).show(ui, theme::text_primary(), true, &mut action);
            if let Some(target) = action.apply_currency {
                bulk.set(Some(target));
            }
            if let Some(selected) = action.display_currency {
                choice.set(selected);
            }
        });
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.click("Price scale currency", &mut draw);
    assert!(screen.popup_open());
    screen.click_text("Euro", &mut draw);
    assert_eq!(choice.get(), DisplayCurrency(Some(Fiat::Eur)));
    screen.click("Price scale currency", &mut draw);
    assert!(screen.popup_open());
    if save {
        screen.save("chart-currency", &mut draw);
    }
    screen.click_text("Apply EUR to charts…", &mut draw);
    assert_eq!(bulk.take(), Some(DisplayCurrency(Some(Fiat::Eur))));
    table.set(DisplayRates::Unavailable);
    screen.click("Price scale currency", &mut draw);
    screen.click_text("Restore original currencies…", &mut draw);
    assert_eq!(bulk.take(), Some(DisplayCurrency::default()));
    assert_eq!(choice.get(), DisplayCurrency(Some(Fiat::Eur)));
    screen.click("Price scale currency", &mut draw);
    screen.click_text("Original currency", &mut draw);
    assert!(choice.get().is_native());
    screen.click("Price scale currency", &mut draw);
    screen.click_text("Restore original currencies…", &mut draw);
    assert_eq!(bulk.get(), Some(DisplayCurrency::default()));
}

#[test]
fn select_and_restore_the_original_scale_currency() {
    menu(false);
}

#[test]
#[ignore = "price scale currency menu with a dated reference rate"]
fn gallery_of_chart_currencies() {
    if gallery_dir().is_some() {
        menu(true);
    }
}
