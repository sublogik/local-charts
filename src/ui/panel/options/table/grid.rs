use super::*;

pub(in crate::ui::panel::options) fn timed(s: &Snapshot) -> bool {
    s.mode == PanelMode::Broker
        && !matches!(s.state, State::Asleep | State::Lost(_))
        && (s.lines.rotating_since_ms.is_some() || !s.lines.streaming() && !s.quotes.is_empty())
}

const TIME_WIDTH: f32 = 54.;

/// Both the menu and the header use the columns that actually fit. A custom
/// choice takes priority over lower-ranked columns on a narrow screen.
pub(in crate::ui::panel::options) fn shown_columns(
    sel: &Selection,
    sides: Sides,
    width: f32,
    timed: bool,
) -> &[Column] {
    use Column::*;
    let chosen: &[_] = if !sel.columns.is_empty() {
        &sel.columns
    } else if width < 420. {
        &[Last, Bid, Ask, Delta, Iv]
    } else if width < 860. {
        &[Bid, Ask, Last, Delta, Volume]
    } else {
        &[
            Bid,
            Ask,
            Last,
            Delta,
            Gamma,
            TimeValue,
            Iv,
            Volume,
            OpenInterest,
        ]
    };
    // Allow for the scrollbar and the age of each side. Never squeeze a
    // third price-sized figure into space for two when sharing lines.
    let mut room = (width - 78.) / sides.rights().len() as f32;
    if timed {
        room -= TIME_WIDTH;
    }
    for (i, col) in chosen.iter().enumerate() {
        room -= match col {
            Time if timed => 0.,
            Time => TIME_WIDTH,
            _ => 42.,
        };
        if i > 0 && room < 0. {
            return &chosen[..i];
        }
    }
    chosen
}

#[derive(Default)]
pub(super) struct HeaderCache {
    static_key: Option<(u64, u32, u32, Sides, bool, Vec<Column>)>,
    calls: Option<Arc<egui::Galley>>,
    puts: Option<Arc<egui::Galley>>,
    strike: Option<Arc<egui::Galley>>,
    col_galleys: Vec<Arc<egui::Galley>>,
    atm_iv_entries: std::collections::HashMap<(u32, u32, u64, Option<u64>), Arc<egui::Galley>>,
}

#[inline]
fn paint_galley_aligned(ui: &Ui, rect: Rect, galley: Arc<egui::Galley>, align: Align, color: Color32) {
    if rect.width() <= 0. {
        return;
    }
    let x = rect.left() + (rect.width() - galley.size().x) * align.to_factor();
    ui.painter()
        .galley(pos2(x, rect.center().y - galley.size().y * 0.5), galley, color);
}

fn fit_galley(ui: &Ui, value: &str, max_width: f32, font_size: f32) -> Arc<egui::Galley> {
    let mut text = kit::galley(
        ui,
        value,
        font_size,
        kit::REGULAR,
        Color32::PLACEHOLDER,
        max_width,
    );
    if text.elided {
        let natural = kit::galley(
            ui,
            value,
            font_size,
            kit::REGULAR,
            Color32::PLACEHOLDER,
            f32::INFINITY,
        );
        if natural.size().x < max_width * 1.25 {
            text = kit::galley_fitted(
                ui,
                value,
                font_size,
                kit::REGULAR,
                Color32::PLACEHOLDER,
                max_width,
            );
        }
    }
    text
}

pub(super) struct Grid {
    pub(super) strike: Rect,
    pub(super) columns: Vec<(Right, Column, Rect)>,
}

impl Grid {
    pub(super) fn new(header: Rect, sides: Sides, shown: &[Column], rotating: bool) -> Self {
        let both = sides == Sides::Both;
        let strike_width = 70.;
        let side_width = (header.width() - strike_width) / sides.rights().len() as f32;
        let x = header.left() + if both { side_width } else { 0. };
        let strike =
            Rect::from_min_size(pos2(x, header.top()), vec2(strike_width, header.height()));
        use Column::*;
        let add_time = rotating && !shown.contains(&Time);
        let count = shown.len() + usize::from(add_time);
        let each = side_width / count as f32;
        let (normal, time) = if count > 1 && (rotating || shown.contains(&Time)) {
            let time = each.max(TIME_WIDTH).min(side_width * 0.6);
            ((side_width - time) / (count - 1) as f32, time)
        } else {
            (each, each)
        };
        let mut columns =
            Vec::with_capacity((shown.len() + usize::from(add_time)) * sides.rights().len());
        for &right in sides.rights() {
            let left = both && right == Right::Call;
            let mut used = 0.;
            for (i, col) in shown
                .iter()
                .copied()
                .chain(add_time.then_some(Time))
                .enumerate()
            {
                let width = if col == Time { time } else { normal };
                let offset = if left && col == Bid && shown.get(i + 1) == Some(&Ask) {
                    used + width
                } else if left && col == Ask && i > 0 && shown[i - 1] == Bid {
                    used - width
                } else {
                    used
                };
                let x = if left {
                    strike.left() - offset - width
                } else {
                    strike.right() + offset
                };
                used += width;
                columns.push((
                    right,
                    col,
                    Rect::from_min_size(pos2(x, header.top()), vec2(width, header.height())),
                ));
            }
        }
        Self { strike, columns }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn header(
        &self,
        ui: &mut Ui,
        area: Rect,
        wings: Option<Rect>,
        sides: Sides,
        shown: &[Column],
        timed: bool,
        atm_iv: Option<f64>,
        em_dollars: Option<f64>,
        cache: &mut HeaderCache,
    ) {
        let i18n_rev = crate::i18n::revision();
        let ppp = ui.ctx().pixels_per_point().to_bits();
        let static_key = (
            i18n_rev,
            ppp,
            area.width().to_bits(),
            sides,
            timed,
            shown.to_vec(),
        );
        let title = tr_c!("option chain column", "Strike");
        if cache.static_key.as_ref() != Some(&static_key) {
            cache.calls = Some(fit_galley(
                ui,
                words::side(Right::Call),
                f32::INFINITY,
                size::SUBHEADLINE,
            ));
            cache.puts = Some(fit_galley(
                ui,
                words::side(Right::Put),
                f32::INFINITY,
                size::SUBHEADLINE,
            ));
            let strike_natural = kit::galley(
                ui,
                title,
                size::SUBHEADLINE,
                kit::REGULAR,
                Color32::PLACEHOLDER,
                f32::INFINITY,
            );
            let strike_text = if strike_natural.size().x > self.strike.width() + 4. {
                "K"
            } else {
                title
            };
            cache.strike = Some(fit_galley(
                ui,
                strike_text,
                self.strike.width(),
                size::SUBHEADLINE,
            ));
            cache.col_galleys.clear();
            cache.col_galleys.reserve(self.columns.len());
            for &(_, col, rect) in &self.columns {
                let text = words::column(col);
                let compact = match col {
                    Column::OpenInterest => "OI",
                    Column::Volume => tr!("Vol"),
                    Column::TimeValue => "TV",
                    Column::BreakEven => "B/E",
                    Column::Change => "Δ%",
                    Column::Delta => "Δ",
                    Column::Theta => "Θ",
                    Column::Gamma => "Γ",
                    Column::Vega => "ν",
                    Column::Mid => tr_c!("option chain column", "Mid"),
                    Column::Spread => "Spr",
                    Column::VolOi => "V/OI",
                    Column::Intrinsic => "Intr",
                    Column::Pop => "PoP",
                    _ => text,
                };
                let natural = kit::galley(
                    ui,
                    text,
                    size::SUBHEADLINE,
                    kit::REGULAR,
                    Color32::PLACEHOLDER,
                    f32::INFINITY,
                );
                let avail = (rect.width() - 8.).max(0.);
                let g = if natural.size().x > rect.width() - 6. {
                    fit_galley(ui, compact, avail, size::SUBHEADLINE)
                } else {
                    natural
                };
                cache.col_galleys.push(g);
            }
            cache.static_key = Some(static_key);
        }

        let center_w_cap = self.strike.width().max(118.);
        let atm_iv_galley = atm_iv.map(|iv| {
            let iv_key = (
                ppp,
                center_w_cap.to_bits(),
                iv.to_bits(),
                em_dollars.map(f64::to_bits),
            );
            if let Some(g) = cache.atm_iv_entries.get(&iv_key) {
                return g.clone();
            }
            if cache.atm_iv_entries.len() >= 16 {
                cache.atm_iv_entries.clear();
            }
            let s = if let Some(em) = em_dollars {
                format!("IV {:.1}% (±${:.2})", iv * 100., em)
            } else {
                format!("IV {:.1}%", iv * 100.)
            };
            let g = fit_galley(ui, &s, center_w_cap, size::CAPTION);
            cache.atm_iv_entries.insert(iv_key, g.clone());
            g
        });

        if let Some(bar) = wings {
            let (left, right) = bar.split_left_right_at_x(self.strike.center().x);
            let center_w = if atm_iv_galley.is_some() {
                center_w_cap
            } else {
                0.
            };
            let call_rect = Rect::from_min_max(
                left.min,
                pos2(
                    (self.strike.center().x - center_w * 0.5).max(left.left()),
                    left.bottom(),
                ),
            );
            let put_rect = Rect::from_min_max(
                pos2(
                    (self.strike.center().x + center_w * 0.5).min(right.right()),
                    right.top(),
                ),
                right.max,
            );
            if let Some(g) = &cache.calls {
                paint_galley_aligned(ui, call_rect, g.clone(), Align::Center, theme::text_primary());
            }
            if let Some(g) = &cache.puts {
                paint_galley_aligned(ui, put_rect, g.clone(), Align::Center, theme::text_primary());
            }
            if let Some(g) = atm_iv_galley {
                let center_rect = Rect::from_center_size(
                    pos2(self.strike.center().x, bar.center().y),
                    vec2(center_w, bar.height()),
                );
                paint_galley_aligned(
                    ui,
                    center_rect,
                    g,
                    Align::Center,
                    theme::text_secondary(),
                );
            }
        }
        ui.painter().rect_filled(area, 0., theme::ink(7));
        ui.painter()
            .hline(area.x_range(), area.bottom(), (1., theme::border()));
        ui.interact(
            self.strike,
            ui.scope_id().with("strike-header"),
            Sense::hover(),
        )
        .on_hover_text(title);
        if let Some(g) = &cache.strike {
            paint_galley_aligned(ui, self.strike, g.clone(), Align::Center, theme::text_primary());
        }
        for (&(right, col, rect), g) in self.columns.iter().zip(&cache.col_galleys) {
            paint_galley_aligned(
                ui,
                rect.shrink2(vec2(4., 0.)),
                g.clone(),
                Align::Max,
                theme::text_secondary(),
            );
            let id = kit::child_button_id(ui.scope_id(), ("head", right == Right::Call, col));
            let resp = ui.interact(rect, id, Sense::hover());
            if resp.hovered() {
                let text = words::column(col);
                resp.on_hover_ui(|ui| {
                    ui.label(format!("{} · {}", words::side(right), text));
                    match col {
                        Column::BreakEven | Column::TimeValue => {
                            ui.label(tr!("Based on the midpoint of the bid and ask"));
                        }
                        Column::Theta => {
                            ui.label(tr!("Per calendar day"));
                        }
                        Column::Vega => {
                            ui.label(tr!("Per percentage point of volatility"));
                        }
                        Column::Spread => {
                            ui.label(tr!("Ask minus bid"));
                        }
                        Column::VolOi => {
                            ui.label(tr!("Volume divided by open interest"));
                        }
                        Column::Intrinsic => {
                            ui.label(tr!("In-the-money intrinsic value"));
                        }
                        Column::Pop => {
                            ui.label(tr!("Estimated OTM probability (1 − |Delta|)"));
                        }
                        _ => {}
                    }
                });
            }
        }
    }
}
