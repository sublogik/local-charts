//! Offline pictures for the Studio study. Use the same theme and scale matrix in
//! all six views. The views supply their own fixtures and actual window contents.

use crate::ui::render_tests::{Screen, gallery_dir};
use crate::ui::theme::{self, AppTheme};
use eframe::egui::{self, Vec2};

pub(crate) fn pictures(wide: Vec2, small: Vec2, mut draw: impl FnMut(&mut Screen, &str)) {
    if gallery_dir().is_none() {
        return;
    }
    for (layout, size) in [("wide", wide), ("small", small)] {
        for (name, appearance) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            for percent in [100, 150] {
                let mut screen = Screen::new(size);
                // Commit the screen's initial zoom before asking for another one.
                screen.run(vec![], |_| {});
                screen.ctx.set_pixels_per_point(percent as f32 / 100.0);
                theme::apply(&screen.ctx, appearance);
                screen.run(vec![], |_| {});
                theme::sync(&screen.ctx);
                let suffix = format!("{layout}-{name}-{percent}");
                draw(&mut screen, &suffix);
            }
        }
    }
}

pub(crate) fn capture(screen: &mut Screen, name: &str, mut show: impl FnMut(&mut egui::Ui)) {
    for _ in 0..3 {
        screen.run(vec![], &mut show);
    }
    let output = screen.run(vec![], show);
    screen.save(name, output);
}

pub(super) const EMA: &str = r#"//@version=6
indicator("EMA pair", overlay = true)

// Inputs
fastLen = input.int(9, "Fast", minval = 1)
slowLen = input.int(21, "Slow", minval = 1)

// Moving averages
fast = ta.ema(close, fastLen)
slow = ta.ema(close, slowLen)

// Plot both averages
plot(fast, "Fast", #E5B972, 2)
plot(slow, "Slow", #C5CEC6, 2)
"#;

pub(super) fn studio() -> super::debug::studio_tests::Rig {
    let mut rig = super::debug::studio_tests::Rig::new("gallery-ema");
    rig.manager.open.as_mut().unwrap().name = "EMA pair".into();
    let mut bars = super::debug::studio_tests::bars(250);
    let mut price = 124.0;
    for (i, bar) in bars.iter_mut().enumerate() {
        let t = i as f64;
        bar.open = price;
        price +=
            0.018 + (t * 0.16).sin() * 0.08 + (t * 2.35).cos() * 0.095 + (t * 4.88).sin() * 0.12;
        bar.close = price;
        bar.high = price.max(bar.open) + 0.03 + (t * 2.81).sin().abs() * 0.05;
        bar.low = price.min(bar.open) - 0.04 - (t * 3.08).sin().abs() * 0.06;
        bar.volume = 8000.0 + (t * 3.76).cos() * 3400.0;
    }
    rig.manager.preview.set_candles_for_test(bars);
    set_source(&mut rig, EMA);
    set_source(
        &mut rig,
        &EMA.replace("close, fastLen", "close, fastLn")
            .replace("close, slowLen", "close, slowLn"),
    );
    rig
}

pub(super) fn set_source(rig: &mut super::debug::studio_tests::Rig, source: &str) {
    rig.set_source(source);
    crate::service::work_queue::wait_until("preview in the Studio picture", || {
        rig.frame();
        rig.manager.preview.settled_for_test(source)
    });
}
