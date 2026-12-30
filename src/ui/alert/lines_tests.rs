use super::*;
use crate::model::ChartCanvas;
use eframe::egui::Key;

fn line(above: bool) -> AlertLine {
    AlertLine {
        id: 1,
        price: 110.0,
        paused: false,
        way: if above { Way::Up } else { Way::Down },
        percent: false,
        editable: true,
    }
}

fn at(id: AlertId, price: f64) -> AlertLine {
    AlertLine {
        id,
        price,
        ..line(true)
    }
}

/// 80 at the bottom of a 400pt plot, 120 at the top: 10pt a unit.
fn scale() -> PriceScale {
    PriceScale::linear(80.0, 120.0, 0.0, 400.0)
}

fn plot() -> Rect {
    Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0))
}

#[test]
fn the_pill_says_what_the_alert_waits_for_and_whether_it_is_paused() {
    let says = |way, percent, paused| {
        let line = AlertLine {
            price: 48_784.82,
            way,
            percent,
            paused,
            ..line(true)
        };
        let format = PriceFormat {
            decimals: Some(2),
            ..PriceFormat::default()
        };
        caption(&line, "BTCUSD", format)
    };
    assert_eq!(says(Way::Both, false, false), "BTCUSD Crossing 48,784.82");
    assert_eq!(says(Way::Up, false, false), "BTCUSD Crossing up 48,784.82");
    assert_eq!(
        says(Way::Down, false, true),
        "BTCUSD Crossing down 48,784.82 · paused"
    );
    assert_eq!(says(Way::Up, true, false), "BTCUSD Rising to 48,784.82");
    assert_eq!(says(Way::Down, true, false), "BTCUSD Falling to 48,784.82");
}

#[test]
fn a_drop_lands_on_the_price_under_the_tag_on_the_tick() {
    let market = Market {
        last: Some(100.0),
        tick: 0.5,
        ..Market::default()
    };
    // 100pt from the top is 110 (120 - 100/10).
    let up = landed(&line(false), &scale(), plot(), 100.0, market).unwrap();
    assert_eq!(up.price, 110.0);
    assert_eq!(up.way, Way::Up, "above the market it waits for a rise");
    // 37pt down is 116.3, which the 0.5 tick takes to 116.5.
    let near = landed(&line(false), &scale(), plot(), 37.0, market).unwrap();
    assert_eq!(near.price, 116.5);
}

#[test]
fn dragging_across_the_market_turns_the_alert_around() {
    let market = Market {
        last: Some(100.0),
        tick: 0.01,
        ..Market::default()
    };
    // 300pt from the top is 90.
    let below = landed(&line(true), &scale(), plot(), 300.0, market).unwrap();
    assert_eq!(below.price, 90.0);
    assert_eq!(below.way, Way::Down);
    // Nothing known of the market: the side it had stays.
    let unknown = Market {
        last: None,
        tick: 0.01,
        ..Market::default()
    };
    assert_eq!(
        landed(&line(true), &scale(), plot(), 300.0, unknown)
            .unwrap()
            .way,
        Way::Up
    );
    // An alert that watches both ways does so wherever it is dropped.
    let both = AlertLine {
        way: Way::Both,
        ..line(true)
    };
    assert_eq!(
        landed(&both, &scale(), plot(), 300.0, market).unwrap().way,
        Way::Both
    );
}

#[test]
fn a_tag_dragged_past_the_plot_stays_on_it() {
    let market = Market {
        last: Some(100.0),
        tick: 0.01,
        ..Market::default()
    };
    let top = landed(&line(true), &scale(), plot(), -500.0, market).unwrap();
    // The tag's centre stops half a tag (11pt) below the top: 120 - 11/10.
    assert_eq!(top.price, 118.9);
    assert_eq!(clamped_y(plot(), 900.0), 400.0 - HEIGHT / 2.0);
}

#[test]
fn a_level_that_is_not_a_price_is_refused() {
    let flat = PriceScale::linear(0.0, 4.0, 0.0, 400.0);
    let market = Market {
        last: Some(2.0),
        tick: 1.0,
        ..Market::default()
    };
    // The bottom of this scale rounds to 0 on a whole-number tick.
    assert!(landed(&line(true), &flat, plot(), 400.0, market).is_none());
}

#[test]
fn a_drop_lands_on_a_price_the_chart_can_write() {
    // The paper tick of a crypto market is a hundred-millionth, finer than any label.
    let market = Market {
        last: Some(118_000.0),
        tick: 0.000_000_01,
        ..Market::default()
    };
    let btc = PriceScale::linear(117_000.0, 119_000.0, 0.0, 400.0);
    // 123.456pt from the top is 118,382.72 on this scale: two places, not the pointer's eight.
    let level = landed(&line(true), &btc, plot(), 123.456, market)
        .unwrap()
        .price;
    assert_eq!(level, 118_382.72);
    // A pinned precision rules: whole numbers only.
    let whole = Market {
        format: PriceFormat {
            decimals: Some(0),
            ..PriceFormat::default()
        },
        ..market
    };
    assert_eq!(
        landed(&line(true), &btc, plot(), 123.456, whole)
            .unwrap()
            .price,
        118_383.0
    );
}

#[test]
fn a_token_priced_in_millionths_can_still_be_dragged() {
    let market = Market {
        last: Some(0.000_015),
        tick: 0.000_000_01,
        ..Market::default()
    };
    let token = PriceScale::linear(0.000_01, 0.000_02, 0.0, 400.0);
    let level = landed(&line(true), &token, plot(), 200.0, market)
        .unwrap()
        .price;
    assert!((level - 0.000_015).abs() < 1e-8, "{level}");
}

#[test]
fn every_triangle_has_a_square_of_its_own_and_near_ones_share_theirs() {
    let axis = PriceAxis::new(plot(), window());
    let squares = hits(&[100.0, 100.0, 104.0, 118.0, 300.0], axis, window());
    for pair in squares.windows(2) {
        assert!(pair[0].bottom() <= pair[1].top() + 1e-3, "{squares:?}");
    }
    assert!(squares.iter().all(|square| square.height() >= 5.0));
    assert_eq!(squares[4].size(), Vec2::splat(HIT));
    assert!(squares.iter().all(|square| square.left() == plot().right()));
    assert_eq!(
        clusters(&[100.0, 100.0, 104.0, 118.0, 300.0]),
        [0..3, 3..4, 4..5]
    );
}

#[test]
fn pills_stand_at_their_level_and_part_only_where_they_would_overlap() {
    assert_eq!(stacked(&[100.0, 200.0], 0.0, 400.0), [100.0, 200.0]);
    let pair = stacked(&[100.0, 100.0], 0.0, 400.0);
    assert_eq!(pair, [100.0 - STEP / 2.0, 100.0 + STEP / 2.0]);
    let low = stacked(&[398.0, 399.0, 400.0], 0.0, 400.0);
    assert_eq!(low[2], 400.0 - HEIGHT / 2.0);
    assert!(low[1] - low[0] >= STEP - 1e-3);
    // More than the plot can hold: they overlap, and stay on it in order.
    let many = stacked(&[50.0; 40], 0.0, 100.0);
    assert!(many.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(many[0] >= HEIGHT / 2.0 && many[39] <= 100.0 - HEIGHT / 2.0 + 1e-3);
}

// MARK: Driven with a pointer

/// The plot and its axis.
fn window() -> Rect {
    Rect::from_min_size(Pos2::ZERO, Vec2::new(660.0, 400.0))
}

/// Runs `show` over a headless context one frame at a time, doing with what it reports what the
/// card does.
struct Pointer {
    ctx: egui::Context,
    time: f64,
    lines: Vec<AlertLine>,
    pinned: HashSet<AlertId>,
    all: Shown,
    cursor: CursorIcon,
    texts: Vec<(Pos2, String)>,
}

impl Pointer {
    fn new(lines: Vec<AlertLine>) -> Self {
        Self {
            ctx: egui::Context::default(),
            time: 0.0,
            lines,
            pinned: HashSet::new(),
            all: Shown::default(),
            cursor: CursorIcon::Default,
            texts: Vec::new(),
        }
    }

    /// Over the triangle at `y`.
    fn mark(y: f32) -> Pos2 {
        Pos2::new(plot().right() + 5.0, y)
    }

    /// Over the words and the bin of the pill at `y`.
    fn words(y: f32) -> Pos2 {
        Pos2::new(plot().right() - LEAD - BIN_WIDTH - 20.0, y)
    }

    fn bin(y: f32) -> Pos2 {
        Pos2::new(plot().right() - LEAD - BIN_WIDTH / 2.0, y)
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let style = CanvasStyle::resolve(&ChartCanvas::default());
        let scale = scale();
        let mut shown = Shown::default();
        let mut output = self.ctx.run_ui(raw, |ui| {
            let chart = Chart {
                id: 1,
                plot: plot(),
                rect: window(),
                scale: &scale,
                style: &style,
                symbol: "BTCUSD",
                format: PriceFormat::AUTO,
                market: Market {
                    last: Some(100.0),
                    tick: 0.01,
                    ..Market::default()
                },
                lines: &self.lines,
                open: &self.pinned,
            };
            paint_marks(ui.painter(), &chart);
            shown = show(ui, &chart);
        });
        output.textures_delta.clear();
        self.cursor = output.platform_output.cursor_icon;
        self.texts.clear();
        for clipped in &output.shapes {
            if let Shape::Text(text) = &clipped.shape {
                self.texts.push((text.pos, text.galley.text().to_owned()));
            }
        }
        for id in &shown.toggled {
            if !self.pinned.remove(id) {
                self.pinned.insert(*id);
            }
        }
        self.all.menu = self.all.menu.or(shown.menu);
        self.all.moves.extend(shown.moves);
        self.all.toggled.extend(shown.toggled);
        self.all.deleted.extend(shown.deleted);
        self.all.edited = self.all.edited.or(shown.edited);
        self.all.has_pointer = shown.has_pointer;
    }

    fn to(&mut self, at: Pos2) {
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.frame(Vec::new());
    }

    fn button(&mut self, at: Pos2, button: egui::PointerButton, pressed: bool) {
        self.frame(vec![egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }]);
    }

    fn click(&mut self, at: Pos2, button: egui::PointerButton) {
        self.to(at);
        self.button(at, button, true);
        self.button(at, button, false);
        self.frame(Vec::new());
    }

    /// Presses at `from` and moves to `to` in a few steps, as a hand would.
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.to(from);
        self.button(from, egui::PointerButton::Primary, true);
        for step in 1..=4 {
            self.frame(vec![egui::Event::PointerMoved(
                from + (to - from) * step as f32 / 4.0,
            )]);
        }
    }

    fn release(&mut self, at: Pos2) {
        self.button(at, egui::PointerButton::Primary, false);
        self.frame(Vec::new());
    }

    fn wait(&mut self, seconds: f64) {
        self.time += seconds;
        self.frame(Vec::new());
    }

    fn pills(&self) -> Vec<&str> {
        self.texts
            .iter()
            .map(|(_, text)| text.as_str())
            .filter(|text| text.starts_with("BTCUSD"))
            .collect()
    }
}

const PRIMARY: egui::PointerButton = egui::PointerButton::Primary;

#[test]
fn an_alert_opens_under_the_pointer_and_closes_a_moment_after_it_left() {
    let mut pointer = Pointer::new(vec![line(true)]);
    pointer.to(Pos2::new(300.0, 100.0));
    assert!(pointer.texts.is_empty(), "at rest there are no words");
    pointer.to(Pointer::mark(100.0));
    assert_eq!(pointer.pills(), ["BTCUSD Crossing up 110.00"]);
    assert!(
        pointer
            .texts
            .iter()
            .any(|(at, text)| text == "110.00" && at.x > 600.0)
    );
    // It stays for as long as the pointer does.
    for _ in 0..30 {
        pointer.frame(Vec::new());
        assert_eq!(pointer.pills().len(), 1);
    }
    pointer.frame(vec![egui::Event::PointerMoved(Pos2::new(300.0, 300.0))]);
    assert_eq!(pointer.pills().len(), 1, "a moment to come back");
    pointer.wait(LINGER_SECONDS);
    assert!(pointer.pills().is_empty());
    assert!(pointer.all.toggled.is_empty());
}

#[test]
fn the_pointer_can_travel_from_the_triangle_to_the_bin_as_slowly_as_it_likes() {
    let mut pointer = Pointer::new(vec![line(true)]);
    pointer.to(Pointer::mark(100.0));
    let (from, to) = (Pointer::mark(100.0), Pointer::bin(103.0));
    for step in 0..=20 {
        pointer.to(from + (to - from) * step as f32 / 20.0);
        assert_eq!(pointer.pills().len(), 1, "step {step}");
        pointer.wait(0.2);
    }
    assert!(pointer.all.has_pointer);
    pointer.click(Pointer::bin(100.0), PRIMARY);
    assert_eq!(pointer.all.deleted, [1]);
    assert!(pointer.all.edited.is_none() && pointer.all.toggled.is_empty());
}

#[test]
fn a_click_on_the_triangle_or_the_label_pins_it_open_and_another_lets_it_go() {
    let mut pointer = Pointer::new(vec![line(true)]);
    pointer.click(Pointer::mark(100.0), PRIMARY);
    assert_eq!(pointer.all.toggled, [1]);
    pointer.to(Pos2::new(300.0, 300.0));
    pointer.wait(5.0);
    assert_eq!(pointer.pills().len(), 1, "pinned");
    pointer.click(Pos2::new(plot().right() + 40.0, 100.0), PRIMARY);
    assert_eq!(pointer.all.toggled, [1, 1]);
    pointer.to(Pos2::new(300.0, 300.0));
    pointer.wait(5.0);
    assert!(pointer.pills().is_empty());
    assert!(pointer.all.moves.is_empty() && pointer.all.edited.is_none());
}

#[test]
fn a_double_click_on_the_triangle_the_label_or_the_words_asks_for_the_editor_and_pins_nothing() {
    for at in [
        Pointer::mark(100.0),
        Pos2::new(plot().right() + 40.0, 100.0),
        Pointer::words(100.0),
    ] {
        let mut pointer = Pointer::new(vec![line(true)]);
        pointer.to(Pointer::mark(100.0));
        pointer.click(at, PRIMARY);
        pointer.button(at, PRIMARY, true);
        pointer.button(at, PRIMARY, false);
        pointer.frame(Vec::new());
        assert_eq!(pointer.all.edited, Some(1), "{at:?}");
        assert!(pointer.pinned.is_empty(), "{at:?}");
        assert!(pointer.all.moves.is_empty() && pointer.all.deleted.is_empty());
    }
}

#[test]
fn a_click_on_the_words_asks_for_the_editor_and_a_drag_of_them_does_not() {
    let mut pointer = Pointer::new(vec![line(true)]);
    pointer.to(Pointer::mark(100.0));
    pointer.click(Pointer::words(100.0), PRIMARY);
    assert_eq!(pointer.all.edited, Some(1));
    assert!(pointer.all.toggled.is_empty() && pointer.all.deleted.is_empty());

    let mut pointer = Pointer::new(vec![line(true)]);
    pointer.to(Pointer::mark(100.0));
    pointer.drag(Pointer::words(100.0), Pointer::words(160.0));
    pointer.release(Pointer::words(160.0));
    assert_eq!(
        pointer.all.moves,
        [AlertMove {
            id: 1,
            price: 104.0
        }]
    );
    assert!(pointer.all.edited.is_none(), "a drag is not a click");
}

#[test]
fn the_menu_opens_on_the_triangle_the_label_and_the_pill() {
    for at in [
        Pointer::mark(100.0),
        Pos2::new(plot().right() + 40.0, 100.0),
        Pointer::words(100.0),
    ] {
        let mut pointer = Pointer::new(vec![line(true)]);
        pointer.to(Pointer::mark(100.0));
        pointer.click(at, egui::PointerButton::Secondary);
        assert_eq!(pointer.all.menu.map(|menu| menu.id), Some(1), "{at}");
        assert!(pointer.all.toggled.is_empty() && pointer.all.edited.is_none());
    }
}

#[test]
fn a_drag_moves_the_level_and_holds_it_there_until_the_list_has_it() {
    let mut pointer = Pointer::new(vec![line(false)]);
    // Taken a little above its level: it keeps that distance.
    pointer.drag(Pointer::mark(97.0), Pointer::mark(157.0));
    pointer.frame(Vec::new());
    assert_eq!(pointer.cursor, CursorIcon::ResizeVertical);
    assert!(pointer.all.moves.is_empty());
    assert_eq!(pointer.pills(), ["BTCUSD Crossing up 104.00"]);
    pointer.release(Pointer::mark(157.0));
    assert_eq!(
        pointer.all.moves,
        [AlertMove {
            id: 1,
            price: 104.0
        }]
    );
    assert!(pointer.all.toggled.is_empty(), "a drag is not a click");
    // Held at 104 (y = 160) while the save travels, not snapped back to 110.
    pointer.to(Pointer::mark(160.0));
    assert_eq!(pointer.pills(), ["BTCUSD Crossing up 104.00"]);
    pointer.lines[0].price = 104.0;
    pointer.frame(Vec::new());
    assert!(
        pointer
            .ctx
            .data(|data| data.get_temp::<Hold>(hold_key(1)))
            .is_none()
    );
}

#[test]
fn a_tag_let_go_where_it_started_saves_nothing() {
    let mut pointer = Pointer::new(vec![line(false)]);
    pointer.drag(Pointer::mark(100.0), Pointer::mark(160.0));
    pointer.to(Pointer::mark(100.0));
    pointer.release(Pointer::mark(100.0));
    assert!(pointer.all.moves.is_empty());
}

#[test]
fn escape_mid_drag_puts_the_tag_back_and_saves_nothing() {
    for modifiers in [egui::Modifiers::NONE, egui::Modifiers::COMMAND] {
        let mut pointer = Pointer::new(vec![line(false)]);
        pointer.drag(Pointer::mark(100.0), Pointer::mark(160.0));
        // egui ends the drag on any Esc and reports it as a stop; that is not a drop.
        pointer.frame(vec![egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        assert!(
            !pointer.ctx.input(|input| input.key_pressed(Key::Escape)),
            "spent on the drag: nothing else answers it"
        );
        pointer.release(Pointer::mark(200.0));
        assert!(pointer.all.moves.is_empty());
        // The next drag works again.
        pointer.drag(Pointer::mark(100.0), Pointer::mark(160.0));
        pointer.release(Pointer::mark(160.0));
        assert_eq!(pointer.all.moves.len(), 1);
    }
}

#[test]
fn an_alert_that_cannot_move_still_opens_and_answers_clicks() {
    let mut pointer = Pointer::new(vec![AlertLine {
        editable: false,
        ..line(false)
    }]);
    pointer.drag(Pointer::mark(100.0), Pointer::mark(160.0));
    pointer.release(Pointer::mark(160.0));
    assert!(pointer.all.moves.is_empty());
    pointer.click(Pointer::mark(100.0), PRIMARY);
    assert_eq!(pointer.all.toggled, [1]);
}

#[test]
fn two_alerts_on_one_level_open_together_and_each_can_be_reached() {
    let mut pointer = Pointer::new(vec![at(1, 110.0), at(2, 110.1)]);
    pointer.to(Pointer::mark(100.0));
    let mut heights: Vec<(f32, String)> = pointer
        .texts
        .iter()
        .filter(|(_, text)| text.starts_with("BTCUSD"))
        .map(|(at, text)| (at.y, text.clone()))
        .collect();
    heights.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(heights.len(), 2);
    assert!(heights[0].1.ends_with("110.10"), "the higher price on top");
    assert!(heights[1].0 - heights[0].0 >= HEIGHT);
    // The bin of each deletes that one, the pointer passing from one to the other.
    let middle = 99.5;
    pointer.click(Pointer::bin(middle - STEP / 2.0), PRIMARY);
    pointer.click(Pointer::bin(middle + STEP / 2.0), PRIMARY);
    assert_eq!(pointer.all.deleted, [2, 1]);
    // And the triangles answer apart: the upper half is the higher one's.
    let mut pointer = Pointer::new(vec![at(1, 110.0), at(2, 110.1)]);
    pointer.click(Pointer::mark(95.0), PRIMARY);
    pointer.click(Pointer::mark(104.0), PRIMARY);
    assert_eq!(pointer.all.toggled, [2, 1]);
}

#[test]
fn a_press_that_began_elsewhere_opens_nothing_on_its_way() {
    let mut pointer = Pointer::new(vec![line(true)]);
    pointer.drag(Pos2::new(300.0, 200.0), Pointer::mark(100.0));
    assert!(pointer.pills().is_empty());
}

#[test]
fn an_alert_off_the_scale_shows_and_answers_nothing() {
    let mut pointer = Pointer::new(vec![at(1, 130.0), at(2, 70.0)]);
    pointer.pinned = HashSet::from([1, 2]);
    for y in [0.0, 5.0, 395.0, 399.0] {
        pointer.click(Pointer::mark(y), PRIMARY);
        assert!(pointer.texts.is_empty());
    }
    assert!(pointer.all.toggled.is_empty());
}

#[test]
fn the_keyboard_reaches_an_alert_and_pins_it() {
    let mut pointer = Pointer::new(vec![line(true)]);
    let press = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    pointer.frame(Vec::new());
    pointer.frame(vec![press(Key::Tab)]);
    pointer.frame(Vec::new());
    assert_eq!(pointer.pills().len(), 1, "open while it has the focus");
    pointer.frame(vec![press(Key::Enter)]);
    assert_eq!(pointer.all.toggled, [1]);
}
