use super::*;
mod gestures;
mod grid;
mod rows;
use gestures::{Gesture, Hit};
use grid::Grid;
pub(super) use grid::{shown_columns, timed};
use rows::{PaintRow, Rows};

const HEIGHT: f32 = 26.;

#[derive(Default)]
pub(super) struct Table {
    cached: Vec<PaintRow>,
    painted: Option<Painted>,
    gesture: Gesture,
    wheel: f32,
    key: Option<(u64, u32, u32, Sides)>,
}

// A press refers to what was on the screen before processing this
// frame's ticks, even when movement, down and up arrive in one frame.
struct Painted {
    grid: Grid,
    sides: Sides,
    builder: bool,
    marker: Option<Rect>,
}

impl Painted {
    fn hit(&self, rows: &[PaintRow], p: egui::Pos2) -> Option<Hit> {
        let offset = p.y - self.grid.strike.bottom();
        if offset < 0. || self.marker.is_some_and(|r| r.contains(p)) {
            return None;
        }
        let row = rows.get((offset / HEIGHT) as usize)?;
        let strike = self.grid.strike;
        if strike.x_range().contains(p.x) {
            let side = if self.sides == Sides::Calls
                || self.sides == Sides::Both && p.x < strike.center().x
            {
                Right::Call
            } else {
                Right::Put
            };
            row.hit(side, None)
        } else {
            let (side, col, _) = self
                .grid
                .columns
                .iter()
                .find(|(_, _, r)| r.x_range().contains(p.x))?;
            row.hit(*side, Some(*col))
        }
    }
}

impl Table {
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        mut area: Rect,
        sel: &mut Selection,
        sides: Sides,
        s: &Snapshot,
        actions: &mut Vec<Action>,
    ) -> Range<usize> {
        let wings = (sides == Sides::Both && area.height() >= 176.).then(|| take(&mut area, 20.));
        let header = take(&mut area, 24.);
        let h = HEIGHT;
        let key = (
            crate::i18n::revision(),
            ui.ctx().pixels_per_point().to_bits(),
            area.width().to_bits(),
            sides,
        );
        if self.key != Some(key) {
            self.cached.clear();
            self.key = Some(key);
        }
        let chain = sel.expiry.as_ref().and_then(|e| s.chain(e));
        let Some(chain) = chain.filter(|c| !c.rows.is_empty()) else {
            self.cached.clear();
            self.gesture = Gesture::default();
            if s.state == State::Loading
                || sel.expiry.is_some() && chain.is_none() && !matches!(s.state, State::Lost(_))
            {
                kit::loading::message(ui, area, tr!("Loading…"));
            } else {
                label(
                    ui,
                    area,
                    tr!("No listed options"),
                    Align::Center,
                    size::BODY,
                    theme::text_secondary(),
                );
            }
            return 0..0;
        };
        let id = ui.scope_id().with("chain-table");
        let response = ui.interact(area, id, Sense::click());
        let range = self.navigate(ui, &response, &mut area, sel, s, chain);
        if range.is_empty() {
            self.cached.clear();
            self.gesture = Gesture::default();
            return range;
        }
        let active = !sel.paused && !matches!(s.state, State::Asleep | State::Lost(_));
        let timed = timed(s);
        let shown = shown_columns(sel, sides, header.width(), timed);
        let grid = Grid::new(
            Rect::from_min_max(header.min, pos2(area.right(), header.bottom())),
            sides,
            shown,
            timed,
        );
        grid.header(ui, header, wings);
        let pointer = response.hover_pos();
        let press = ui.input(|i| {
            i.events.iter().find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => Some(*pos),
                _ => None,
            })
        });
        let prior = press.and_then(|origin| {
            self.painted
                .as_ref()
                .filter(|last| last.builder == sel.builder)
                .and_then(|last| last.hit(&self.cached, origin))
        });
        self.cached.resize_with(range.len(), PaintRow::default);
        let mut spot_marker = None;
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(area));
        if matches!(s.state, State::Asleep | State::Lost(_)) {
            body.multiply_opacity(if s.state == State::Asleep { 0.72 } else { 0.65 });
        }

        let rows = Rows {
            ui: &body,
            snapshot: s,
            selection: sel,
            grid: &grid,
            sides,
            active,
            at_ms: chain.at_ms,
        };
        for (i, (row, cache)) in chain.rows[range.clone()]
            .iter()
            .zip(&mut self.cached)
            .enumerate()
        {
            let rect =
                Rect::from_min_size(area.min + vec2(0., i as f32 * h), vec2(area.width(), h));
            rows.paint(row, cache, rect, pointer);
        }
        if let Some(spot) = s.spot_price() {
            let i = chain.rows.partition_point(|r| r.strike <= spot.value);
            if range.contains(&i) && i > range.start {
                let y = area.top() + (i - range.start) as f32 * h;
                body.painter()
                    .hline(area.x_range(), y, (1., theme::text_secondary()));
                let marker = Rect::from_center_size(
                    pos2(grid.strike.center().x, y),
                    vec2(grid.strike.width(), 11.),
                );
                spot_marker = Some(marker);
                body.painter()
                    .rect_filled(marker, 3., theme::text_primary());
                label(
                    &body,
                    marker,
                    &tr!("Spot {price}", price = price(spot.value)),
                    Align::Center,
                    size::CAPTION,
                    theme::background(),
                );
            }
        }

        let painted = Painted {
            grid,
            sides,
            builder: sel.builder,
            marker: spot_marker,
        };
        let mut hover = pointer.and_then(|p| painted.hit(&self.cached, p));
        if press.is_some() && hover != prior {
            hover = None;
        }
        self.painted = Some(painted);
        self.gesture
            .interact(response, hover, s, sel, chain, actions);
        range
    }

    fn navigate(
        &mut self,
        ui: &mut Ui,
        response: &Response,
        area: &mut Rect,
        sel: &mut Selection,
        s: &Snapshot,
        chain: &Chain,
    ) -> Range<usize> {
        let capacity = (area.height() / HEIGHT).floor() as usize;
        let mut range = sel.visible(s, capacity);
        if range.is_empty() {
            return range;
        }
        let length = chain.rows.len();
        let active = !sel.paused && !matches!(s.state, State::Asleep | State::Lost(_));
        let h = HEIGHT;

        let id = response.id;
        if response.hovered() && !kit::focus::any_menu_open(ui.ctx()) {
            let mut delta = 0isize;
            if !ui.ctx().egui_wants_keyboard_input() {
                ui.input_mut(|i| {
                    let mut consume = |k| i.consume_key(egui::Modifiers::NONE, k);
                    if consume(Key::Space) {
                        sel.paused = !sel.paused;
                    }
                    if active {
                        if consume(Key::C) {
                            sel.first = None;
                        }
                        if consume(Key::ArrowDown) {
                            delta += 1;
                        }
                        if consume(Key::ArrowUp) {
                            delta -= 1;
                        }
                    }
                });
            }
            if active {
                self.wheel -= ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
                let rows = (self.wheel / h).trunc();
                self.wheel -= rows * h;
                delta += rows as isize;
                if delta != 0 {
                    sel.first = Some(
                        range
                            .start
                            .saturating_add_signed(delta)
                            .min(length - range.len()),
                    );
                }
                range = sel.visible(s, capacity);
            }
        }
        if length > range.len() && active {
            let track = Rect::from_min_max(pos2(area.right() - 8., area.top()), area.max);
            area.max.x -= 8.;
            let scroll = ui.interact(
                track,
                kit::child_button_id(id, "scroll"),
                Sense::click_and_drag(),
            );
            let height = (track.height() * range.len() as f32 / length as f32).max(15.);
            let travel = (track.height() - height).max(1.);
            let total = length - range.len();
            if let Some(pos) = scroll.interact_pointer_pos()
                && (scroll.clicked() || scroll.dragged())
            {
                sel.first = Some(
                    (((pos.y - track.top() - height / 2.) / travel).clamp(0., 1.) * total as f32)
                        .round() as usize,
                );
                range = sel.visible(s, capacity);
            }
            let y = track.top() + travel * range.start as f32 / total as f32;
            ui.painter().rect_filled(
                Rect::from_min_size(pos2(track.left() + 2., y), vec2(4., height)),
                2.,
                theme::ink(if scroll.hovered() { 105 } else { 55 }),
            );
        }
        range
    }
}
