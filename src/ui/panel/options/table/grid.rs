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
        &[Bid, Ask, Delta, Iv]
    } else if width < 860. {
        &[Bid, Ask, Delta, Volume]
    } else {
        &[Bid, Ask, Delta, Gamma, TimeValue, Iv, Volume, OpenInterest]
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

    pub(super) fn header(
        &self,
        ui: &mut Ui,
        area: Rect,
        wings: Option<Rect>,
        atm_iv_label: Option<&str>,
    ) {
        if let Some(bar) = wings {
            let (left, right) = bar.split_left_right_at_x(self.strike.center().x);
            let center_w = if atm_iv_label.is_some() {
                self.strike.width().max(118.)
            } else {
                0.
            };
            let call_rect = Rect::from_min_max(
                left.min,
                pos2((self.strike.center().x - center_w * 0.5).max(left.left()), left.bottom()),
            );
            let put_rect = Rect::from_min_max(
                pos2((self.strike.center().x + center_w * 0.5).min(right.right()), right.top()),
                right.max,
            );
            for (rect, side) in [(call_rect, Right::Call), (put_rect, Right::Put)] {
                label(
                    ui,
                    rect,
                    words::side(side),
                    Align::Center,
                    size::SUBHEADLINE,
                    theme::text_primary(),
                );
            }
            if let Some(iv_text) = atm_iv_label {
                let center_rect = Rect::from_center_size(
                    pos2(self.strike.center().x, bar.center().y),
                    vec2(center_w, bar.height()),
                );
                label(
                    ui,
                    center_rect,
                    iv_text,
                    Align::Center,
                    size::CAPTION,
                    theme::text_secondary(),
                );
            }
        }
        ui.painter().rect_filled(area, 0., theme::ink(7));
        ui.painter()
            .hline(area.x_range(), area.bottom(), (1., theme::border()));
        let title = tr_c!("option chain column", "Strike");
        let compact = kit::galley(
            ui,
            title,
            size::SUBHEADLINE,
            kit::REGULAR,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x > self.strike.width() + 4.;
        ui.interact(
            self.strike,
            ui.scope_id().with("strike-header"),
            Sense::hover(),
        )
        .on_hover_text(title);
        label(
            ui,
            self.strike,
            if compact { "K" } else { title },
            Align::Center,
            size::SUBHEADLINE,
            theme::text_primary(),
        );
        for &(right, col, rect) in &self.columns {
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
                theme::text_secondary(),
                f32::INFINITY,
            );
            let name = if natural.size().x > rect.width() - 6. {
                compact
            } else {
                text
            };
            label(
                ui,
                rect.shrink2(vec2(4., 0.)),
                name,
                Align::Max,
                size::SUBHEADLINE,
                theme::text_secondary(),
            );
            let id = kit::child_button_id(ui.scope_id(), ("head", right == Right::Call, col));
            ui.interact(rect, id, Sense::hover()).on_hover_ui(|ui| {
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
