//! Only visible labels own galleys. Hover text and the text layout can be
//! reused across quote and book refreshes. Permissions are evaluated separately.
use super::*;
use crate::i18n::{self, Locale};
use egui::Galley;
use std::fmt::Write;

struct Label {
    line: Line,
    orders: Vec<Working>,
    position: Position,
    width: f32,
    galley: Arc<Galley>,
    detail: Arc<str>,
}

impl Label {
    fn current(&self, line: &Line, s: &Snapshot, width: f32) -> bool {
        if self.width != width || self.line != *line {
            return false;
        }
        let p = &s.book.position;
        match line.source {
            Source::Position => self.position == *p,
            Source::Working(_) => {
                self.position.held == p.held
                    && self.position.average == p.average
                    && self.orders.iter().eq(line.members(s))
            }
            Source::Draft => true,
        }
    }
}

#[derive(Default)]
pub(super) struct Captions {
    labels: Vec<Label>,
    used: usize,
    layout: Option<(f32, bool, Locale, jiff::tz::TimeZone, State, f32)>,
    buttons: [Option<Arc<Galley>>; 3],
    check: Option<Arc<Galley>>,
    #[cfg(test)]
    pub prepared: usize,
}

impl Captions {
    pub fn begin(&mut self, ui: &Ui, s: &Snapshot, compact: bool, cap: f32) {
        let key = (
            ui.ctx().pixels_per_point(),
            compact,
            i18n::current(),
            s.zone.clone(),
            s.state.clone(),
            cap,
        );
        if self.layout.as_ref() != Some(&key) {
            self.labels.clear();
            self.layout = Some(key);
            self.buttons = Default::default();
            self.check = None;
        }
        self.used = 0;
    }
    pub fn end(&mut self) {
        self.labels.truncate(self.used);
    }

    pub fn get(
        &mut self,
        ui: &Ui,
        line: &Line,
        s: &Snapshot,
        width: f32,
        compact: bool,
    ) -> (Arc<Galley>, Arc<str>) {
        let idx = self.used;
        self.used += 1;
        if let Some(offset) = self.labels[idx..]
            .iter()
            .position(|l| l.current(line, s, width))
        {
            self.labels.swap(idx, idx + offset);
        } else {
            #[cfg(test)]
            {
                self.prepared += 1;
            }
            let (label, detail) = describe(line, s, compact);
            let natural = kit::galley(
                ui,
                &label,
                kit::size::SUBHEADLINE,
                kit::MEDIUM,
                Color32::PLACEHOLDER,
                100_000.,
            );
            let mut galley = if natural.size().x <= width {
                natural
            } else {
                kit::galley_words(
                    ui,
                    &label,
                    (kit::size::SUBHEADLINE * width / natural.size().x).max(9.),
                    kit::MEDIUM,
                    Color32::PLACEHOLDER,
                    width,
                )
            };
            if compact && galley.elided {
                // Two columns can leave less room beside a translated Cancel
                // button. Keep both values in the same 20-point marker.
                let stacked =
                    kit::galley_rows(ui, &label, 8., kit::MEDIUM, Color32::PLACEHOLDER, width, 2);
                if !stacked.elided && stacked.size().y <= 20. {
                    galley = stacked;
                }
            }
            self.labels.push(Label {
                line: line.clone(),
                orders: line.members(s).cloned().collect(),
                position: s.book.position.clone(),
                width,
                galley,
                detail: detail.into(),
            });
            let last = self.labels.len() - 1;
            self.labels.swap(idx, last);
        }
        let row = &self.labels[idx];
        (row.galley.clone(), row.detail.clone())
    }

    pub fn button(
        &mut self,
        ui: &Ui,
        action: MarkerButton,
        compact: bool,
        cap: f32,
    ) -> Arc<Galley> {
        self.buttons[action as usize]
            .get_or_insert_with(|| {
                let (text, size) = match action {
                    MarkerButton::Add => ("+", kit::size::BODY),
                    MarkerButton::Cancel if compact => (tr!("Cancel"), kit::size::CAPTION),
                    MarkerButton::Close if compact => (tr!("Close"), kit::size::CAPTION),
                    _ => (action.hint(), kit::size::SUBHEADLINE),
                };
                kit::galley_fitted(
                    ui,
                    text,
                    size,
                    kit::MEDIUM,
                    Color32::PLACEHOLDER,
                    cap * 0.42,
                )
            })
            .clone()
    }

    /// The warning also covers a market order with no price and an order
    /// outside the current zoom. The only associated action is a fresh read.
    pub fn unresolved(&mut self, ui: &mut Ui, s: &Snapshot, plot: Rect, actions: &mut Vec<Action>) {
        let enabled = matches!(s.state, State::Ready | State::ReadOnly(_));
        let g = self.check.get_or_insert_with(|| {
            let text = if enabled {
                format!("{}  ·  {}", tr!("Unconfirmed"), tr!("Check"))
            } else {
                tr!("Unconfirmed").to_owned()
            };
            kit::galley(
                ui,
                &text,
                kit::size::SUBHEADLINE,
                kit::MEDIUM,
                Color32::PLACEHOLDER,
                220.,
            )
        });
        let rect = Rect::from_min_size(plot.left_top() + vec2(3., 1.), vec2(g.size().x + 14., 20.));
        let p = ui.painter_at(plot);
        p.rect_filled(rect, 4., theme::floating());
        p.rect_stroke(
            rect,
            4.,
            Stroke::new(1., kit::RED),
            egui::StrokeKind::Inside,
        );
        p.galley(rect.center() - g.size() / 2., g.clone(), kit::RED);
        let response = ui.interact(
            rect.intersect(plot),
            ui.scope_id().with("ibkr_unconfirmed"),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if enabled && explicit(&response) {
            actions.push(Action::Check(s.book.clone()));
        }
        if response.hovered() {
            response.on_hover_text(issue(Issue::Unconfirmed));
        }
    }
}

fn describe(line: &Line, s: &Snapshot, compact: bool) -> (String, String) {
    let price = line.price;
    let p = &s.book.position;
    let currency = &s.market.contract.currency;
    let env = labels::environment(s);
    let ca = if s.market.contract.listing == Listing::Canadian {
        "CA · "
    } else {
        ""
    };
    let (mut label, mut detail) = match line.source {
        Source::Draft => {
            let label = format!("{} {} @ {price}", tr!("DRAFT"), labels::role(line.role));
            let detail = format!("{label}\n{}", tr!("Shift+drag to move linked exits"));
            (label, detail)
        }
        Source::Position => {
            let cover = if p.committed() > p.held.abs() {
                format!("{}/{}!", p.committed(), p.held.abs())
            } else {
                format!("{}/{}", p.protected, p.held.abs())
            };
            let side = if p.held > Number::ZERO {
                tr!("Long")
            } else {
                tr!("Short")
            };
            let mut detail = format!("{ca}{env} · {side} {} @ {price}", p.held.abs());
            if let Some(v) = &p.pnl {
                let _ = write!(detail, " · {:+} {currency}", v.value);
            }
            let _ = write!(detail, " · {} {cover}", tr!("Protected"));
            let label = if compact {
                format!("{ca}{:+} · {cover}", p.held)
            } else {
                detail.clone()
            };
            let _ = write!(detail, "\n{}", labels::clock(s, p.at));
            if let Some(v) = &p.pnl {
                let _ = write!(detail, " · P&L {}", labels::clock(s, v.at));
            }
            (label, detail)
        }
        Source::Working(_) if !line.others.is_empty() => {
            let mut detail = String::new();
            let (mut lo, mut hi, mut qty) = (price, price, Some(Number::ZERO));
            for leg in line.members(s) {
                let p = leg.terms.price().unwrap_or(price);
                lo = lo.min(p);
                hi = hi.max(p);
                qty = qty.and_then(|n| n.checked_add(leg.total.checked_sub(leg.filled)?));
                let _ = writeln!(
                    detail,
                    "#{} · {} / {} · {} · {} · {} · {}",
                    leg.permanent_id,
                    leg.filled,
                    leg.total,
                    labels::terms(leg.terms),
                    leg.route,
                    labels::session(leg.session),
                    labels::clock(s, leg.at)
                );
            }
            let range = if lo == hi {
                lo.to_string()
            } else {
                format!("{lo}–{hi}")
            };
            let amount = labels::number(qty);
            let name = labels::role(line.role);
            let full = format!("{ca}{env} · {name} TRAIL · {amount} @ {range}");
            let label = if compact {
                format!("{name} {amount} @ {range}")
            } else {
                full.clone()
            };
            (label, format!("{full}\n{detail}"))
        }
        Source::Working(i) => {
            let o = &s.book.orders[i];
            let name = if o.owner {
                labels::role(o.role)
            } else {
                format!("EXT {}", labels::kind(o.terms.kind))
            };
            let remaining = labels::number(o.total.checked_sub(o.filled));
            let mut detail = format!(
                "{ca}{env} · {name} · {} {remaining} @ {price}",
                labels::side(o.side)
            );
            if o.owner
                && matches!(o.role, Role::Target(_) | Role::Stop(_) | Role::Master)
                && (p.held > Number::ZERO) == (o.side == Side::Sell)
                && !p.held.is_zero()
                && let Some(avg) = p.average.filter(|n| valid_price(*n))
                && let Some(n) = o.total.checked_sub(o.filled).and_then(whole)
                && let Some(pnl) = s.market.contract.value(
                    if o.side == Side::Sell {
                        price - avg
                    } else {
                        avg - price
                    },
                    n,
                )
            {
                let _ = write!(detail, " · {pnl:+} {currency}");
            }
            let mut label = if compact {
                format!("{ca}{name} {remaining} @ {price}")
            } else {
                detail.clone()
            };
            if o.status != Status::Working {
                label = if compact {
                    labels::status(o.status).to_owned()
                } else {
                    format!("{} · {label}", labels::status(o.status))
                };
            }
            let _ = write!(
                detail,
                "\n#{} · {} · {} · {} · {}\n{} · {} / {} · {}",
                o.permanent_id,
                labels::terms(o.terms),
                o.route,
                labels::duration(s, o.tif),
                labels::session(o.session),
                labels::status(o.status),
                o.filled,
                o.total,
                labels::clock(s, o.at)
            );
            if let Some(next) = o.proposed {
                let _ = write!(detail, "\n{} @ {next}", tr!("Change pending"));
            }
            (label, detail)
        }
    };
    let status = match s.state {
        State::Lost(_) => tr!("Offline"),
        State::Loading => tr!("Syncing"),
        _ => "",
    };
    if !status.is_empty() {
        label = format!("{status} · {label}");
        detail = format!("{status} · {detail}");
    }
    (label, detail)
}
