use super::*;

#[derive(Default)]
pub(super) struct PaintRow {
    strike: Cell,
    call: Half,
    put: Half,
}

/// Lightweight `Copy` fingerprint of a [`Quote`] so steady-state frames avoid cloning `Quote`
/// or chasing `Arc<Contract>` / `Series` / `Underlying` string equality on every row.
#[derive(Clone, Copy, PartialEq)]
struct QuoteStamp {
    contract_id: i32,
    generation: u64,
    active: bool,
    feed: Feed,
    model_ms: Option<i64>,
    model_spot: Option<Figure>,
    partial_subscription: bool,
    data: Figures,
}

impl QuoteStamp {
    #[inline]
    fn of(q: &Quote) -> Self {
        Self {
            contract_id: q.contract.id,
            generation: q.generation,
            active: q.active,
            feed: q.feed,
            model_ms: q.model_ms,
            model_spot: q.model_spot,
            partial_subscription: q.partial_subscription,
            data: q.data,
        }
    }
}

struct Half {
    contract: Option<Arc<Contract>>,
    linked: bool,
    draft: bool,
    fast_key: Option<(u64, u64, usize, Option<Figure>)>,
    stamp: Option<QuoteStamp>,
    spot: Option<Figure>,
    data: Figures,
    cells: [Cell; Column::Close as usize + 1],
}

impl Default for Half {
    fn default() -> Self {
        Self {
            contract: None,
            linked: false,
            draft: false,
            fast_key: None,
            stamp: None,
            spot: None,
            data: Figures::default(),
            cells: std::array::from_fn(|_| Cell::default()),
        }
    }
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
    #[inline]
    fn update(
        &mut self,
        analysis: bool,
        generation: u64,
        revision: u64,
        quote: Option<&Quote>,
        spot: Option<Figure>,
    ) {
        if analysis {
            let ptr = quote.map_or(0, |q| q as *const Quote as usize);
            let fkey = (generation, revision, ptr, spot);
            if self.fast_key == Some(fkey) {
                return;
            }
            self.fast_key = Some(fkey);
        } else {
            self.fast_key = None;
        }
        let current = quote.map(QuoteStamp::of);
        if self.stamp != current || self.spot != spot {
            self.stamp = current;
            self.spot = spot;
            self.data = quote.map(|q| q.figures(spot)).unwrap_or_default();
        }
    }
}

/// Shared per-table pool of shaped cell galleys keyed by `(width_bits -> formatted_text)`, so
/// repeated option values (`"0.00"`, `"1.00"`, `"−1.00"`, `"0.000"`, `"0.05"`, etc.) across 200
/// strikes and multiple expiries reuse one `Arc<Galley>` without re-running `harfrust` or cloning
/// the text key on cache hit.
#[derive(Default)]
pub(super) struct CellGalleyPool {
    entries: std::collections::HashMap<u32, std::collections::HashMap<String, Arc<egui::Galley>>>,
    total: usize,
}

impl CellGalleyPool {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.total = 0;
    }

    #[inline]
    fn get_or_shape(&mut self, ui: &Ui, text: String, max_width: f32) -> Arc<egui::Galley> {
        let w_key = max_width.round().to_bits();
        if let Some(g) = self.entries.get(&w_key).and_then(|m| m.get(text.as_str())) {
            return g.clone();
        }
        if self.total >= 1024 {
            self.entries.clear();
            self.total = 0;
        }
        let g = kit::galley_fitted(
            ui,
            &text,
            size::CALLOUT,
            kit::REGULAR,
            Color32::PLACEHOLDER,
            max_width,
        );
        self.entries.entry(w_key).or_default().insert(text, g.clone());
        self.total += 1;
        g
    }
}

/// Layout is the expensive part. Keep the numeric galleys across scrolls and expiry switches.
/// A new timestamp, tint or hover costs no string or font shaping.
#[derive(Default)]
struct Cell {
    key: Option<(u64, u32, Option<Column>)>,
    text: Option<Arc<egui::Galley>>,
}

impl Cell {
    #[inline]
    fn draw(
        &mut self,
        ui: &Ui,
        rect: Rect,
        col: Option<Column>,
        value: Option<Figure>,
        color: Color32,
        dash: &Arc<egui::Galley>,
        pool: &mut CellGalleyPool,
    ) {
        let galley = match value {
            None => dash,
            Some(fig) => {
                let key = (fig.value.to_bits(), rect.width().to_bits(), col);
                if self.key != Some(key) {
                    self.key = Some(key);
                    let text = if let Some(col) = col {
                        words::number(col, fig.value)
                    } else {
                        price(fig.value)
                    };
                    self.text = Some(pool.get_or_shape(ui, text, rect.width() - 6.));
                }
                match &self.text {
                    Some(g) => g,
                    None => return,
                }
            }
        };
        let x = if col.is_some() {
            rect.right() - galley.size().x - 4.
        } else {
            rect.center().x - galley.size().x * 0.5
        };
        ui.painter().galley(
            pos2(x, rect.center().y - galley.size().y * 0.5),
            galley.clone(),
            color,
        );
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
    pub peak_oi: f64,
    pub max_pain: Option<f64>,
    pub dash: &'a Arc<egui::Galley>,
    pub mp_galley: &'a Arc<egui::Galley>,
}

impl Rows<'_> {
    pub fn paint(
        &self,
        row: &Row,
        cache: &mut PaintRow,
        pool: &mut CellGalleyPool,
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
        let analysis = s.mode == PanelMode::Analysis;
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
        let spot = s.spot_price();
        if let Some(spot) = spot {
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
            self.dash,
            pool,
        );
        if analysis
            && let Some(mp) = self.max_pain
            && (mp - row.strike).abs() < 1e-4
        {
            let mp_rect = Rect::from_min_size(pos2(strike.right() - 18., strike.top() + 1.), vec2(16., 9.));
            let x = mp_rect.right() - self.mp_galley.size().x;
            painter.galley(
                pos2(x, mp_rect.center().y - self.mp_galley.size().y * 0.5),
                self.mp_galley.clone(),
                theme::text_tertiary(),
            );
        }
        let call_q = row.call.as_ref().and_then(|c| s.quote(c));
        let put_q = row.put.as_ref().and_then(|c| s.quote(c));
        for &right in sides.rights() {
            let contract = row.contract(right);
            let q = if right == Right::Call { call_q } else { put_q };
            let half = if right == Right::Call {
                &mut cache.call
            } else {
                &mut cache.put
            };
            // Avoid redundant Arc clone when contract pointer matches.
            if match (&half.contract, contract) {
                (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                (None, None) => false,
                _ => true,
            } {
                half.contract = contract.cloned();
            }
            half.linked = active;
            // Use exactly the ticket's price rules in Broker mode; Analysis mode allows
            // read-only Strategy Builder selection across delayed/snapshot feeds too.
            half.draft = active
                && contract.is_some_and(|contract| {
                    if analysis {
                        true
                    } else {
                        s.seen(&Leg {
                            contract: contract.clone(),
                            quantity: 1,
                        })
                        .is_ok()
                    }
                });
            half.update(analysis, s.generation, s.revision, q, spot);
            let Some(c) = contract else {
                continue;
            };
            let leg_qty = (!s.masked && sel.builder)
                .then(|| {
                    sel.basket
                        .legs()
                        .iter()
                        .find(|leg| leg.contract.id == c.id)
                        .map(|leg| leg.quantity)
                })
                .flatten();
            let mark = if right == Right::Call {
                strike.left() + 4.
            } else {
                strike.right() - 4.
            };
            if let Some(qty) = leg_qty {
                if analysis {
                    // Clear muted green/red `B1` / `S1` badge anchored to the left empty margin
                    // of the nearest inner cell so right-aligned Bid/Ask prices never overlap.
                    let badge_text = if qty > 0 {
                        format!("B{qty}")
                    } else {
                        format!("S{}", qty.abs())
                    };
                    let badge_color = if qty > 0 { theme::up() } else { theme::down() };
                    let inner_col = grid
                        .columns
                        .iter()
                        .filter(|(r, _, _)| *r == right)
                        .min_by(|(_, _, a), (_, _, b)| {
                            (a.center().x - strike.center().x)
                                .abs()
                                .total_cmp(&(b.center().x - strike.center().x).abs())
                        })
                        .map(|(_, _, r)| *r);
                    let bx = inner_col.map_or_else(
                        || {
                            if sides == Sides::Both && right == Right::Call {
                                strike.left() - 14.
                            } else {
                                strike.right() + 14.
                            }
                        },
                        |r| r.left() + 13.,
                    );
                    let badge_rect =
                        Rect::from_center_size(pos2(bx, strike.center().y), vec2(22., 15.));
                    painter.rect_filled(badge_rect, 3., theme::with_alpha(badge_color, 0.18));
                    painter.rect_stroke(
                        badge_rect,
                        3.,
                        (1., theme::with_alpha(badge_color, 0.55)),
                        egui::StrokeKind::Inside,
                    );
                    label(
                        body,
                        badge_rect,
                        &badge_text,
                        Align::Center,
                        size::CAPTION - 0.5,
                        badge_color,
                    );
                } else {
                    painter.vline(
                        mark,
                        strike.shrink(4.).y_range(),
                        (2., theme::text_secondary()),
                    );
                }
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
            let quote = if right == Right::Call { call_q } else { put_q };
            let half = if right == Right::Call {
                &mut cache.call
            } else {
                &mut cache.put
            };
            let value = half.data[col];

            // Subtle OI strength bar behind OpenInterest cells (muted coral on Calls, muted green on Puts).
            if analysis
                && col == Column::OpenInterest
                && self.peak_oi > 0.0
                && let Some(oi) = value
                && oi.value > 0.0
            {
                let frac = (oi.value / self.peak_oi).clamp(0.0, 1.0) as f32;
                let bar_w = (rect.width() - 4.) * frac;
                if bar_w >= 1.0 {
                    let bar_color = if right == Right::Call {
                        theme::with_alpha(theme::down(), 0.14)
                    } else {
                        theme::with_alpha(theme::up(), 0.14)
                    };
                    let bar_rect = if sides == Sides::Both && right == Right::Call {
                        Rect::from_min_max(
                            pos2(rect.right() - 2. - bar_w, rect.top() + 3.),
                            pos2(rect.right() - 2., rect.bottom() - 3.),
                        )
                    } else {
                        Rect::from_min_max(
                            pos2(rect.left() + 2., rect.top() + 3.),
                            pos2(rect.left() + 2. + bar_w, rect.bottom() - 3.),
                        )
                    };
                    painter.rect_filled(bar_rect, 2., bar_color);
                }
            }

            let tradable = matches!(col, Column::Bid | Column::Ask);
            let dim = if analysis {
                value.is_none()
            } else {
                quote.is_none_or(|q| !s.live(q) || tradable && q.mid().is_none())
                    || value.is_none()
            };
            let stale = !analysis && tradable && quote.is_some_and(|q| !q.prices_current(s.now_ms));
            let color = if dim || stale || (!tradable && !matches!(col, Column::Last | Column::Mid))
            {
                theme::text_secondary()
            } else {
                theme::text_primary()
            };
            if !analysis && tradable && value.is_some() && (dim || stale) && active {
                painter.hline(
                    rect.shrink(4.).x_range(),
                    rect.bottom() - 2.,
                    (1., theme::with_alpha(kit::ORANGE, 0.6)),
                );
            }
            if !analysis && value.is_some_and(|v| v.estimated) {
                painter.circle_filled(pos2(rect.left() + 3., rect.top() + 5.), 1.4, kit::ORANGE);
            }
            // Wide spread (> 5% of mid) subtle amber dot on Spread column.
            if analysis
                && col == Column::Spread
                && let (Some(spr), Some(mid)) = (value, half.data[Column::Mid])
                && mid.value > 0.0
                && spr.value / mid.value > 0.05
            {
                painter.circle_filled(pos2(rect.left() + 4., rect.center().y), 2.0, kit::ORANGE);
            }
            if (tradable || (analysis && c.is_some()))
                && c.is_some()
                && hovered.is_some_and(|p| rect.contains(p))
            {
                painter.rect_filled(rect, 3., theme::ink(if tradable { 22 } else { 12 }));
            }
            half.cells[col as usize].draw(body, rect, Some(col), value, color, self.dash, pool);
        }

        painter.hline(row_rect.x_range(), row_rect.bottom(), (1., theme::ink(9)));
    }
}
