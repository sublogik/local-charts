use super::*;

pub(super) struct Drag {
    pub(super) id: Id,
    book: Arc<Book>,
    market: Arc<Market>,
    draft: Option<Draft>,
    before: Option<Working>,
    line: Line,
    linked: bool,
    start_y: f32,
    plot: Rect,
    prices: [f64; 3],
}

impl Drag {
    fn prices(plot: Rect, scale: &PriceScale) -> [f64; 3] {
        [plot.top(), plot.center().y, plot.bottom()].map(|y| scale.price(y))
    }
    pub(super) fn same_scale(&self, plot: Rect, scale: &PriceScale) -> bool {
        self.plot == plot && self.prices == Self::prices(plot, scale)
    }

    pub(super) fn current(
        &self,
        s: &Snapshot,
        draft: &Draft,
        enabled: bool,
        visibility: Visibility,
    ) -> bool {
        visibility.enabled
            && !s.synthetic
            && self.market == s.market
            && self.book.same_exposure(&s.book)
            && self.line.editable(s)
            && self
                .before
                .as_ref()
                .is_none_or(|o| visibility.visible(o.role) && s.owned(o, true).is_ok())
            && self.draft.as_ref().is_none_or(|d| enabled && d == draft)
    }
}

impl Ticket {
    pub(super) fn motion(
        &mut self,
        s: &Snapshot,
        line: &Line,
        plot: Rect,
        scale: &PriceScale,
        response: &egui::Response,
        actions: &mut Vec<Action>,
    ) {
        let ctx = &response.ctx;
        if (response.is_pointer_button_down_on() || explicit(response))
            && ctx.input(|i| i.pointer.primary_pressed() && !i.key_pressed(Key::Escape))
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let linked = ctx.input(|i| i.modifiers.shift || i.events.iter().any(shift_press));
            self.overlay.drag = Some(Drag {
                id: response.id,
                book: s.book.clone(),
                market: s.market.clone(),
                draft: line.draft().then(|| self.draft.clone()),
                before: line.order(s).cloned(),
                line: line.clone(),
                linked,
                start_y: pointer.y,
                plot,
                prices: Drag::prices(plot, scale),
            });
        }
        let Some(drag) = self.overlay.drag.as_ref().filter(|d| d.id == response.id) else {
            return;
        };
        let stopped = response.drag_stopped_by(PointerButton::Primary);
        if !response.dragged_by(PointerButton::Primary) && !stopped {
            return;
        }
        if !drag.current(s, &self.draft, self.drag_on_chart, self.visibility)
            || drag.before.as_ref() != line.order(s)
            || drag.line != *line
            || controls::blocks_input(ctx)
        {
            self.overlay.drag = None;
            self.notice = Some(Issue::Changed);
            return;
        }
        let Some(pointer) = response
            .interact_pointer_pos()
            .filter(|p| plot.contains(*p))
        else {
            return;
        };
        let route = if let Some(o) = &drag.before {
            s.market.route(&o.route).ok()
        } else {
            s.market.routes.get(self.draft.route)
        };
        let Some(route) = route else {
            return;
        };
        // Displaced labels do not change the price when grabbed off-centre.
        let y = scale.y(to_f64(line.price)) + (pointer.y - drag.start_y);
        let Some(price) = landing(&route.bands, scale.price(y)) else {
            return;
        };
        let delta = price - line.price;
        let painter = ctx.layer_painter(response.layer_id).with_clip_rect(plot);
        let y = scale.y(to_f64(price));
        dashed(&painter, plot, y, kit::ORANGE, true);
        let mut tooltip = format!("{price}  ({delta:+})");
        if let Some(o) = &drag.before
            && let Some(n) = line
                .members(s)
                .try_fold(Number::ZERO, |qty, m| {
                    qty.checked_add(m.total.checked_sub(m.filled)?)
                })
                .and_then(whole)
            && let Some(value) = s
                .market
                .contract
                .value(if o.side == Side::Sell { delta } else { -delta }, n)
        {
            tooltip.push_str(&format!(
                " · Δ P&L {value:+} {}",
                s.market.contract.currency
            ));
        }
        if !stopped && drag.linked && line.draft() {
            let levels = std::iter::once(&self.draft.fields)
                .filter(|_| !self.draft.existing)
                .chain(
                    self.draft
                        .targets
                        .iter()
                        .chain(&self.draft.stops)
                        .map(|r| &r.fields),
                );
            for f in levels {
                let raw = if f.kind.trigger() {
                    &f.trigger
                } else if f.kind.limit() {
                    &f.limit
                } else {
                    continue;
                };
                if let Some(p) = positive(raw)
                    .and_then(|n| n.checked_add(delta))
                    .filter(|v| *v != price)
                {
                    let ink = if on_tick(&route.bands, p) {
                        kit::ORANGE
                    } else {
                        kit::RED
                    };
                    dashed(&painter, plot, scale.y(to_f64(p)), ink, true);
                }
            }
        }
        painter.text(
            pos2(
                if line.draft() {
                    plot.right() - 6.
                } else {
                    plot.left() + 6.
                },
                y.clamp(plot.top() + 12., plot.bottom() - 12.),
            ),
            if line.draft() {
                Align2::RIGHT_CENTER
            } else {
                Align2::LEFT_CENTER
            },
            tooltip,
            egui::FontId::proportional(kit::size::BODY),
            kit::ORANGE,
        );
        if !stopped || delta.is_zero() {
            return;
        }
        if let Some(order) = &drag.before {
            let proposal = |o: &Working| {
                s.owned(o, true).ok()?;
                let route = s.market.route(&o.route).ok()?;
                let p = o.terms.price()?.checked_add(delta)?;
                let next = o.terms.moved(o.side, p, route)?;
                Some((o.clone(), next))
            };
            if let Some((before, after)) = proposal(order)
                && let Some(linked) = line
                    .members(s)
                    .skip(1)
                    .map(proposal)
                    .collect::<Option<Vec<_>>>()
            {
                actions.push(Action::Change {
                    book: s.book.clone(),
                    before,
                    after,
                    linked,
                });
            } else {
                self.notice = Some(Issue::Tick);
            }
        } else if let Some(next) = shift(&self.draft, line.role, delta, &route.bands, drag.linked) {
            self.draft = next;
            self.pending = None;
            self.review = None;
            self.notice = None;
        } else {
            self.notice = Some(Issue::Tick);
        }
    }
}

/// All edits are applied together. A linked move that crosses an increment
/// boundary cannot silently change a stop-limit spread or shrink a trail.
fn shift(
    draft: &Draft,
    selected: Role,
    delta: Number,
    bands: &[Band],
    linked: bool,
) -> Option<Draft> {
    if draft.targets.len() > 15 || draft.stops.len() > 15 {
        return None;
    }
    let mut draft = draft.clone();
    let move_field = |field: &mut String| -> Option<()> {
        if !field.is_empty() {
            let price = positive(field)?.checked_add(delta)?;
            if !on_tick(bands, price) {
                return None;
            }
            *field = price.normalize().to_string();
        }
        Some(())
    };
    let move_terms = |role, f: &mut Fields| -> Option<()> {
        if linked || role == selected {
            if f.kind.trigger() {
                move_field(&mut f.trigger)?;
            }
            if f.kind.limit() || f.kind == Kind::TrailLimit {
                move_field(&mut f.limit)?;
            }
        }
        Some(())
    };
    if !draft.existing {
        move_terms(Role::Entry, &mut draft.fields)?;
    }
    for (i, row) in draft.targets.iter_mut().take(15).enumerate() {
        move_terms(Role::Target(i as u8 + 1), &mut row.fields)?;
    }
    for (i, row) in draft.stops.iter_mut().take(15).enumerate() {
        move_terms(Role::Stop(i as u8 + 1), &mut row.fields)?;
    }
    Some(draft)
}

fn shift_press(event: &egui::Event) -> bool {
    matches!(event,egui::Event::PointerButton{
        button:PointerButton::Primary,pressed:true,modifiers,..
    }if modifiers.shift)
}
