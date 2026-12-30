//! Offline captures and measurements against the approved footer drawing.
use super::super::{
    Coverage,
    tests::{NOW, capture, click_frame, fixture, one, open_for_capture, paint, screen, trading},
};
use super::{tests::stories, *};
use crate::{
    i18n::{Locale, with_locale},
    model::timezone::{ChartTimezone, with_timezone},
    ui::render_tests::{Screen, gallery_dir},
};
use local_charts_market_core::{DataSource, InstrumentId};

pub(super) fn example() -> (Bar, Snapshot) {
    let mut data = fixture();
    stories(&mut data);
    let mut bar = Bar::default();
    let sample = data.quotes[&4].clone();
    for kind in [
        Kind::Sectors,
        Kind::Holdings,
        Kind::Watchlist,
        Kind::Quotes,
        Kind::Headlines,
    ] {
        let id = bar.add(kind).unwrap();
        let b = bar.get_mut(id).unwrap();
        b.expanded_only = true;
        // The compact example in the drawing uses change alone for the
        // funds and movers, and a sparkline beside each index.
        b.price = false;
        b.spark = kind == Kind::Quotes;
        b.mark = kind == Kind::Watchlist;
        match kind {
            Kind::Sectors | Kind::Quotes => {
                let tickers = if kind == Kind::Sectors {
                    &[
                        "XLK", "XLY", "XLC", "XLF", "XLI", "XLB", "XLU", "XLRE", "XLP", "XLV",
                        "XLE",
                    ][..]
                } else {
                    &["^GSPC", "^NDX", "^DJI", "^RUT"][..]
                };
                let mut rows = Vec::new();
                for (i, ticker) in tickers.iter().enumerate() {
                    let mut q = sample[i % sample.len()].clone();
                    q.instrument = InstrumentId::new(DataSource::Yahoo, *ticker);
                    if kind == Kind::Quotes {
                        b.toggle_quote(q.instrument.clone());
                    }
                    rows.push(q);
                }
                if kind == Kind::Sectors {
                    data.lists_used.insert(
                        id,
                        Coverage {
                            total: 11,
                            up: 7,
                            down: 4,
                            at: Some(NOW),
                            ..Default::default()
                        },
                    );
                }
                data.quotes.insert(id, rows);
            }
            Kind::Watchlist => {
                data.quotes.insert(id, sample.clone());
                data.lists_used.insert(
                    id,
                    Coverage {
                        total: 5,
                        up: 3,
                        down: 2,
                        at: Some(NOW),
                        ..Default::default()
                    },
                );
            }
            _ => (),
        }
    }
    (bar, data)
}

fn capture_tray(view: &mut Screen, name: &str, bar: &Bar, data: &Snapshot) {
    let mut state = State::default();
    let mut draw = |ui: &mut Ui| {
        paint(ui, &mut state, bar, data);
    };
    view.run(vec![], &mut draw);
    view.run(vec![], &mut draw);
    let mut out = view.run(vec![], &mut draw);
    // Preserve full-window sizing, then export just the footer.
    let original = view.size.y;
    view.size.y = height(&view.ctx, bar.height as f32, data.tray) + 8.;
    let shift = egui::emath::TSTransform::from_translation(vec2(0., view.size.y - original));
    for shape in &mut out.shapes {
        shape.transform(shift);
    }
    capture(view, name, out);
    view.size.y = original;
}

fn other_states(view: &mut Screen, name: &str) {
    let mut data = fixture();
    trading(&mut data, false);
    data.tray.open = true;
    data.tray.overlay = true;
    let account = data.account.as_mut().unwrap();
    for (i, quantity) in ["0.25", "-135", "42"].iter().enumerate() {
        let mut q = data.quotes[&4][i].clone();
        if i == 2 {
            q.delayed = true;
            q.freshness = Some(crate::model::watchlist::quote::Freshness::Delayed);
        }
        account.rows.push(Position {
            symbol: q.instrument.symbol.clone(),
            quantity: quantity.to_string(),
            last: (i != 1).then_some(q),
            day: [
                Some(("+1.25 CAD".into(), 1)),
                None,
                Some(("-13.00 CAD".into(), -1)),
            ][i]
                .clone(),
        });
    }
    let mut bar = one(Kind::Positions);
    bar.blocks[0].expanded_only = true;
    bar.add(Kind::Profit).unwrap();
    capture_tray(view, &format!("{name}-positions"), &bar, &data);
    data.private = true;
    data.apply_privacy();
    capture_tray(view, &format!("{name}-private"), &bar, &data);

    let data = fixture();
    let bar = one(Kind::Quotes);
    let mut state = State::default();
    let draw = |ui: &mut Ui, state: &mut State| {
        paint(ui, state, &bar, &data);
    };
    open_for_capture(view, &mut state, None, draw);
    let mut body = |ui: &mut Ui| draw(ui, &mut state);
    view.run(vec![], &mut body);
    let more = view.run(vec![], &mut body);
    let target = Screen::rect_of(&more, tr!("Bar height"))
        .expect("height row")
        .center();
    let out = click_frame(view, target, egui::PointerButton::Primary, body);
    assert!(
        Screen::rect_of(&out, tr!("Three lines")).is_some(),
        "{name}"
    );
    capture(view, &format!("{name}-height"), out);
    egui::Popup::close_all(&view.ctx);

    // Use the actual ellipsis, even when a translated label changes its row.
    let mut data = fixture();
    data.tray.open = true;
    let mut bar = one(Kind::Quotes);
    bar.blocks[0].expanded_only = true;
    let mut state = State::default();
    let mut nodes = accessibility::AccessNodes::start(&view.ctx);
    let mut draw = |ui: &mut Ui| {
        paint(ui, &mut state, &bar, &data);
    };
    for _ in 0..3 {
        nodes.absorb(view.run(vec![], &mut draw));
    }
    let button = nodes.find(tr!("Options")).and_then(|n| n.bounds()).unwrap();
    let point = pos2(
        ((button.x0 + button.x1) / 2.) as f32,
        ((button.y0 + button.y1) / 2.) as f32,
    );
    let menu = click_frame(view, point, egui::PointerButton::Primary, draw);
    assert!(
        Screen::rect_of(&menu, tr!("Only when expanded")).is_some(),
        "{name}"
    );
    capture(view, &format!("{name}-options"), menu);
    egui::Popup::close_all(&view.ctx);
}

#[test]
#[ignore = "measure all heights on an optimized build"]
fn tray_cost() {
    let mut view = screen(1600., 900., 1., false);
    let (bar, mut data) = example();
    for size in [None, Some(Size::Two), Some(Size::Three), Some(Size::Full)] {
        data.tray.select(size);
        let mut state = State::default();
        let mut samples = Vec::with_capacity(4000);
        for n in 0..4100 {
            data.now += 17;
            view.run(vec![], |ui| {
                let start = std::time::Instant::now();
                std::hint::black_box(paint(ui, &mut state, &bar, &data));
                if n >= 100 {
                    samples.push(start.elapsed().as_nanos() as u64);
                }
            });
        }
        samples.sort_unstable();
        let mean = samples.iter().sum::<u64>() as f64 / samples.len() as f64 / 1000.;
        eprintln!(
            "{size:?} mean {mean:.2} µs, median {} µs, p95 {} µs",
            samples[samples.len() / 2] / 1000,
            samples[samples.len() * 95 / 100] / 1000
        );
    }
}

#[test]
#[ignore = "offline comparison with the approved expandable bar"]
fn tray_gallery() {
    let Some(dir) = gallery_dir() else {
        return;
    };
    std::fs::create_dir_all(dir).unwrap();
    let sample = std::env::var_os("DEGENVIEW_BAR_SAMPLE").is_some();
    for locale in [
        Locale::ENGLISH,
        Locale::from_tag("de").unwrap(),
        Locale::PSEUDO,
    ] {
        for light in [false, true] {
            for width in [900, 1280, 1600, 2560] {
                for scale in [100, 150, 200] {
                    if sample
                        && (locale != Locale::ENGLISH
                            || !matches!(width, 900 | 1600)
                            || scale != 100)
                    {
                        continue;
                    }
                    let ppp = scale as f32 / 100.;
                    let name = format!(
                        "tray-{}-{}-{width}-{scale}",
                        locale.tag(),
                        if light { "light" } else { "dark" }
                    );
                    with_locale(locale, || {
                        with_timezone(ChartTimezone::NewYork, || {
                            let (bar, mut data) = example();
                            let mut view = screen(width as f32 / ppp, 900., ppp, light);
                            for (size, kind) in [
                                (None, "closed"),
                                (Some(Size::Two), "two"),
                                (Some(Size::Three), "three"),
                                (Some(Size::Full), "full"),
                            ] {
                                data.tray.select(size);
                                capture_tray(&mut view, &format!("{name}-{kind}"), &bar, &data);
                            }
                            other_states(&mut view, &name);
                        })
                    });
                }
            }
        }
    }
}
