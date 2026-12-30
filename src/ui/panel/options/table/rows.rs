use super::*;

#[derive(Default)]
pub(super) struct PaintRow {
    strike: Cell,
    call: Half,
    put: Half,
}

#[derive(Default)]
struct Half {
    contract: Option<Arc<Contract>>,
    linked: bool,
    draft: bool,
    source: Option<Quote>,
    spot: Option<Figure>,
    data: Figures,
    cells: [Cell; Column::ALL.len()],
}

impl PaintRow {
    pub(super) fn hit(&self, right: Right, column: Option<Column>) -> Option<Hit> {
        let half = if right == Right::Call {
            &self.call
        } else {
            &self.put
        };
        Some(Hit {
            contract: half.contract.clone()?,
            column,
            figure: column.and_then(|c| half.data[c]),
            active: if column.is_none() {
                half.linked
            } else {
                half.draft
            },
        })
    }
}

impl Half {
    fn update(&mut self, quote: Option<&Quote>, spot: Option<Figure>) {
        // A successful read can confirm the same prices without changing
        // any input to the option model or its display figures.
        if let Some((cached, current)) = self.source.as_mut().zip(quote) {
            cached.drained_ms = current.drained_ms;
        }
        if self.source.as_ref() != quote || self.spot != spot {
            self.source = quote.cloned();
            self.spot = spot;
            self.data = quote.map(|q| q.figures(spot)).unwrap_or_default();
        }
    }
}

/// Layout is the expensive part. Keep the numeric galleys only while the
/// corresponding row is visible. A new timestamp, tint or hover costs no string.
#[derive(Default)]
struct Cell {
    key: Option<(Option<f64>, u32, Option<Column>)>,
    text: Option<Arc<egui::Galley>>,
}

impl Cell {
    fn draw(
        &mut self,
        ui: &Ui,
        rect: Rect,
        col: Option<Column>,
        value: Option<Figure>,
        color: Color32,
    ) {
        let number = value.map(|v| v.value);
        let key = (number, rect.width().to_bits(), col);
        if self.key != Some(key) {
            self.key = Some(key);
            let text = if let Some(v) = number {
                if let Some(col) = col {
                    words::number(col, v)
                } else {
                    price(v)
                }
            } else {
                "—".to_owned()
            };
            self.text = Some(kit::galley_fitted(
                ui,
                &text,
                size::CALLOUT,
                kit::REGULAR,
                Color32::PLACEHOLDER,
                rect.width() - 6.,
            ));
        }
        if let Some(text) = &self.text {
            let x = if col.is_some() {
                rect.right() - text.size().x - 4.
            } else {
                rect.center().x - text.size().x * 0.5
            };
            ui.painter().galley(
                pos2(x, rect.center().y - text.size().y * 0.5),
                text.clone(),
                color,
            );
        }
    }
}

pub(super) struct Rows<'a> {
    pub ui: &'a Ui,
    pub snapshot: &'a Snapshot,
    pub selection: &'a Selection,
    pub grid: &'a Grid,
    pub sides: Sides,
    pub active: bool,
    pub at_ms: i64,
}

impl Rows<'_> {
    pub(super) fn paint(
        &self,
        row: &Row,
        cache: &mut PaintRow,
        row_rect: Rect,
        pointer: Option<egui::Pos2>,
    ) {
        let body = self.ui;
        let (s, sel, grid, sides, active) = (
            self.snapshot,
            self.selection,
            self.grid,
            self.sides,
            self.active,
        );
        let cell = |rect: Rect| {
            Rect::from_min_size(
                pos2(rect.left(), row_rect.top()),
                vec2(rect.width(), row_rect.height()),
            )
        };
        let hovered = pointer.filter(|p| row_rect.contains(*p));
        let strike = cell(grid.strike);
        let painter = body.painter();
        if hovered.is_some() {
            painter.rect_filled(row_rect, 0., theme::ink(10));
        }
        painter.rect_filled(strike, 0., theme::ink(19));
        if let Some(spot) = s.spot_price() {
            for &right in sides.rights() {
                if math::intrinsic(right, spot.value, row.strike) > 0. {
                    let half = if sides == Sides::Both && right == Right::Call {
                        Rect::from_min_max(row_rect.min, strike.left_bottom())
                    } else {
                        Rect::from_min_max(strike.right_top(), row_rect.max)
                    };
                    painter.rect_filled(half, 0., theme::ink(12));
                }
            }
        }
        cache.strike.draw(
            body,
            strike.shrink2(vec2(5., 0.)),
            None,
            Figure::received(row.strike, self.at_ms),
            theme::text_primary(),
        );
        for &right in sides.rights() {
            let contract = row.contract(right);
            let half = if right == Right::Call {
                &mut cache.call
            } else {
                &mut cache.put
            };
            half.contract = contract.cloned();
            half.linked = active;
            let q = contract.and_then(|c| s.quote(c));
            // Use exactly the ticket's price rules. A previously stale or
            // restricted cell must not become clickable under a press.
            half.draft = active
                && contract.is_some_and(|contract| {
                    s.seen(&Leg {
                        contract: contract.clone(),
                        quantity: 1,
                    })
                    .is_ok()
                });
            half.update(q, s.spot_price());
            let Some(c) = contract else {
                continue;
            };
            let selected = !s.masked
                && sel.builder
                && sel.basket.legs().iter().any(|leg| leg.contract.id == c.id);
            let mark = if right == Right::Call {
                strike.left() + 4.
            } else {
                strike.right() - 4.
            };
            if selected {
                painter.vline(
                    mark,
                    strike.shrink(4.).y_range(),
                    (2., theme::text_secondary()),
                );
            }
            if !s.masked
                && let Some(p) = s.positions.get(&c.id)
            {
                let size = if p.quantity != 0. {
                    p.quantity
                } else {
                    p.working
                };
                if size != 0. {
                    let color = if p.unprotected {
                        kit::ORANGE
                    } else if size > 0. {
                        theme::up()
                    } else {
                        theme::down()
                    };
                    painter.circle_filled(pos2(mark, strike.center().y), 2.5, color);
                }
            }
        }
        for &(right, col, header_cell) in &grid.columns {
            let rect = cell(header_cell);
            let c = row.contract(right);
            let half = if right == Right::Call {
                &mut cache.call
            } else {
                &mut cache.put
            };
            let quote = half.source.as_ref();
            let value = half.data[col];
            let tradable = matches!(col, Column::Bid | Column::Ask);
            let dim = quote.is_none_or(|q| !s.live(q) || tradable && q.mid().is_none())
                || value.is_none();
            let stale = tradable && quote.is_some_and(|q| !q.prices_current(s.now_ms));
            let color = if dim || stale || !tradable {
                theme::text_secondary()
            } else {
                theme::text_primary()
            };
            if tradable && value.is_some() && (dim || stale) && active {
                painter.hline(
                    rect.shrink(4.).x_range(),
                    rect.bottom() - 2.,
                    (1., theme::with_alpha(kit::ORANGE, 0.6)),
                );
            }
            if value.is_some_and(|v| v.estimated) {
                painter.circle_filled(pos2(rect.left() + 3., rect.top() + 5.), 1.4, kit::ORANGE);
            }
            if tradable && c.is_some() && hovered.is_some_and(|p| rect.contains(p)) {
                painter.rect_filled(rect, 3., theme::ink(22));
            }
            half.cells[col as usize].draw(body, rect, Some(col), value, color);
        }

        painter.hline(row_rect.x_range(), row_rect.bottom(), (1., theme::ink(9)));
    }
}
