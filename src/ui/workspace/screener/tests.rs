use super::*;
use eframe::egui::{Event, Pos2, Rect, Shape};
use local_charts_market_core::Kline;
use local_charts_market_core::screener::{Candidate, Cap, Metrics};

struct Rig {
    ctx: egui::Context,
    prefs: Preferences,
    view: View,
    rows: Vec<Row>,
    now: f64,
    size: egui::Vec2,
    words: Vec<(String, Pos2)>,
    copied: Vec<String>,
    watchlists: Vec<crate::model::watchlist::Watchlist>,
    daily: bool,
    place: Place,
}

/// The page with room around it, as a dock has.
fn page(ui: &mut Ui) -> Ui {
    let room = ui.max_rect().shrink(12.0);
    ui.new_child(egui::UiBuilder::new().max_rect(room))
}

pub(super) fn sample_rows() -> Vec<Row> {
    let bars = (1..=210)
        .map(|i| Kline {
            open_time: i * 86_400_000,
            close_time: (i + 1) * 86_400_000 - 1,
            open: 30.0,
            close: 32.0,
            high: 34.0,
            low: 28.0,
            volume: 200_000.0,
        })
        .collect::<Vec<_>>();
    ["XYZ", "ABC"]
        .into_iter()
        .map(|symbol| Row {
            stock: Candidate {
                ticker: symbol.into(),
                name: format!("{symbol} Inc."),
                cap: Cap::AtLeast(300.0),
            },
            data: Metrics::calculate(&bars, 6).unwrap(),
            extended: Default::default(),
        })
        .collect()
}

impl Rig {
    fn new(w: f32, h: f32) -> Self {
        let rows = sample_rows();
        Self {
            ctx: egui::Context::default(),
            prefs: Preferences::default(),
            view: View::default(),
            now: 0.0,
            rows,
            size: vec2(w, h),
            words: Vec::new(),
            copied: Vec::new(),
            watchlists: Vec::new(),
            daily: false,
            place: Place::Docked,
        }
    }
    fn frame(&mut self, events: Vec<Event>) -> Option<Action> {
        let mut action = None;
        self.now += 0.05;
        let ctx = self.ctx.clone();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            time: Some(self.now),
            ..Default::default()
        };
        let preview = self
            .watchlists
            .iter()
            .find(|list| Some(list.id) == self.prefs.watchlist)
            .map(|list| crate::model::screener::WatchlistPreview::new(list, self.prefs.source));
        let mut output = ctx.run_ui(raw, |ui| {
            action = self
                .view
                .show(
                    &mut page(ui),
                    &mut self.prefs,
                    Input {
                        rows: &self.rows,
                        daily: self.daily,
                        watchlists: &self.watchlists,
                        watchlist: preview.as_ref(),
                        checked: 50,
                        total: 50,
                        stamp: 1_797_987_600_000,
                        spot: Spot {
                            place: self.place,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                )
                .or(action.take());
        });
        output.textures_delta.clear();
        for command in output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                self.copied.push(text);
            }
        }
        self.words = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => {
                    let center = t.pos + t.galley.size() / 2.0;
                    s.clip_rect
                        .contains(center)
                        .then(|| (t.galley.text().to_string(), center))
                }
                _ => None,
            })
            .collect();
        action
    }
    fn settle(&mut self) {
        for _ in 0..5 {
            self.frame(Vec::new());
        }
    }
    fn word(&self, label: &str) -> Pos2 {
        self.words
            .iter()
            .find(|(word, _)| word == label)
            .map(|t| t.1)
            .unwrap_or_else(|| panic!("missing {label} in {:?}", self.words))
    }
    fn click(&mut self, at: Pos2) -> Option<Action> {
        self.frame(vec![Event::PointerMoved(at)]);
        let step = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(vec![step(true)]);
        self.frame(vec![step(false)])
    }
}

/// Reproducible public illustration, without watchlists or quotes from a real provider.
#[test]
fn windows_screener_screenshot_uses_sample_data_only() {
    use crate::ui::render_tests::{Screen, gallery_dir};
    if gallery_dir().is_none() {
        return;
    }
    let mut rig = Rig::new(1540.0, 850.0);
    let sample = rig.rows[0].clone();
    let stocks = [
        ("ALDR", "Alder Systems"),
        ("KMET", "Komet Solar"),
        ("ORBN", "Orbit North"),
        ("BRCH", "Birch Semiconductors"),
        ("WLDG", "Wildgrove"),
        ("FLNT", "Flint Materials"),
        ("ESTW", "Eastwood Pharma"),
        ("LYNX", "Lynx Robotics"),
        ("ABRG", "Arbor Grid"),
        ("TILA", "Tilia Networks"),
        ("MESA", "Mesa Mining"),
        ("VCTA", "Vecta Optics"),
        ("VYNE", "Vyne Analytics"),
        ("SYLO", "Sylo Health"),
        ("TRNV", "Terra Nova"),
        ("BNCS", "Beacon Storage"),
        ("PANO", "Panorama Bio"),
        ("ELDR", "Elder Labs"),
        ("CLAY", "Clay Manufacturing"),
        ("RVEL", "Ravel Textiles"),
    ];
    let mut seed = 337u32;
    let mut n = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as f64 / u32::MAX as f64
    };
    let mut rows = Vec::new();
    for (ticker, name) in stocks {
        let mut row = sample.clone();
        row.stock = Candidate {
            ticker: ticker.into(),
            name: name.into(),
            cap: Cap::Millions(330.0 + 22500.0 * n().powi(3)),
        };
        let d = &mut row.data;
        d.day = 20714;
        d.price = 5.0 + 172.0 * n().powi(2);
        // Deterministic day-to-day paths, independently of the latest day's change.
        d.averages.close = d.price;
        d.averages.day = d.day;
        for v in &mut d.averages.levels {
            *v = Some(d.price * (0.72 + n() * 0.44));
        }
        let nearest = (n() * 12.0) as usize;
        d.averages.levels[nearest] = Some(d.price * (1.0 + (n() - 0.5) * 0.08));
        let mut price = d.price;
        let mut closes = [0.0; 30];
        let drift = n() * 0.032 - 0.015;
        for point in closes.iter_mut().rev() {
            *point = price;
            price *= 1.0 + drift + (n() - 0.5) * 0.075;
        }
        d.trend = Some(closes);
        d.adr = Some(5.0 + 4.3 * n());
        d.atr = d.adr.map(|a| a * 0.01 * d.price);
        d.average = Some(480_000.0 + 11_000_000.0 * n().powi(2));
        d.relative = Some(0.47 + 1.5 * n());
        d.volume = d.average.unwrap() * d.relative.unwrap();
        d.change = Some(n() * 9.2 - 3.5);
        d.gap = Some(n() * 3.1 - 1.1);
        d.gain = Some(100.0 + 138.0 * n());
        // Synthetic reference prices. Keep the short and long columns distinct
        // without ever reading a saved screen or a real provider.
        let sample = rows.len() as f64;
        let history = (0..=1860)
            .rev()
            .map(|age| {
                let day = d.day - age;
                let wave = ((sample + 3.) * (age as f64 + 1.) * 0.181).sin();
                let gain = match age {
                    0 => 0.,
                    1..=10 => 2. + 9. * wave,
                    11..=40 => 9. + 24. * wave,
                    41..=100 => 43. + 57. * wave,
                    101..=200 => d.gain.unwrap(),
                    201..=400 => 65. + 99. * wave,
                    401..=1200 => 98. + 140. * wave,
                    _ => 140. + 201. * wave,
                };
                let close = d.price / (1. + gain / 100.);
                Kline {
                    open_time: day * 86_400_000,
                    close_time: (day + 1) * 86_400_000 - 1,
                    open: close,
                    high: close,
                    low: close,
                    close,
                    volume: d.volume,
                }
            })
            .collect::<Vec<_>>();
        d.performance = local_charts_market_core::screener::Performance::from_daily(&history);
        d.below_high = Some(1.0 + 26.0 * n());
        d.rsi = Some(34.0 + 40.0 * n());
        row.extended.day = Some(d.day);
        row.extended.pre_volume = Some((n() * 0.044) * d.volume);
        row.extended.post_volume = Some((n() * 0.076) * d.volume);
        row.extended.pre_change = Some(n() * 4.7 - 1.5);
        row.extended.relative_at_time = Some(0.65 + 1.75 * n());
        rows.push(row);
    }
    let mut screen = Screen::new(vec2(1560.0, 872.0));
    screen.ctx.set_zoom_factor(1.0);
    egui_extras::install_image_loaders(&screen.ctx);
    for pass in 0..25 {
        if pass == 5 {
            rig.view.section = table::Section::Averages;
            rig.view.sort.reset(rig.view.section);
        }
        if pass == 10 {
            rig.view.section = table::Section::Overview;
            rig.view.sort.reset(rig.view.section);
            rig.view.desk.browse = true;
            rig.view
                .desk
                .open(&rig.prefs, local_charts_market_core::screener::Metric::Adr);
        }
        if pass == 15 {
            use local_charts_market_core::screener::{Interval, Metric};
            let mut filters = rig.prefs.filters();
            let mut r = Metric::Rsi.suggested(rig.prefs.preset);
            r.interval = Interval::Week;
            filters.set(rig.prefs.preset, Metric::Rsi, Some(r));
            rig.prefs.set_filters(filters);
            rig.view.desk.search = "RSI".into();
            rig.view.desk.open(&rig.prefs, Metric::Rsi);
        }
        if pass == 20 {
            rig.prefs = Preferences::default();
            rig.view = View::default();
            rig.view.section = table::Section::Performance;
            rig.view.sort.reset(rig.view.section);
        }
        let output = screen.run(vec![], |ui| {
            rig.view.show(
                &mut page(ui),
                &mut rig.prefs,
                Input {
                    rows: &rows,
                    checked: 50,
                    total: 50,
                    stamp: 1_789_761_600_000,
                    ..Default::default()
                },
            );
        });
        if pass == 4 {
            assert!(Screen::words(&output).iter().any(|v| v == "KK_6M"));
            screen.save("windows-screener", output);
        } else if pass == 9 {
            screen.save("windows-averages", output);
        } else if pass == 14 {
            screen.save("windows-filters", output);
        } else if pass == 19 {
            screen.save("windows-weekly", output);
        } else if pass == 24 {
            screen.save("windows-performance", output);
        }
    }
}

#[test]
fn lane_d4_live_study_sort_survives_undo_of_a_daily_section_change() {
    use crate::model::screener::Column;
    use local_charts_market_core::screener::Metric;
    let mut rig = Rig::new(1740., 920.);
    let metric = Metric::Roc;
    let rule = metric.suggested(rig.prefs.preset);
    let key = rule.field(metric);
    let mut filters = rig.prefs.filters();
    filters.set(rig.prefs.preset, metric, Some(rule));
    rig.prefs.set_filters(filters);
    rig.rows[0].data.gain = Some(5.);
    rig.rows[1].data.gain = Some(20.);
    rig.rows[0].data.instances.insert(key, Some(42.));
    rig.rows[1].data.instances.insert(key, Some(11.));
    rig.settle();
    let title = Column::Study(key).title(rig.prefs.preset, &rig.prefs.filters());
    let header = rig
        .words
        .iter()
        .filter(|(word, _)| word == &title)
        .map(|(_, pos)| *pos)
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("ROC header");
    let first = |r: &Rig| {
        table::matching(&r.rows, "", &r.view.sort)[0]
            .stock
            .ticker
            .clone()
    };
    assert_eq!(first(&rig), "ABC");
    rig.click(header);
    rig.settle();
    assert_eq!(
        first(&rig),
        "XYZ",
        "ROC descending before entering daily preview"
    );
    assert_eq!(
        rig.prefs.sort_column, None,
        "dynamic study sorting is in-memory only"
    );
    rig.daily = true;
    rig.settle();
    rig.click(rig.word("Performance"));
    rig.settle();
    assert_eq!(
        rig.view.section,
        crate::model::screener::Section::Performance
    );
    rig.frame(hotkey(egui::Key::Z, primary()));
    rig.settle();
    assert_eq!(rig.view.section, crate::model::screener::Section::Overview);
    rig.daily = false;
    rig.view.unload();
    rig.settle();
    assert_eq!(first(&rig), "XYZ", "Undo discarded the live ROC sort");
}

#[test]
fn redo_in_live_mode_restores_extended_sort_opened_during_daily_preview() {
    use crate::model::screener::{Column, Screen, Section};

    let mut rig = Rig::new(1740., 920.);
    rig.prefs.extended = true;
    rig.rows[0].data.gain = Some(5.0);
    rig.rows[0].extended.pre_change = Some(1.0);
    rig.rows[1].data.gain = Some(20.0);
    rig.rows[1].extended.pre_change = Some(10.0);
    let mut ext = Screen::capture(&rig.prefs, Section::All);
    ext.sort_column = Some(Column::PreChange);
    ext.sort_ascending = Some(true);
    std::sync::Arc::make_mut(&mut rig.prefs.saved).insert("Ext".into(), ext.clone());
    rig.settle();

    rig.daily = true;
    rig.settle();
    rig.view.open_imported_screen(&mut rig.prefs, "Ext", &ext);
    rig.settle();
    // Undo in daily mode pushes the daily-degraded sort onto redo.
    rig.frame(hotkey(egui::Key::Z, primary()));
    rig.settle();

    rig.daily = false;
    rig.view.unload();
    rig.settle();
    // Redo in live mode must restore PreChange ascending ("XYZ" = 1.0 before "ABC" = 10.0).
    rig.frame(hotkey(egui::Key::Z, primary() | egui::Modifiers::SHIFT));
    rig.settle();
    assert_eq!(rig.prefs.sort_column, Some(Column::PreChange));
    assert_eq!(rig.prefs.sort_ascending, Some(true));
    let ordered = table::matching(&rig.rows, "", &rig.view.sort);
    assert_eq!(
        ordered[0].stock.ticker, "XYZ",
        "live Redo stayed stuck in daily-degraded sort instead of PreChange ascending"
    );
}

#[test]
fn lane_d3_chart_passive_daily_preview_preserves_live_study_sort() {
    use crate::model::screener::Column;
    use local_charts_market_core::screener::Metric;
    let mut rig = Rig::new(1740., 920.);
    let metric = Metric::Roc;
    let rule = metric.suggested(rig.prefs.preset);
    let key = rule.field(metric);
    let mut filters = rig.prefs.filters();
    filters.set(rig.prefs.preset, metric, Some(rule));
    rig.prefs.set_filters(filters);
    rig.rows[0].data.gain = Some(5.);
    rig.rows[1].data.gain = Some(20.);
    rig.rows[0].data.instances.insert(key, Some(42.));
    rig.rows[1].data.instances.insert(key, Some(11.));
    rig.settle();
    let title = Column::Study(key).title(rig.prefs.preset, &rig.prefs.filters());
    let header = rig
        .words
        .iter()
        .filter(|(word, _)| word == &title)
        .map(|(_, pos)| *pos)
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("ROC header");
    let first = |r: &Rig| {
        table::matching(&r.rows, "", &r.view.sort)[0]
            .stock
            .ticker
            .clone()
    };
    assert_eq!(first(&rig), "ABC");
    rig.click(header);
    rig.settle();
    assert_eq!(
        first(&rig),
        "XYZ",
        "ROC descending before entering daily preview"
    );
    assert_eq!(
        rig.prefs.sort_column, None,
        "dynamic study sorting is in-memory only"
    );
    rig.daily = true;
    rig.settle();
    rig.daily = false;
    rig.view.unload();
    rig.settle();
    assert_eq!(
        first(&rig),
        "XYZ",
        "passive preview discarded the live ROC sort"
    );
}

#[test]
fn lane_d2_daily_section_then_undo_restores_the_actual_live_sort() {
    use crate::model::screener::{Column, Screen, Section};
    let mut rig = Rig::new(1740., 920.);
    rig.rows[0].data.price = 30.;
    rig.rows[0].data.gain = Some(5.);
    rig.rows[1].data.price = 40.;
    rig.rows[1].data.gain = Some(20.);
    let mut screen = Screen::capture(&rig.prefs, Section::Overview);
    screen.sort_column = Some(Column::Price);
    screen.sort_ascending = Some(true);
    rig.view
        .open_imported_screen(&mut rig.prefs, "Cheap", &screen);
    rig.settle();
    let first = |r: &Rig| {
        table::matching(&r.rows, "", &r.view.sort)[0]
            .stock
            .ticker
            .clone()
    };
    assert_eq!(first(&rig), "XYZ");
    rig.daily = true;
    rig.settle();
    rig.click(rig.word("Performance"));
    rig.settle();
    assert_eq!(rig.view.section, Section::Performance);
    rig.frame(hotkey(egui::Key::Z, primary()));
    rig.settle();
    rig.daily = false;
    rig.view.unload();
    rig.settle();
    assert_eq!(rig.view.section, Section::Overview);
    assert_eq!(rig.prefs.sort_column, Some(Column::Price));
    assert_eq!(rig.prefs.sort_ascending, Some(true));
    assert_eq!(
        first(&rig),
        "XYZ",
        "Undo restored Price in preferences but still ranks by Gain"
    );
}

#[test]
fn opening_a_pinned_screen_after_daily_tab_click_restores_its_saved_sort() {
    use crate::model::screener::{Column, PinnedScreen, Screen, Section};
    let mut rig = Rig::new(1740., 920.);
    rig.rows[0].data.price = 30.;
    rig.rows[0].data.gain = Some(5.);
    rig.rows[1].data.price = 40.;
    rig.rows[1].data.gain = Some(20.);
    let mut screen = Screen::capture(&rig.prefs, Section::Overview);
    screen.sort_column = Some(Column::Price);
    screen.sort_ascending = Some(true);
    std::sync::Arc::make_mut(&mut rig.prefs.saved).insert("Cheap".to_owned(), screen.clone());
    rig.prefs
        .toggle_screen_pin(PinnedScreen::Saved("Cheap".to_owned()));
    rig.view
        .open_imported_screen(&mut rig.prefs, "Cheap", &screen);
    rig.settle();
    let first = |r: &Rig| {
        table::matching(&r.rows, "", &r.view.sort)[0]
            .stock
            .ticker
            .clone()
    };
    assert_eq!(first(&rig), "XYZ");
    rig.daily = true;
    rig.settle();
    rig.click(rig.word("Performance"));
    rig.settle();
    assert_eq!(rig.view.section, Section::Performance);
    let pin = rig
        .words
        .iter()
        .filter(|(word, _)| word == "Cheap")
        .map(|(_, pos)| *pos)
        .next_back()
        .expect("pinned Cheap chip");
    rig.click(pin);
    rig.settle();
    rig.daily = false;
    rig.view.unload();
    rig.settle();
    assert_eq!(rig.view.section, Section::Overview);
    assert_eq!(rig.prefs.sort_column, Some(Column::Price));
    assert_eq!(rig.prefs.sort_ascending, Some(true));
    assert_eq!(
        first(&rig),
        "XYZ",
        "Opening a pinned screen after daily tab click must restore Price instead of Gain"
    );
}

#[test]
fn daily_default_screen_new_screen_and_unload_resync_live_sort() {
    use crate::model::screener::{Column, PinnedScreen, Screen, Section};
    let mut rig = Rig::new(1740., 920.);
    rig.rows[0].data.price = 30.;
    rig.rows[0].data.gain = Some(5.);
    rig.rows[1].data.price = 40.;
    rig.rows[1].data.gain = Some(20.);
    let first = |r: &Rig| {
        table::matching(&r.rows, "", &r.view.sort)[0]
            .stock
            .ticker
            .clone()
    };

    // (a) Opening a default (sort_column = None) pinned screen in daily mode resets Price -> Gain.
    let mut cheap = Screen::capture(&rig.prefs, Section::Overview);
    cheap.sort_column = Some(Column::Price);
    cheap.sort_ascending = Some(true);
    let mut default_screen = Screen::capture(&rig.prefs, Section::Overview);
    default_screen.sort_column = None;
    default_screen.sort_ascending = None;
    std::sync::Arc::make_mut(&mut rig.prefs.saved).insert("Default".to_owned(), default_screen);
    rig.prefs
        .toggle_screen_pin(PinnedScreen::Saved("Default".to_owned()));
    rig.view
        .open_imported_screen(&mut rig.prefs, "Cheap", &cheap);
    rig.settle();
    assert_eq!(first(&rig), "XYZ");
    rig.daily = true;
    rig.settle();
    rig.click(rig.word("Default"));
    rig.settle();
    rig.daily = false;
    rig.view.unload();
    rig.settle();
    assert_eq!(rig.prefs.sort_column, None);
    assert_eq!(
        first(&rig),
        "ABC",
        "Default screen (sort_column = None) stayed stuck on Price ascending"
    );

    // (b) Daily tab click then unload must restore prefs sort (Price asc) instead of stale Gain.
    rig.view
        .open_imported_screen(&mut rig.prefs, "Cheap", &cheap);
    rig.settle();
    assert_eq!(first(&rig), "XYZ");
    rig.daily = true;
    rig.settle();
    rig.click(rig.word("Performance"));
    rig.settle();
    rig.daily = false;
    rig.view.unload();
    rig.settle();
    assert_eq!(rig.prefs.sort_column, Some(Column::Price));
    assert_eq!(rig.prefs.sort_ascending, Some(true));
    assert_eq!(
        first(&rig),
        "XYZ",
        "Daily tab click followed by unload left live sort stuck on Gain"
    );
}

#[test]
fn daily_mode_falls_back_when_removed_filter_leaves_dynamic_sort_column() {
    use crate::model::screener::{Column, Screen, Section};
    use local_charts_market_core::screener::Metric;
    let mut rig = Rig::new(1740., 920.);
    rig.rows[0].data.gain = Some(5.);
    rig.rows[1].data.gain = Some(20.);
    rig.prefs.clear_rules();
    let mut screen = Screen::capture(&rig.prefs, Section::Overview);
    screen.sort_column = Some(Column::ReturnAt(0));
    screen.sort_ascending = Some(true);
    rig.view
        .open_imported_screen(&mut rig.prefs, "Dynamic", &screen);
    rig.daily = true;
    rig.settle();
    assert!(
        rig.prefs
            .filters()
            .rule(rig.prefs.preset, Metric::Return)
            .is_none()
    );
    let shown = rig.view.shown_sort(&rig.prefs);
    let ranked = rig.view.ranked.daily(&rig.rows, "", &shown, 1);
    assert_eq!(
        ranked[0].stock.ticker, "ABC",
        "daily ranking kept removed dynamic sort column instead of Gain"
    );
}

#[test]
fn performance_periods_are_adjacent_and_copying_a_return_preserves_the_original() {
    use local_charts_market_core::screener::{Metric, Performance};
    let mut rig = Rig::new(1740., 920.);
    rig.settle();
    rig.click(rig.word("Performance"));
    rig.settle();
    let centers = Performance::LABELS.map(|v| rig.word(v).x);
    assert!(centers.windows(2).all(|pair| pair[0] < pair[1]));
    let original = rig.prefs.clone();
    rig.click(rig.word("Return 6M"));
    rig.settle();
    rig.click(rig.word("Add another copy"));
    rig.settle();
    rig.click(rig.word("Apply"));
    rig.settle();
    let periods = rig
        .prefs
        .filters()
        .active(rig.prefs.preset)
        .filter(|(m, _)| *m == Metric::Return)
        .map(|(_, r)| r.horizon())
        .collect::<Vec<_>>();
    assert_eq!(periods, ["6M", "1W"]);
    rig.click(rig.word("Return 1W"));
    rig.settle();
    rig.click(rig.word("Remove"));
    assert_eq!(rig.prefs, original);
}

#[test]
fn applied_rules_stay_above_results_with_presets_catalog_and_editor_open_or_closed() {
    let mut rig = Rig::new(1550., 880.);
    let check = |rig: &mut Rig| {
        rig.settle();
        let cap = rig.word("$300M");
        assert!(
            cap.y < rig.word("Overview").y,
            "conditions belong above the tabs"
        );
        assert!(cap.x > rig.word("Add filter").x);
        assert_eq!(
            rig.words.iter().filter(|(word, _)| word == "$300M").count(),
            1
        );
        assert!(rig.word("Return 6M").y < rig.word("Overview").y);
    };
    check(&mut rig);
    rig.click(rig.word("Add filter"));
    check(&mut rig);
    rig.click(rig.word("ADR"));
    check(&mut rig);
    rig.click(rig.word("Cancel"));
    check(&mut rig);
    rig.click(rig.word("ADR"));
    rig.settle();
    rig.click(rig.word("Apply"));
    check(&mut rig);
    rig.view.filters_hidden = true;
    check(&mut rig);
    rig.view.filters_hidden = false;
    rig.view.desk.browse = false;
    check(&mut rig);
}

#[test]
fn the_filter_search_starts_ready_for_typing_and_refreshes_when_cleared() {
    let mut rig = Rig::new(1490., 880.);
    rig.settle();
    rig.click(rig.word("Add filter"));
    rig.settle();
    rig.frame(vec![Event::Text("relative strength".into())]);
    rig.settle();
    assert_eq!(rig.view.desk.search, "relative strength");
    rig.word("RSI");
    assert!(!rig.words.iter().any(|(s, _)| s == "ATR"));
    rig.view.desk.search.clear();
    rig.settle();
    rig.word("ATR");
    let original = rig.prefs.clone();
    rig.view.desk.search = "sma 200d".into();
    rig.settle();
    rig.click(rig.word("Δ 200D SMA"));
    rig.settle();
    assert!(rig.view.desk.draft.is_some());
    assert!(rig.prefs.same_request(&original));
    rig.click(rig.word("Apply"));
    let active = rig.prefs.filters();
    assert!(active.active(rig.prefs.preset).any(|(metric, r)| metric
        == local_charts_market_core::screener::Metric::MaDistance
        && r.period == 3));
}

#[test]
fn a_filter_draft_can_be_cancelled_or_applied_then_removed_without_a_request() {
    use local_charts_market_core::screener::Metric;
    let mut rig = Rig::new(1560., 870.);
    rig.settle();
    let before = rig.prefs.clone();
    assert_eq!(rig.click(rig.word("Add filter")), None);
    rig.settle();
    assert!(rig.word("ADR").y < rig.word("ATR").y);
    assert_eq!(rig.click(rig.word("ATR")), None);
    rig.settle();
    assert!(rig.word("Apply").x > rig.word("ADR").x);
    assert_eq!(rig.click(rig.word("Cancel")), None);
    assert_eq!(rig.prefs, before);
    rig.settle();
    assert_eq!(rig.click(rig.word("ATR")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("Apply")), None);
    assert_eq!(
        rig.prefs.filters().period(rig.prefs.preset, Metric::Atr),
        14
    );
    assert!(
        rig.prefs
            .filters()
            .rule(rig.prefs.preset, Metric::Atr)
            .is_some()
    );
    rig.settle();
    assert_eq!(rig.click(rig.word("ATR")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("Remove")), None);
    assert_eq!(rig.prefs, before);
}

#[test]
fn quick_capitalization_accepts_mixed_case_and_escape_restores_the_value() {
    use local_charts_market_core::screener::Metric;
    let mut rig = Rig::new(1540., 900.);
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    for (from, entry, commit, expected) in [
        ("$300M", "1.5b", true, 1500.),
        ("$1.5B", "25k", false, 1500.),
        ("$1.5B", "600K", true, 0.6),
    ] {
        rig.settle();
        assert_eq!(rig.click(rig.word(from)), None);
        rig.settle();
        assert_eq!(rig.frame(vec![Event::Text(entry.into())]), None);
        let mut event = key(if commit {
            egui::Key::Enter
        } else {
            egui::Key::Escape
        });
        assert_eq!(rig.frame(vec![event.clone()]), None);
        if let Event::Key { pressed, .. } = &mut event {
            *pressed = false
        }
        rig.frame(vec![event]);
        assert_eq!(
            rig.prefs
                .filters()
                .rule(rig.prefs.preset, Metric::MarketCap)
                .unwrap()
                .value,
            expected
        );
    }
}
#[test]
fn a_file_can_be_filtered_sorted_and_closed_without_changing_providers() {
    use crate::model::screener::snapshot::Table;
    let mut tab = Table::new(["Symbol", "Sector", "Estimate"].map(String::from).into());
    for row in [["XYZ", "Energy", "8%"], ["ABC", "Technology", "6%"]] {
        tab.push(row.map(String::from).into())
    }
    tab.finish();
    let mut rig = Rig::new(1366., 768.);
    let original = rig.prefs.clone();
    rig.view.snapshot(tab);
    rig.settle();
    assert!(rig.word("ABC").y < rig.word("XYZ").y);
    let heading = rig
        .words
        .iter()
        .find(|(s, at)| s == "Estimate" && at.x > 390.)
        .unwrap()
        .1;
    assert_eq!(rig.click(heading), None);
    rig.settle();
    assert!(rig.word("XYZ").y < rig.word("ABC").y);
    assert_eq!(rig.click(rig.word("Sector")), None);
    rig.settle();
    let field = rig.word("Value") + vec2(14., 26.);
    rig.click(field);
    rig.frame(vec![Event::Text("ener".into())]);
    rig.settle();
    rig.word("ABC");
    assert_eq!(rig.click(rig.word("Apply")), None);
    rig.settle();
    rig.word("1 / 2");
    assert_eq!(
        rig.click(rig.word("XYZ")),
        Some(Action::Chart("XYZ".into()))
    );
    assert_eq!(rig.click(rig.word("Close file")), Some(Action::Unload));
    assert_eq!(rig.prefs, original);
}
#[test]
fn screen_is_usable_on_a_laptop_and_a_wide_monitor() {
    for size in [vec2(1280.0, 720.0), vec2(2440.0, 1280.0)] {
        let mut rig = Rig::new(size.x, size.y);
        rig.settle();
        let row = rig.word("XYZ");
        assert!(row.y < size.y - 10.0);
        assert!(rig.word("Presets").x < rig.word("XYZ").x);
        assert!(rig.word("Filters").x < row.x);
        assert!(
            rig.words
                .iter()
                .any(|(label, at)| label == "Price" && at.x > row.x)
        );
        rig.word("ADR %");
        assert!(rig.word("Refresh").x < size.x);
        assert_eq!(rig.click(row), Some(Action::Chart("XYZ".into())));
    }
}

#[test]
fn copy_uses_only_the_filtered_tickers_in_the_visible_order() {
    let mut rig = Rig::new(1366.0, 768.0);
    rig.settle();
    let order = if rig.word("ABC").y < rig.word("XYZ").y {
        "ABC, XYZ"
    } else {
        "XYZ, ABC"
    };
    assert_eq!(rig.click(rig.word("Copy tickers")), None);
    rig.settle();
    assert_eq!(rig.copied, [order]);
    rig.word("Copied");
    rig.view.clear_filter();
    rig.view.query = "xy".into();
    rig.settle();
    assert_eq!(rig.click(rig.word("Copy tickers")), None);
    assert_eq!(rig.copied, [order, "XYZ"]);
}

#[test]
fn typing_filters_the_counter_and_rows_without_running_the_screen_again() {
    let mut rig = Rig::new(1366.0, 768.0);
    rig.rows[0].stock.name = "North Valley".into();
    rig.settle();
    rig.word("Results  2");
    rig.view.query = " valley ".into();
    rig.settle();
    rig.word("Results  1");
    rig.word("XYZ");
    assert!(!rig.words.iter().any(|(w, _)| w == "ABC"));
    rig.view.query = "nomatch".into();
    rig.settle();
    rig.word("Results  0");
    rig.word("No matches");
    rig.view.query = "abc".into();
    rig.settle();
    assert_eq!(
        rig.click(rig.word("ABC")),
        Some(Action::Chart("ABC".into()))
    );
}

#[test]
fn presets_and_refresh_are_separate_so_changes_never_spend_a_quota() {
    let mut rig = Rig::new(1400.0, 800.0);
    rig.settle();
    assert_eq!(rig.click(rig.word("KK_6M")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("KK_3M")), None);
    assert_eq!(rig.prefs.preset, Preset::ThreeMonths);
    rig.settle();
    assert_eq!(rig.click(rig.word("Refresh")), Some(Action::Run));
    rig.settle();
    let close = egui::pos2(rig.size.x - 48.0, rig.word("Refresh").y);
    assert_eq!(rig.click(close), Some(Action::Close));
}

#[test]
fn hides_and_restores_presets_without_touching_the_screen_or_the_selection() {
    let mut rig = Rig::new(1420.0, 800.0);
    rig.settle();
    let initial = rig.prefs.clone();
    let top = rig.word("Stock screener");
    let ticker = rig.word("XYZ");
    let fold = egui::pos2(12.0 + (1420.0_f32 - 24.0) * 0.17 - 29.0, top.y);
    assert_eq!(rig.click(fold), None);
    rig.settle();
    assert!(rig.view.filters_hidden);
    assert!(rig.word("XYZ").x < ticker.x - 150.0);
    assert_eq!(rig.click(egui::pos2(38.0, top.y)), None);
    rig.settle();
    assert_eq!(rig.prefs, initial);
    assert_eq!(rig.word("XYZ"), ticker);
}

#[test]
fn ranking_the_selected_average_uses_absolute_distance_and_missing_always_goes_last() {
    let mut rig = Rig::new(1370.0, 765.0);
    let mut absent = rig.rows[0].clone();
    absent.stock.ticker = "NONE".into();
    absent.data.averages.levels = [None; 12];
    rig.rows.push(absent);
    for (row, (price, level)) in rig.rows.iter_mut().zip([(99.99, 100.0), (10.04, 10.0)]) {
        row.data.averages.close = price;
        row.data.averages.levels[3] = Some(level);
    }
    rig.prefs.selected_mas = 1 << 3;
    rig.settle();
    assert_eq!(rig.click(rig.word("MA distance")), None);
    rig.settle();
    assert!(rig.word("XYZ").y < rig.word("ABC").y);
    assert!(rig.word("ABC").y < rig.word("NONE").y);
    rig.word("200D");
    assert_eq!(rig.click(rig.word("Δ USD")), None);
    rig.settle();
    assert!(rig.word("XYZ").y < rig.word("ABC").y);
    assert_eq!(rig.click(rig.word("Δ USD")), None);
    rig.settle();
    assert!(rig.word("XYZ").y > rig.word("ABC").y);
    assert!(rig.word("XYZ").y < rig.word("NONE").y);
}

fn hotkey(key: egui::Key, modifiers: egui::Modifiers) -> Vec<Event> {
    [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            modifiers,
            repeat: false,
        })
        .collect()
}
fn primary() -> egui::Modifiers {
    use egui::Modifiers as M;
    M::COMMAND
        | if crate::ui::shortcut::is_mac() {
            M::MAC_CMD
        } else {
            M::CTRL
        }
}

#[test]
fn rows_and_group_flags_use_the_current_table_order_and_enter_opens_one_chart() {
    use egui::{Key, Modifiers as M};
    let mut rig = Rig::new(1500., 880.);
    rig.settle();
    assert_eq!(rig.frame(hotkey(Key::ArrowDown, M::NONE)), None);
    let first = rig.view.selection.cursor.clone().unwrap();
    rig.frame(hotkey(Key::ArrowDown, M::SHIFT));
    assert_ne!(rig.view.selection.cursor.as_ref(), Some(&first));
    assert!(
        matches!(rig.frame(hotkey(Key::Enter,M::ALT)),Some(Action::Flag(tickers)) if tickers.len()==2)
    );
    rig.frame(hotkey(Key::Space, M::SHIFT));
    assert_eq!(
        rig.frame(hotkey(Key::Enter, M::ALT)),
        Some(Action::Flag(vec![first.clone()]))
    );
    rig.frame(hotkey(Key::A, primary()));
    assert!(
        matches!(rig.frame(hotkey(Key::Enter,M::ALT)),Some(Action::Flag(tickers)) if tickers.len()==2)
    );
    assert_eq!(
        rig.frame(hotkey(Key::Enter, M::NONE)),
        Some(Action::Chart(first))
    );
}

/// Opening a row there can bring another tab to the front, so it takes a clear request.
#[test]
fn in_a_tab_or_window_of_its_own_one_click_only_selects_a_row() {
    use crate::model::screener::snapshot::Table;
    use egui::{Key, Modifiers as M};
    let chart = |ticker: &str| Some(Action::Chart(ticker.into()));
    for place in [Place::Tab, Place::Window] {
        for heatmap in [false, true] {
            let mut rig = Rig::new(1500., 880.);
            rig.place = place;
            rig.prefs.heatmap.visible = heatmap;
            rig.settle();
            assert_eq!(rig.click(rig.word("XYZ")), None, "{place:?} {heatmap}");
            assert_eq!(rig.view.selection.cursor.as_deref(), Some("XYZ"));
            assert_eq!(rig.click(rig.word("XYZ")), chart("XYZ"), "a double-click");
            rig.now += 1.0;
            assert_eq!(rig.click(rig.word("ABC")), None, "another row");
            assert_eq!(rig.frame(hotkey(Key::Enter, M::NONE)), chart("ABC"));
            let before = rig.view.selection.cursor.clone();
            assert_eq!(rig.frame(hotkey(Key::ArrowDown, M::NONE)), None);
            assert_eq!(rig.frame(hotkey(Key::ArrowUp, M::NONE)), None);
            assert!(rig.view.selection.cursor.is_some() && before.is_some());
            // Another row takes the place between two quick clicks: the second is on that one.
            rig.now += 1.0;
            let at = rig.word("ABC");
            assert_eq!(rig.click(at), None);
            rig.rows.retain(|row| row.stock.ticker != "ABC");
            assert_eq!(rig.click(at), None, "never selected, so not opened");
            assert_eq!(rig.view.selection.cursor.as_deref(), Some("XYZ"));
        }
        // The rows of a CSV file are the same to use.
        let mut tab = Table::new(["Symbol", "Sector"].map(String::from).into());
        for row in [["ABC", "Technology"], ["XYZ", "Energy"]] {
            tab.push(row.map(String::from).into());
        }
        tab.finish();
        let mut rig = Rig::new(1366., 768.);
        rig.place = place;
        rig.view.snapshot(tab);
        rig.settle();
        assert_eq!(rig.frame(hotkey(Key::Enter, M::NONE)), None, "no row yet");
        assert_eq!(rig.click(rig.word("XYZ")), None);
        assert_eq!(rig.click(rig.word("XYZ")), chart("XYZ"));
        assert_eq!(rig.frame(hotkey(Key::Enter, M::NONE)), chart("XYZ"));
        // Any cell selects its row, and the plain arrows move from there.
        rig.now += 1.0;
        assert_eq!(rig.click(rig.word("Technology")), None);
        assert_eq!(rig.frame(hotkey(Key::Enter, M::NONE)), chart("ABC"));
        let below = rig.word("XYZ").y > rig.word("ABC").y;
        let (to, back) = if below {
            (Key::ArrowDown, Key::ArrowUp)
        } else {
            (Key::ArrowUp, Key::ArrowDown)
        };
        for (key, row) in [(to, "XYZ"), (to, "XYZ"), (back, "ABC")] {
            assert_eq!(rig.frame(hotkey(key, M::NONE)), None);
            assert_eq!(rig.frame(hotkey(Key::Enter, M::NONE)), chart(row));
        }
    }
}

#[test]
fn screen_library_restores_columns_and_rules_without_forwarding_a_list_or_launching_a_scan() {
    use crate::model::screener::Column;
    use egui::{Key, Modifiers as M};
    let mut rig = Rig::new(1500., 880.);
    rig.prefs.lists.insert(DataSource::Ibkr, "SAMPLE".into());
    rig.prefs.columns.push(Column::Sma(3));
    rig.prefs.selected_mas = 8;
    rig.settle();
    let before = rig.prefs.clone();
    assert_eq!(rig.frame(hotkey(Key::S, primary())), None);
    rig.settle();
    rig.frame(vec![Event::Text("Day setup".into())]);
    rig.settle();
    let save = rig.word("Save");
    assert_eq!(rig.click(save), Some(Action::Save));
    assert!(rig.prefs.saved.contains_key("Day setup"));
    assert!(rig.prefs.portable().saved.is_empty());
    rig.settle();
    assert_eq!(rig.frame(hotkey(Key::N, M::SHIFT)), None);
    assert_eq!(rig.prefs.filters().active(rig.prefs.preset).count(), 0);
    assert!(rig.prefs.columns.is_empty());
    rig.settle();
    // New screen focuses the filter search. Ctrl+Z belongs to its text until we leave it.
    rig.frame(hotkey(Key::Z, primary()));
    assert!(rig.prefs.columns.is_empty());
    rig.click(egui::pos2(931., 734.));
    rig.settle();
    assert!(!rig.ctx.text_edit_focused());
    assert_eq!(rig.frame(hotkey(Key::Z, primary())), None);
    assert_eq!(rig.prefs.filters(), before.filters());
    assert_eq!(rig.prefs.columns, before.columns);
    rig.frame(hotkey(Key::Y, primary()));
    assert!(rig.prefs.columns.is_empty());
    rig.prefs.source = DataSource::Schwab;
    rig.prefs.lists.insert(DataSource::Schwab, "XYZ".into());
    rig.settle();
    rig.frame(hotkey(Key::Period, M::NONE));
    rig.settle();
    let name = rig.word("Day setup");
    assert_eq!(rig.click(name), None);
    assert_eq!(rig.prefs.filters(), before.filters());
    assert_eq!(rig.prefs.columns, before.columns);
    assert_eq!(rig.prefs.source, DataSource::Schwab);
    assert_eq!(rig.prefs.lists[&DataSource::Schwab], "XYZ");
    rig.settle();
    rig.frame(hotkey(Key::M, M::SHIFT));
    assert!(rig.view.screens.maximized());
    rig.frame(hotkey(Key::M, M::SHIFT));
    assert!(!rig.view.screens.maximized());
    rig.frame(hotkey(Key::C, M::SHIFT));
    rig.settle();
    assert!(
        rig.words
            .iter()
            .any(|(w, _)| w.eq_ignore_ascii_case("add column"))
    );
    rig.frame(vec![Event::Text("sma 200w".into())]);
    rig.settle();
    rig.click(rig.word("200W SMA"));
    assert!(rig.prefs.columns.contains(&Column::Sma(7)));
    rig.settle();
    rig.click(rig.word("Flash changes"));
    assert!(rig.prefs.flash_changes);
}

#[test]
fn screener_shortcut_gallery() {
    use crate::ui::render_tests::{Screen, gallery_dir};
    use egui::{Key, Modifiers as M};
    if gallery_dir().is_none() {
        return;
    }
    for (name, key, modifiers) in [
        ("columns", Key::C, M::SHIFT),
        ("library", Key::Period, M::NONE),
        ("save", Key::S, primary()),
    ] {
        let mut rig = Rig::new(1270., 710.);
        let mut screen = Screen::new(rig.size);
        screen.ctx.set_pixels_per_point(1.0);
        egui_extras::install_image_loaders(&screen.ctx);
        let saved = crate::model::screener::Screen::capture(&rig.prefs, table::Section::Overview);
        std::sync::Arc::make_mut(&mut rig.prefs.saved).insert("Daily breakouts".to_owned(), saved);
        for pass in 0..8 {
            if pass == 1 {
                screen.ctx.set_pixels_per_point(1.0);
            }
            let events = if pass == 2 {
                hotkey(key, modifiers)
            } else {
                vec![]
            };
            let output = screen.run(events, |ui| {
                rig.view.show(
                    &mut page(ui),
                    &mut rig.prefs,
                    Input {
                        rows: &rig.rows,
                        checked: rig.rows.len(),
                        total: rig.rows.len(),
                        stamp: 1_797_987_600_000,
                        ..Default::default()
                    },
                );
            });
            if pass == 7 {
                screen.save(&format!("screen-{name}"), output);
            }
        }
    }
}

#[test]
fn screener_watchlist_gallery() {
    use crate::model::screener::WatchlistPreview;
    use crate::model::watchlist::{Watchlist, WatchlistInstrument};
    use crate::ui::render_tests::{Clicker, gallery_dir};
    if gallery_dir().is_none() {
        return;
    }
    let mut rig = Rig::new(1320., 760.);
    let mut list = Watchlist::new("Momentum");
    for (source, ticker) in [
        (DataSource::Ibkr, "ALDR"),
        (DataSource::Ibkr, "KMET"),
        (DataSource::Ibkr, "BRCH"),
        (DataSource::Ibkr, "ORBN"),
        (DataSource::Schwab, "ELDR"),
        (DataSource::Binance, "BTCUSDT"),
    ] {
        list.push_unchecked(WatchlistInstrument::from_market(source, ticker, ticker));
    }
    let preview = WatchlistPreview::new(&list, DataSource::Ibkr);
    let lists = [list, Watchlist::new("Earnings")];
    let mut clicker = Clicker::new(rig.size);
    clicker.context().set_pixels_per_point(1.);
    egui_extras::install_image_loaders(&clicker.context());
    let mut render = |ui: &mut egui::Ui| {
        let _ = rig.view.show(
            &mut page(ui),
            &mut rig.prefs,
            Input {
                watchlists: &lists,
                watchlist: Some(&preview),
                ..Default::default()
            },
        );
    };
    for pass in 0..5 {
        if pass == 1 {
            clicker.context().set_pixels_per_point(1.);
        }
        clicker.frame(vec![], &mut render);
    }
    clicker.click_text(tr!("US stocks"), &mut render);
    clicker.save("screener-watchlist-scope", &mut render);
    clicker.click_text(tr!("Watchlist"), &mut render);
    clicker.save("screener-watchlist-preview", &mut render);
    clicker.click_text("Momentum", &mut render);
    clicker.save("screener-watchlist-lists", &mut render);
}

#[test]
fn selecting_watchlist_previews_same_feed_stocks_and_requires_explicit_cap_removal() {
    use crate::model::watchlist::{Watchlist, WatchlistInstrument};
    use local_charts_market_core::screener::Metric;
    let mut rig = Rig::new(1500., 880.);
    let mut list = Watchlist::new("Focus");
    list.push_unchecked(WatchlistInstrument::from_market(
        DataSource::Ibkr,
        "AMD",
        "AMD",
    ));
    list.push_unchecked(WatchlistInstrument::from_market(
        DataSource::Schwab,
        "NVDA",
        "NVDA",
    ));
    let id = list.id;
    rig.watchlists.push(list);
    rig.settle();
    assert_eq!(rig.click(rig.word("US stocks")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("Watchlist")), None);
    rig.settle();
    assert_eq!(rig.prefs.watchlist, Some(id));
    assert!(rig.words.iter().any(|(line, _)| line.contains("1 eligible")
        && line.contains("AMD")
        && !line.contains("NVDA")));
    assert!(
        rig.prefs
            .filters()
            .rule(rig.prefs.preset, Metric::MarketCap)
            .is_some()
    );
    assert_eq!(rig.click(rig.word("Refresh")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("Remove market cap filter")), None);
    rig.settle();
    assert!(
        rig.prefs
            .filters()
            .rule(rig.prefs.preset, Metric::MarketCap)
            .is_none()
    );
    assert_eq!(rig.click(rig.word("Refresh")), Some(Action::Run));
}

#[test]
fn extended_hours_and_ibkr_custom_scope_persist_across_frames_outside_daily_csv() {
    let mut rig = Rig::new(1500.0, 880.0);
    rig.settle();
    assert_eq!(rig.prefs.source, DataSource::Ibkr);
    assert!(rig.prefs.extended);
    assert!(!rig.prefs.custom);

    // Toggling Extended hours persists across subsequent frames.
    let extended_checkbox = |rig: &Rig| {
        rig.words
            .iter()
            .filter(|(word, _)| word == "Extended hours")
            .min_by(|a, b| a.1.y.total_cmp(&b.1.y))
            .expect("Extended hours checkbox")
            .1
    };
    assert_eq!(rig.click(extended_checkbox(&rig)), None);
    rig.settle();
    assert!(!rig.prefs.extended);

    assert_eq!(rig.click(extended_checkbox(&rig)), None);
    rig.settle();
    assert!(rig.prefs.extended);

    // Switching IBKR scope from US stocks to Custom persists across subsequent frames.
    assert_eq!(rig.click(rig.word("US stocks")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("Custom")), None);
    rig.settle();
    assert!(rig.prefs.custom);

    // Daily CSV mode temporarily masks custom/extended while drawing, then restores them.
    rig.prefs.custom = false;
    rig.prefs.extended = true;
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, rig.size)),
        time: Some(rig.now + 0.05),
        ..Default::default()
    };
    let mut out = rig.ctx.run_ui(raw, |ui| {
        rig.view.show(
            &mut page(ui),
            &mut rig.prefs,
            Input {
                daily: true,
                rows: &rig.rows,
                stamp: 1_797_987_600_000,
                ..Default::default()
            },
        );
    });
    out.textures_delta.clear();
    assert!(!rig.prefs.custom);
    assert!(rig.prefs.extended);

    // Opening a saved screen with extended hours while in daily CSV mode must keep it enabled.
    let before_toggle = Preferences {
        extended: true,
        ..rig.prefs.clone()
    };
    rig.prefs.extended = false;
    rig.view.screens.remember(
        &before_toggle,
        &rig.prefs,
        rig.view.section,
        rig.view.section,
        None,
        rig.view.sort,
    );
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, rig.size)),
        time: Some(rig.now + 0.1),
        events: hotkey(egui::Key::Z, primary()),
        ..Default::default()
    };
    let mut out = rig.ctx.run_ui(raw, |ui| {
        rig.view.show(
            &mut page(ui),
            &mut rig.prefs,
            Input {
                daily: true,
                rows: &rig.rows,
                stamp: 1_797_987_600_000,
                ..Default::default()
            },
        );
    });
    out.textures_delta.clear();
    assert!(
        rig.prefs.extended,
        "daily CSV mode clobbered extended=true restored by Undo"
    );
}

#[test]
fn screener_table_and_screen_library_persist_sort_direction_and_ma_distance_basis() {
    use crate::model::screener::{Column, Screen};

    let mut rig = Rig::new(1500.0, 880.0);
    for row in &mut rig.rows {
        row.data.price = 100.0;
        row.data.averages.close = 100.0;
        row.data.averages.levels = [None; 12];
        row.data.averages.levels[0] = Some(99.0);
        row.data.averages.levels[1] = Some(101.01);
    }
    rig.prefs.selected_mas = 0b11;
    rig.settle();
    assert_eq!(rig.click(rig.word("MA distance")), None);
    rig.settle();
    assert!(!rig.prefs.ma_dollars);
    assert!(rig.words.iter().any(|(w, _)| w == "50D"));

    // Clicking Δ USD switches both table ranking and persisted MA basis to dollars.
    assert_eq!(rig.click(rig.word("Δ USD")), None);
    rig.settle();
    assert!(rig.prefs.ma_dollars);
    assert_eq!(rig.prefs.sort_column, Some(Column::Dollars));
    assert_eq!(rig.prefs.sort_ascending, Some(true));
    assert!(rig.words.iter().any(|(w, _)| w == "20D"));

    // Clicking Δ USD again reverses sort direction while keeping dollar basis.
    assert_eq!(rig.click(rig.word("Δ USD")), None);
    rig.settle();
    assert!(rig.prefs.ma_dollars);
    assert_eq!(rig.prefs.sort_column, Some(Column::Dollars));
    assert_eq!(rig.prefs.sort_ascending, Some(false));

    let captured = Screen::capture(&rig.prefs, rig.view.section);
    assert_eq!(rig.click(rig.word("Δ %")), None);
    rig.settle();
    assert!(!rig.prefs.ma_dollars);
    assert_eq!(rig.prefs.sort_column, Some(Column::Percent));
    assert_eq!(rig.prefs.sort_ascending, Some(true));

    captured.apply(&mut rig.prefs);
    rig.view.section = captured.section;
    rig.settle();
    assert!(rig.prefs.ma_dollars);
    assert_eq!(rig.prefs.sort_column, Some(Column::Dollars));
    assert_eq!(rig.prefs.sort_ascending, Some(false));
    assert!(rig.words.iter().any(|(w, _)| w == "20D"));
}

#[test]
fn missing_sec_contact_shows_a_clickable_setup_button() {
    let mut rig = Rig::new(1400.0, 800.0);
    let mut action = None;
    let frame = |rig: &mut Rig, events: Vec<Event>| {
        let mut got = None;
        let mut output = rig.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, rig.size)),
                events,
                ..Default::default()
            },
            |ui| {
                got = rig.view.show(
                    &mut page(ui),
                    &mut rig.prefs,
                    Input {
                        problem: Some("Set an SEC contact."),
                        missing_sec_contact: true,
                        stamp: 1_797_987_600_000,
                        ..Default::default()
                    },
                );
            },
        );
        output.textures_delta.clear();
        rig.words = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => {
                    Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.0))
                }
                _ => None,
            })
            .collect();
        got
    };
    for _ in 0..4 {
        frame(&mut rig, vec![]);
    }
    let pos = rig.word("Set up SEC EDGAR");
    frame(&mut rig, vec![Event::PointerMoved(pos)]);
    frame(
        &mut rig,
        vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        }],
    );
    action = frame(
        &mut rig,
        vec![Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }],
    )
    .or(action);
    assert_eq!(action, Some(Action::SecSettings));
}

#[test]
fn selected_mas_editor_stages_choices_and_keeps_ranking_independent() {
    use local_charts_market_core::screener::{MaRequirement, Metric, ProximityUnit};
    let mut rig = Rig::new(1560., 870.);
    rig.prefs.selected_mas = 1 << 3;
    rig.prefs.ma_dollars = true;
    rig.settle();
    let original = rig.prefs.clone();
    assert_eq!(rig.click(rig.word("Add filter")), None);
    rig.settle();
    rig.frame(vec![Event::Text("moving averages".into())]);
    rig.settle();
    assert_eq!(rig.click(rig.word("Near selected MAs")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("1W")), None);
    assert_eq!(rig.prefs.filters(), original.filters());
    rig.settle();
    assert_eq!(rig.click(rig.word("Apply")), None);
    rig.settle();
    let saved = rig.prefs.filters().ma_selection().unwrap();
    assert_eq!(saved.mask, (1 << 3) | (15 << 4));
    assert_eq!(saved.requirement, MaRequirement::Any);
    assert_eq!(saved.proximity.unit, ProximityUnit::Dollars);
    assert_eq!(rig.prefs.selected_mas, original.selected_mas);
    assert_eq!(rig.click(rig.word("$0.25")), None);
    rig.settle();
    rig.frame(vec![Event::Text("$0.05".into())]);
    rig.frame(hotkey(egui::Key::Enter, egui::Modifiers::NONE));
    rig.settle();
    let filters = rig.prefs.filters();
    assert_eq!(filters.ma_selection(), Some(saved));
    assert_eq!(
        filters
            .rule(rig.prefs.preset, Metric::MaSelected)
            .unwrap()
            .value,
        0.05
    );
    rig.view.desk.open(&rig.prefs, Metric::MaSelected);
    rig.settle();
    assert_eq!(rig.click(rig.word("1M")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("Cancel")), None);
    assert_eq!(rig.prefs.filters(), filters);
    for (from, to, requirement) in [
        ("Any", "At least", MaRequirement::AtLeast(2)),
        ("At least", "All", MaRequirement::All),
    ] {
        rig.view.desk.open(&rig.prefs, Metric::MaSelected);
        rig.settle();
        assert_eq!(rig.click(rig.word(from)), None);
        rig.settle();
        assert_eq!(rig.click(rig.word(to)), None);
        rig.settle();
        assert_eq!(rig.click(rig.word("Apply")), None);
        rig.settle();
        assert_eq!(
            rig.prefs.filters().ma_selection().unwrap().requirement,
            requirement
        );
    }
    rig.view.desk.open(&rig.prefs, Metric::MaSelected);
    rig.settle();
    assert_eq!(rig.click(rig.word("Remove")), None);
    assert_eq!(rig.prefs.filters(), original.filters());
}

#[test]
fn selected_mas_saved_screen_gallery() {
    use crate::model::screener::Screen as Saved;
    use crate::ui::render_tests::{Clicker, gallery_dir};
    use local_charts_market_core::screener::{MaRequirement, MaSelection, Metric};
    let mut rig = Rig::new(1400., 780.);
    let p = rig.prefs.preset;
    let mut filters = rig.prefs.filters();
    let id = Metric::MaSelected;
    let group = MaSelection {
        mask: (1 << 0) | (1 << 2) | (1 << 3) | (1 << 6) | (1 << 9),
        requirement: MaRequirement::AtLeast(2),
        ..Default::default()
    };
    assert!(filters.set(p, id, Some(id.suggested(p))));
    assert!(filters.set_ma_selection(group));
    rig.prefs.set_filters(filters.clone());
    rig.prefs.sort_column = Some(table::Column::MatchingMas);
    rig.prefs.sort_ascending = Some(true);
    let captured = Saved::capture(&rig.prefs, table::Section::Averages);
    let raw = screens::export_json("At least two MAs", &captured).unwrap();
    rig.prefs.clear_rules();
    assert_eq!(rig.prefs.sort_column, None);
    assert_eq!(rig.prefs.sort_ascending, None);
    let (_, restored) = screens::parse_import_json(&raw).unwrap().pop().unwrap();
    assert_eq!(restored, captured);
    restored.apply(&mut rig.prefs);
    assert_eq!(rig.prefs.filters(), filters);
    assert_eq!(rig.prefs.sort_column, Some(table::Column::MatchingMas));
    assert_eq!(rig.prefs.sort_ascending, Some(true));
    if gallery_dir().is_none() {
        return;
    }
    let mut screen = Clicker::new(rig.size);
    screen.context().set_pixels_per_point(1.);
    egui_extras::install_image_loaders(&screen.context());
    rig.view.section = restored.section;
    rig.view.desk.browse = true;
    rig.view.desk.search = "moving averages".to_owned();
    rig.view.desk.open(&rig.prefs, id);
    for (i, row) in rig.rows.iter_mut().enumerate() {
        row.data.averages.levels[0] = Some(32.04);
        row.data.averages.levels[2] = Some(32.12);
        row.data.averages.levels[3] = Some(31.94);
        row.data.averages.levels[6] = Some(31.99 + i as f64 * 0.25);
    }
    let frame = |ui: &mut Ui, rig: &mut Rig| {
        rig.view.show(
            &mut page(ui),
            &mut rig.prefs,
            Input {
                rows: &rig.rows,
                checked: rig.rows.len(),
                total: rig.rows.len(),
                stamp: 1_765_393_200_000,
                ..Default::default()
            },
        );
    };
    let mut draw = |ui: &mut Ui| frame(ui, &mut rig);
    for _ in 0..6 {
        screen.frame(vec![], &mut draw);
    }
    screen.save("screen-ma-selection", &mut draw);
    screen.click_text("At least", &mut draw);
    screen.save("screen-ma-menu", &mut draw);
    screen.click_text("Any", &mut draw);
    screen.click_text("Cancel", &mut draw);
    rig.view.desk.browse = false;
    let mut draw = |ui: &mut Ui| frame(ui, &mut rig);
    for _ in 0..4 {
        screen.frame(vec![], &mut draw);
    }
    screen.save("screen-ma-matches", &mut draw);
}

#[test]
fn a_pinned_screen_opens_locally_and_heatmap_follows_filter_selection_and_order() {
    use crate::model::screener::{PinnedScreen, Screen};
    use egui::{Key, Modifiers as M};
    let mut rig = Rig::new(1420., 860.);
    let mut saved = Screen::capture(&rig.prefs, table::Section::Overview);
    saved.heatmap.visible = true;
    let name = "Opening range";
    std::sync::Arc::make_mut(&mut rig.prefs.saved).insert(name.to_string(), saved);
    rig.prefs
        .toggle_screen_pin(PinnedScreen::Saved(name.to_string()));
    rig.settle();
    let before = rig.prefs.clone();
    assert_eq!(rig.click(rig.word(name)), None);
    rig.settle();
    assert!(rig.prefs.heatmap.visible);
    assert!(rig.prefs.same_request(&before));
    assert_eq!(rig.view.current_screen_name(), Some(name));
    rig.frame(hotkey(Key::A, primary()));
    let selection = rig.frame(hotkey(Key::Enter, M::ALT));
    assert!(matches!(&selection,Some(Action::Flag(ids)) if ids.len()==2));
    rig.click(rig.word("Table"));
    rig.settle();
    assert!(!rig.prefs.heatmap.visible);
    assert_eq!(rig.frame(hotkey(Key::Enter, M::ALT)), selection);
    rig.click(rig.word("Heatmap"));
    // Distinguish the text in the search box from the ticker on the tile.
    rig.view.query = "BC".into();
    rig.settle();
    assert!(!rig.words.iter().any(|(s, _)| s == "XYZ"));
    rig.frame(hotkey(Key::ArrowDown, M::NONE));
    assert_eq!(
        rig.frame(hotkey(Key::Enter, M::NONE)),
        Some(Action::Chart("ABC".into()))
    );
    assert_eq!(
        rig.click(rig.word("ABC")),
        Some(Action::Chart("ABC".into()))
    );
    assert!(rig.prefs.same_request(&before));
}

#[test]
fn screener_heatmap_gallery() {
    use crate::model::screener::{PinnedScreen, Screen, TileSize};
    use crate::ui::render_tests::{Clicker, gallery_dir};
    if gallery_dir().is_none() {
        return;
    }
    let mut rig = Rig::new(1450., 846.);
    let seed = rig.rows[0].clone();
    rig.rows = [
        "AAA", "BRT", "DEL", "FDH", "GLN", "HFX", "VXL", "KLP", "MJN", "NVR", "PNN", "RAD", "SYC",
        "TUV", "VLT", "XTA", "ABC", "ZED", "LRS", "EDN", "CSM", "GDN", "NTQ", "TME",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, ticker)| {
        let mut row = seed.clone();
        row.stock.ticker = ticker.to_owned();
        row.stock.name = format!("{ticker} Inc.");
        row.stock.cap = Cap::Millions(350. + (i * i % 59) as f64 * 80.);
        row.data.change = (i != 9).then_some(((i * 7 % 25) as f64 - 10.) * 0.32);
        row.data.volume = 125000. + ((i * 23) % 29) as f64 * 157000.;
        row.data.price = 11.2 + i as f64 * 4.99;
        row.data.gain = Some(220. - i as f64 * 4.9);
        row
    })
    .collect();
    rig.prefs.heatmap.visible = true;
    rig.prefs.heatmap.size = TileSize::Volume;
    let saved = Screen::capture(&rig.prefs, table::Section::Overview);
    let name = "Opening range";
    std::sync::Arc::make_mut(&mut rig.prefs.saved).insert(name.to_string(), saved);
    for preset in [Preset::Breakout, Preset::ThreeMonths, Preset::SixMonths] {
        rig.prefs.toggle_screen_pin(PinnedScreen::Preset(preset));
    }
    rig.prefs
        .toggle_screen_pin(PinnedScreen::Saved(name.to_owned()));
    let mut screen = Clicker::new(rig.size);
    screen.context().set_pixels_per_point(1.);
    egui_extras::install_image_loaders(&screen.context());
    let mut draw = |ui: &mut Ui| {
        rig.view.show(
            &mut page(ui),
            &mut rig.prefs,
            Input {
                rows: &rig.rows,
                checked: rig.rows.len(),
                total: rig.rows.len(),
                stamp: 1_765_393_200_000,
                ..Default::default()
            },
        );
    };
    for _ in 0..6 {
        screen.frame(vec![], &mut draw);
    }
    screen.save("screener-heatmap", &mut draw);
    screen.click_text("Volume", &mut draw);
    screen.save("screener-map-options", &mut draw);
    screen.frame(hotkey(egui::Key::Escape, egui::Modifiers::NONE), &mut draw);
    screen.frame(vec![], &mut draw);
    screen.click_text("Table", &mut draw);
    screen.frame(hotkey(egui::Key::C, egui::Modifiers::SHIFT), &mut draw);
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.frame(vec![Event::Text("200".into())], &mut draw);
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.save("screener-column-search", &mut draw);
}

#[test]
fn candlestick_examples_follow_the_draft_until_apply() {
    use crate::ui::render_tests::{Clicker, gallery_dir};
    use local_charts_market_core::screener::{Interval, Metric, PATTERNS, Rule};
    let mut rig = Rig::new(1320., 780.);
    let preset = rig.prefs.preset;
    let id = Metric::Candle;
    let mut original = rig.prefs.filters();
    let hammer = PATTERNS.iter().position(|&name| name == "Hammer").unwrap();
    let weekly = Rule {
        period: hammer as u16,
        interval: Interval::Week,
        ..id.suggested(preset)
    };
    assert!(original.set(preset, id, Some(weekly)));
    rig.prefs.set_filters(original.clone());
    rig.settle();
    rig.view.desk.open(&rig.prefs, id);
    rig.settle();
    rig.word("5 × 1W");
    assert_eq!(rig.click(rig.word("Hammer")), None);
    rig.settle();
    assert_eq!(rig.click(rig.word("Doji")), None);
    rig.settle();
    rig.word("1 × 1W");
    assert_eq!(rig.prefs.filters(), original);
    assert_eq!(rig.click(rig.word("Apply")), None);
    let saved = rig.prefs.filters().rule(preset, id).unwrap();
    assert_eq!(PATTERNS[usize::from(saved.period)], "Doji");
    assert_eq!(saved.interval, Interval::Week);

    if gallery_dir().is_none() {
        return;
    }
    rig.prefs.set_filters(original);
    rig.view.desk.open(&rig.prefs, id);
    let mut screen = Clicker::new(rig.size);
    screen.context().set_pixels_per_point(1.);
    egui_extras::install_image_loaders(&screen.context());
    let mut draw = |ui: &mut Ui| {
        rig.view
            .show(&mut page(ui), &mut rig.prefs, Input::default());
    };
    for _ in 0..5 {
        screen.frame(vec![], &mut draw);
    }
    screen.save("screen-candle-example", &mut draw);
    screen.click_text("Hammer", &mut draw);
    screen.frame(vec![Event::PointerGone], &mut draw);
    screen.save("screen-candle-picker", &mut draw);
}

#[test]
fn lane_d2_daily_preview_sorts_by_the_fallback_when_prechange_is_an_added_column() {
    use crate::model::screener::{Column, Screen, Section};
    let mut rig = Rig::new(1500., 880.);
    let mut screen = Screen::capture(&rig.prefs, Section::Overview);
    screen.extended = true;
    screen.columns.push(Column::PreChange);
    screen.sort_column = Some(Column::PreChange);
    screen.sort_ascending = Some(true);
    rig.view
        .open_imported_screen(&mut rig.prefs, "Early", &screen);
    rig.rows[0].data.gain = Some(20.);
    rig.rows[1].data.gain = Some(5.);
    rig.settle();
    rig.daily = true;
    rig.settle();
    assert_eq!(rig.prefs.sort_column, Some(Column::PreChange));
    let shown = rig.view.shown_sort(&rig.prefs);
    let ranked = rig.view.ranked.daily(&rig.rows, "", &shown, 1);
    assert_eq!(
        ranked[0].stock.ticker, "XYZ",
        "the daily table shows Gain descending but ranks by the hidden Pre % column"
    );
}

#[test]
fn lane_d_g10_a_daily_preview_leaves_the_live_screen_and_its_redo_intact() {
    use crate::model::screener::{Column, Screen, Section};

    let mut rig = Rig::new(1500., 880.);
    let mut hours = Screen::capture(&rig.prefs, Section::Hours);
    hours.extended = true;
    hours.sort_column = Some(Column::PreChange);
    hours.sort_ascending = Some(true);
    rig.view
        .open_imported_screen(&mut rig.prefs, "Early", &hours);
    rig.settle();
    let mut reversed = hours.clone();
    reversed.sort_ascending = Some(false);
    rig.view
        .open_imported_screen(&mut rig.prefs, "Late", &reversed);
    rig.settle();
    rig.frame(hotkey(egui::Key::Z, primary()));
    rig.settle();
    let current = |r: &Rig| (r.view.section, r.prefs.sort_column, r.prefs.sort_ascending);
    let early = (Section::Hours, Some(Column::PreChange), Some(true));
    let late = (Section::Hours, Some(Column::PreChange), Some(false));
    assert_eq!(current(&rig), early, "Undo restored the original live view");

    // Viewing a daily history without editing it should not be a history step.
    rig.daily = true;
    rig.settle();
    rig.daily = false;
    rig.view.unload();
    rig.settle();
    let restored = current(&rig);
    rig.frame(hotkey(egui::Key::Z, primary() | egui::Modifiers::SHIFT));
    rig.settle();
    assert_eq!((restored, current(&rig)), (early, late));
}

#[test]
fn daily_mode_does_not_overwrite_prefs_sort_with_stale_section_sort() {
    use crate::model::screener::{Column, Screen, Section};

    let mut rig = Rig::new(1500., 880.);
    let mut hours = Screen::capture(&rig.prefs, Section::Hours);
    hours.extended = true;
    hours.sort_column = Some(Column::PreChange);
    hours.sort_ascending = Some(true);
    rig.view
        .open_imported_screen(&mut rig.prefs, "Hours", &hours);
    rig.settle();

    // Enter daily mode and switch sections via Undo/load while prefs.sort_column stays unchanged.
    rig.daily = true;
    rig.settle();
    let mut overview = rig.prefs.clone();
    overview.sort_column = Some(Column::Gain);
    overview.sort_ascending = Some(false);
    rig.view.section = Section::Overview;
    rig.prefs.sort_column = Some(Column::Price);
    rig.prefs.sort_ascending = Some(true);
    rig.view.section = Section::Hours;
    // Trigger section != before_section during a daily frame without touching sort_column.
    rig.prefs.extended = false;
    rig.settle();
    assert_eq!(rig.prefs.sort_column, Some(Column::Price));
    assert_eq!(rig.prefs.sort_ascending, Some(true));
}
