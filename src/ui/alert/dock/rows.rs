use super::{Action, Destination, Filter, List, Quote, Rule};
use crate::i18n::{tr, tr_n};
use crate::model::alert::{
    AlertCondition, AlertState, PriceAlert, health::Coverage, watch::Measure,
};
use crate::ui::{
    accessibility,
    alert::{center, monitor},
    icons::{self, Icon},
    kit::{self, Tone, size},
    theme,
};
use eframe::egui::{self, Color32, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

const HEIGHT: f32 = 49.;

impl Rule {
    fn widget_id(self, ui: &Ui, list: &List) -> egui::Id {
        match self {
            Self::Price { index, .. } => ui.scope_id().with(("dock-rule", list.prices[index].id)),
            Self::Script(index) => ui.scope_id().with(("dock-script", list.scripts[index].id)),
        }
    }
}

/// egui can only move between widgets it saw this frame. A neighbouring rule may
/// be just outside the virtual list, so reveal it before the next key arrives.
fn move_focus(ui: &Ui, list: &List, rows: &[Rule], index: usize, rect: Rect) {
    use kit::row_keys::Intent;
    if !kit::focus::chords_reach(ui)
        || kit::focus::any_menu_open(ui.ctx())
        || kit::popover::is_open(ui.ctx())
        || ui.input(|i| i.pointer.any_pressed())
    {
        return;
    }
    let Some(Intent::Move { down, .. }) = Intent::take(ui, false, false) else {
        return;
    };
    let next = if down {
        (index + 1).min(rows.len() - 1)
    } else {
        index.saturating_sub(1)
    };
    let id = rows[next].widget_id(ui, list);
    ui.memory_mut(|m| m.request_focus(id));
    let stride = HEIGHT + ui.spacing().item_spacing.y;
    ui.scroll_to_rect_animation(
        rect.translate(vec2(0., (next as f32 - index as f32) * stride)),
        None,
        egui::style::ScrollAnimation::none(),
    );
}

pub(super) fn show(
    ui: &mut Ui,
    list: &List,
    filter: Filter,
    now: i64,
    quote: &mut impl FnMut(&PriceAlert, bool) -> Option<Quote>,
) -> Option<Action> {
    let rows = list.rows(filter);
    let mut action = None;
    if rows.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.4).max(0.));
            ui.label(kit::text(
                tr!("No matches"),
                size::BODY,
                kit::MEDIUM,
                theme::text_secondary(),
            ));
        });
        return None;
    }
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 27.), Sense::hover());
    kit::panel_divider(ui);
    kit::scroll::keep_bars_visible(ui);
    let output = egui::ScrollArea::vertical()
        .id_salt(("alerts-list", filter))
        .auto_shrink([false, false])
        .show_rows(ui, HEIGHT, rows.len(), |ui, range| {
            let focused = ui.memory(|m| m.focused());
            for index in range {
                let row = rows[index];
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let id = row.widget_id(ui, list);
                if focused == Some(id) {
                    move_focus(ui, list, rows, index, rect);
                }
                let columns = Columns::new(rect);
                let cells = match row {
                    Rule::Price {
                        index,
                        coverage,
                        muted,
                    } => {
                        let alert = &list.prices[index];
                        // A narrow panel still needs the last price, but never its candles.
                        let price = quote(alert, columns.today.is_some());
                        Cells::price(alert, coverage, muted, now, price)
                    }
                    Rule::Script(index) => {
                        let script = &list.scripts[index];
                        Cells {
                            symbol: &script.symbol,
                            detail: script.name.clone(),
                            status: script.status,
                            status_icon: match script.state {
                                crate::model::alert::pine::PineAlertState::Paused => {
                                    Icon::PauseCircle
                                }
                                crate::model::alert::pine::PineAlertState::Triggered => {
                                    Icon::CheckCircle
                                }
                                _ => match script.tone {
                                    Tone::Good => Icon::Repeat,
                                    Tone::Bad => Icon::BellSlash,
                                    _ => Icon::Clock,
                                },
                            },
                            help: script.problem.as_deref().unwrap_or(&script.name),
                            tone: script.tone,
                            icon: Icon::AngleBrackets,
                            level: None,
                            last: None,
                            distance: None,
                            trail: Vec::new(),
                            target: None,
                            asset: None,
                            action: Action::Open(Destination::EditScript(script.id)),
                        }
                    }
                };
                if cells.paint(ui, id, rect, columns) {
                    action = Some(cells.action);
                }
            }
        });
    Columns::new(head.with_max_x(output.inner_rect.right())).header(ui);
    kit::scroll::fade_page(ui, &output, theme::chrome());
    action
}

struct Columns {
    name: Rect,
    today: Option<Rect>,
    last: Rect,
    level: Rect,
    status: Rect,
}

impl Columns {
    fn new(rect: Rect) -> Self {
        let padding = if rect.width() < 380. { 8. } else { 14. };
        let rect = rect.shrink2(vec2(padding, 0.));
        let w = rect.width();
        let today = w >= 360.;
        let status = rect.with_min_x(rect.right() - (w * 0.195).clamp(68., 112.));
        let price = if today { w * 0.173 } else { w * 0.225 };
        let level = rect.with_max_x(status.left() - 4.);
        let level = level.with_min_x(level.right() - price - 2.);
        let last = rect.with_max_x(level.left() - 4.);
        let last = last.with_min_x(last.right() - price + 2.);
        let today = today.then(|| {
            rect.with_max_x(last.left() - 4.)
                .with_min_x(last.left() - w * 0.184 - 4.)
        });
        let name = rect.with_max_x(today.unwrap_or(last).left() - 4.);
        Self {
            name,
            today,
            last,
            level,
            status,
        }
    }

    fn header(self, ui: &Ui) {
        let label = |rect: Rect, text, align| {
            cell(
                ui,
                rect,
                text,
                size::SUBHEADLINE,
                theme::text_secondary(),
                align,
            )
        };
        label(self.name, tr!("Symbol"), 0.);
        if let Some(rect) = self.today {
            label(rect, tr!("Today"), 0.5);
        }
        label(self.last, tr!("Last"), 1.);
        label(self.level, tr!("Level"), 1.);
        label(self.status, tr!("Status"), 1.);
    }
}

fn cell(ui: &Ui, rect: Rect, text: &str, size: f32, color: Color32, align: f32) {
    let width = rect.width().max(1.);
    let g = kit::galley_fitted(ui, text, size, kit::MEDIUM, color, width);
    let g = if g.size().y < 10. {
        kit::galley(ui, text, kit::size::SUBHEADLINE, kit::MEDIUM, color, width)
    } else {
        g
    };
    ui.painter_at(rect).galley(
        pos2(
            rect.left() + (width - g.size().x) * align,
            rect.center().y - g.size().y * 0.5,
        ),
        g,
        color,
    );
}

struct Cells<'a> {
    symbol: &'a str,
    detail: String,
    status: &'a str,
    status_icon: Icon,
    help: &'a str,
    tone: Tone,
    icon: Icon,
    asset: Option<&'a crate::model::alert::AlertAsset>,
    last: Option<String>,
    level: Option<String>,
    distance: Option<f64>,
    trail: Vec<f64>,
    target: Option<f64>,
    action: Action,
}

impl<'a> Cells<'a> {
    fn price(
        alert: &'a PriceAlert,
        coverage: Coverage,
        muted: bool,
        now: i64,
        quote: Option<Quote>,
    ) -> Self {
        let group = alert.watch.list.is_some();
        let (status, tone, help) = if alert.state == AlertState::Active && !muted {
            monitor::status(coverage)
        } else if alert.state == AlertState::Triggered {
            (
                tr!("Fired"),
                Tone::Neutral,
                tr!("Fired. Re-enable it to watch again."),
            )
        } else {
            center::status_here(alert, quote.is_some(), muted)
        };
        let status_icon = match alert.state {
            AlertState::Paused => Icon::PauseCircle,
            AlertState::Triggered => Icon::CheckCircle,
            _ => match monitor::price_group(coverage) {
                monitor::Group::Live => Icon::Waveform,
                monitor::Group::InTurn => Icon::Repeat,
                monitor::Group::Waiting => Icon::Clock,
                monitor::Group::Off => Icon::BellSlash,
            },
        };
        let symbol = if group {
            if alert.list_name.is_empty() {
                tr!("Watchlist")
            } else {
                &alert.list_name
            }
        } else {
            &alert.asset.symbol
        };
        let detail = match alert.watch.measure {
            Measure::Volume => tr!("Volume").to_owned(),
            Measure::Trend(_) => tr!("Trend line").to_owned(),
            Measure::Channel(_) => tr!("Channel").to_owned(),
            Measure::Fibonacci { .. } => tr!("Fibonacci level").to_owned(),
            Measure::Price => match alert.condition {
                AlertCondition::CrossesAbove { .. } => tr!("Above").to_owned(),
                AlertCondition::CrossesBelow { .. } => tr!("Below").to_owned(),
                _ => center::condition_chip(&alert.condition).1,
            },
        };
        let level = alert.level_at(now);
        let target = if group
            && matches!(
                alert.condition,
                AlertCondition::RisesBy { .. } | AlertCondition::FallsBy { .. }
            ) {
            Some(tr_n!(
                alert.members.len(),
                "{count} market",
                "{count} markets"
            ))
        } else {
            level.map(|v| {
                if group || alert.watch.measure == Measure::Volume {
                    v.to_string()
                } else {
                    alert.format_price(v)
                }
            })
        };
        let last = quote.as_ref().map(|q| q.last);
        let distance = level
            .zip(last)
            .map(|(t, p)| (t - p) / p.abs() * 100.)
            .filter(|p| p.is_finite());
        Self {
            symbol,
            detail,
            status,
            status_icon,
            help,
            tone,
            target: level.filter(|_| {
                matches!(
                    alert.watch.measure,
                    Measure::Price | Measure::Fibonacci { .. }
                )
            }),
            icon: if group { Icon::List } else { Icon::Bell },
            asset: (!group).then_some(&alert.asset),
            last: last.map(|p| alert.format_price(p)),
            level: target,
            distance,
            trail: quote.map_or_else(Vec::new, |q| q.trail),
            action: if alert.state == AlertState::Unsupported {
                Action::Open(Destination::All)
            } else {
                Action::Edit(alert.id)
            },
        }
    }

    fn paint(&self, ui: &Ui, id: egui::Id, rect: Rect, c: Columns) -> bool {
        let label = format!(
            "{} · {} · {} · {} · {}",
            self.symbol,
            self.detail,
            self.last.as_deref().unwrap_or("—"),
            self.level.as_deref().unwrap_or("—"),
            self.status
        );
        let response = accessibility::label(ui.interact(rect, id, Sense::click()), &label)
            .on_hover_text(format!("{label}\n{}", self.help));
        if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(rect, 0., theme::selected_tint(response.hovered()));
        }
        let primary = theme::text_primary();
        let secondary = theme::text_secondary();
        let mut name = c.name;
        if name.width() >= 82. {
            let logo =
                Rect::from_center_size(pos2(name.left() + 11., name.center().y), vec2(22., 22.));
            if let Some(asset) = self.asset {
                super::super::alert_icon(ui, logo, asset);
            } else {
                icons::paint(ui.painter(), logo, self.icon, secondary);
            }
            name.min.x += 28.;
        }
        let top = |r: Rect| r.with_max_y(r.center().y + 2.);
        let bottom = |r: Rect| r.with_min_y(r.center().y - 2.);
        cell(ui, top(name), self.symbol, size::BODY, primary, 0.);
        cell(
            ui,
            bottom(name),
            &self.detail,
            size::SUBHEADLINE,
            secondary,
            0.,
        );
        if let Some(rect) = c.today {
            if self.trail.len() > 1 {
                spark(ui, rect.shrink2(vec2(2., 9.)), &self.trail, self.target);
            } else {
                cell(ui, rect, "—", size::CALLOUT, secondary, 0.5);
            }
        }
        cell(
            ui,
            c.last,
            self.last.as_deref().unwrap_or("—"),
            size::CALLOUT,
            primary,
            1.,
        );
        let level = if self.distance.is_some() {
            top(c.level)
        } else {
            c.level
        };
        cell(
            ui,
            level,
            self.level.as_deref().unwrap_or("—"),
            size::CALLOUT,
            primary,
            1.,
        );
        if let Some(distance) = self.distance {
            let color = if distance > 0. {
                theme::up()
            } else if distance < 0. {
                theme::down()
            } else {
                secondary
            };
            cell(
                ui,
                bottom(c.level),
                &format!("{distance:+.2}%"),
                size::SUBHEADLINE,
                color,
                1.,
            );
        }
        let color = match self.tone {
            Tone::Warning | Tone::Bad => self.tone.text(),
            _ => secondary,
        };
        let status = kit::galley_rows(
            ui,
            self.status,
            size::SUBHEADLINE,
            kit::MEDIUM,
            color,
            c.status.width(),
            3,
        );
        let at = pos2(
            c.status.right() - status.size().x,
            c.status.center().y - status.size().y * 0.5,
        );
        if at.x - c.status.left() >= 17. {
            let icon =
                Rect::from_center_size(pos2(at.x - 10., c.status.center().y), vec2(12., 12.));
            icons::paint(ui.painter(), icon, self.status_icon, color);
        }
        ui.painter_at(c.status).galley(at, status, color);
        ui.painter()
            .hline(rect.x_range(), rect.bottom(), (1., theme::separator()));
        response.clicked()
    }
}

fn spark(ui: &Ui, rect: Rect, trail: &[f64], target: Option<f64>) {
    let color = if trail.last() >= trail.first() {
        theme::up()
    } else {
        theme::down()
    };
    let low = trail
        .iter()
        .copied()
        .chain(target)
        .fold(f64::INFINITY, f64::min);
    let high = trail
        .iter()
        .copied()
        .chain(target)
        .fold(f64::NEG_INFINITY, f64::max);
    let y = |price: f64| {
        if high > low {
            egui::lerp(rect.y_range(), ((high - price) / (high - low)) as f32)
        } else {
            rect.center().y
        }
    };
    if let Some(target) = target {
        let level = y(target);
        ui.painter().extend(Shape::dashed_line(
            &[pos2(rect.left(), level), pos2(rect.right(), level)],
            Stroke::new(1., theme::text_secondary()),
            3.,
            3.,
        ));
    }
    let line: Vec<_> = trail
        .iter()
        .enumerate()
        .map(|(i, &price)| {
            let time = i as f32 / (trail.len() - 1) as f32;
            pos2(egui::lerp(rect.x_range(), time), y(price))
        })
        .collect();
    if let Some(last) = line.last() {
        ui.painter().circle_filled(*last, 2., color);
    }
    ui.painter().add(Shape::line(line, Stroke::new(1.4, color)));
}
