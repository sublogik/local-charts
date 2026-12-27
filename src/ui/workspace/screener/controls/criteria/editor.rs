//! No keystroke in this panel changes a live filter. Apply commits the draft.
use super::*;
pub(in crate::ui::workspace::screener::controls) fn caption_line(ui: &mut Ui, s: &str) {
    let row = strip(ui, 28.);
    ma::label(ui, row, s, false, theme::text_secondary(), 12., kit::MEDIUM);
}
pub(in crate::ui::workspace::screener::controls) fn input(ui: &mut Ui, key: &str, v: &mut String) {
    let id = ui.scope_id().with(key);
    let focused = ui.memory(|m| m.has_focus(id));
    kit::field_frame(focused).show(ui, |ui| {
        kit::plain_field(ui, id, v, "", 13., kit::MEDIUM, ui.available_width());
    });
    ui.add_space(9.);
}
pub(in crate::ui::workspace::screener::controls) fn menu(
    ui: &mut Ui,
    key: &str,
    labels: &[&str],
    current: usize,
) -> Option<usize> {
    let row = strip(ui, 32.);
    ui.painter().rect_stroke(
        row,
        5.,
        Stroke::new(1., theme::ink(48)),
        egui::StrokeKind::Inside,
    );
    let selected = select(ui, row, key, labels, current, false, None);
    ui.add_space(9.);
    selected
}

use local_charts_market_core::screener::Interval;

fn line(ui: &Ui, r: Rect) {
    ui.painter()
        .hline(r.x_range(), r.bottom(), Stroke::new(1., theme::ink(24)));
}
fn field_row(ui: &mut Ui, key: &str, label: &str, min_control: f32) -> Rect {
    let row = strip(ui, 46.);
    line(ui, row);
    let w = size(ui, label, 13., kit::REGULAR).min((row.width() - min_control - 10.).max(30.));
    let l = row.with_max_x(row.left() + w);
    let text = kit::galley_fitted(ui, label, 13., kit::REGULAR, theme::text_secondary(), w);
    if text.elided {
        ui.interact(l, ui.scope_id().with(("description", key)), Sense::hover())
            .on_hover_text(label);
    }
    ui.painter().galley(
        pos2(l.left(), l.center().y - text.size().y * 0.5),
        text,
        theme::text_secondary(),
    );
    row.with_min_x(l.right() + 9.)
}
fn choose(ui: &mut Ui, key: &str, label: &str, items: &[&str], which: usize) -> Option<usize> {
    let width = size(ui, items[which], 13., kit::MEDIUM) + 26.;
    let r = field_row(ui, key, label, width.min(137.));
    let response = hit(ui, r, key, items[which]);
    let text = kit::galley_fitted(
        ui,
        items[which],
        13.,
        kit::MEDIUM,
        theme::text_primary(),
        (r.width() - 22.).max(1.),
    );
    let text_x = r.right() - 21. - text.size().x;
    let ink = if response.hovered() {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    icon(
        ui,
        r.right() - 6.,
        r.center().y,
        12.,
        Icon::ChevronDown,
        ink,
    );
    if response.hovered() || response.has_focus() {
        ui.painter()
            .hline(text_x..=r.right(), r.bottom(), Stroke::new(1., ink));
    }
    ui.painter().galley(
        pos2(text_x, r.center().y - text.size().y / 2.),
        text,
        theme::text_primary(),
    );
    let width = kit::menu_width_for(ui, items, 156.).min(312.);
    let popup = egui::Popup::menu(&response)
        .align(egui::RectAlign::BOTTOM_END)
        .frame(kit::menu_frame())
        .width(width);
    let mut choice = None;
    kit::show_popup(&response, popup, |ui| {
        ui.set_min_width(width - kit::MENU_FRAME_MARGIN);
        egui::ScrollArea::vertical()
            .max_height(kit::MENU_MAX_HEIGHT)
            .show(ui, |ui| {
                for (index, item) in items.iter().enumerate() {
                    if kit::menu_item_marked(ui, Icon::Check, item, index == which) {
                        choice = Some(index);
                        ui.close();
                    }
                }
            });
    });
    choice
}
fn number(ui: &mut Ui, r: Rect, key: &str, label: &str, v: &mut String, center: bool) -> Response {
    let id = ui.scope_id().with(key);
    let area = r.shrink2(vec2(0., 6.));
    let mut field = ui.new_child(egui::UiBuilder::new().max_rect(area));
    field.set_clip_rect(ui.clip_rect().intersect(area));
    let response = field.add(
        kit::TextEdit::singleline(v)
            .frame(egui::Frame::NONE)
            .id(id)
            .margin(egui::Margin::ZERO)
            .font(egui::FontId::proportional(14.))
            .align(if center {
                egui::Align2::CENTER_CENTER
            } else {
                egui::Align2::RIGHT_CENTER
            })
            .min_size(area.size())
            .char_limit(32)
            .desired_width(area.width()),
    );
    if response.gained_focus() {
        use egui::text::{CCursor, CCursorRange};
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(v.chars().count()),
        )));
        state.store(ui.ctx(), id);
    }
    if response.has_focus() || response.hovered() {
        ui.painter().hline(
            r.x_range(),
            r.bottom(),
            Stroke::new(
                1.,
                if response.has_focus() {
                    theme::text_primary()
                } else {
                    theme::text_secondary()
                },
            ),
        );
    }
    crate::ui::accessibility::label(response, label)
}
fn amount_field(ui: &mut Ui, key: &str, label: &str, v: &mut String) {
    let rect = field_row(ui, key, label, 116.);
    let edit = at(rect.right() - 18., rect.center().y, 22., 28.);
    let pencil = hit(ui, edit, ("edit", key), tr!("Edit"));
    let response = number(ui, rect.with_max_x(edit.left() - 4.), key, label, v, false);
    icon(
        ui,
        edit.center().x,
        edit.center().y,
        12.,
        Icon::Pencil,
        if pencil.hovered() {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    if pencil.clicked() {
        response.request_focus();
    }
}
fn stepper(ui: &mut Ui, label: &str, v: &mut String, max: u16) {
    let r = field_row(ui, "length", label, 102.);
    let y = r.center().y;
    let plus = at(r.right() - 20., y, 24., 28.);
    let minus = at(plus.left() - 72., y, 24., 28.);
    let entry = r.with_min_x(minus.right()).with_max_x(plus.left());
    number(ui, entry, "period", label, v, true);
    let n = v.trim().parse::<u16>().ok();
    for (i, rect, what, action) in [
        (0, minus, Icon::Minus, tr!("Decrease")),
        (1, plus, Icon::Plus, tr!("Increase")),
    ] {
        let available = n.is_none_or(|n| if i == 0 { n > 1 } else { n < max });
        let response = hit(ui, rect, ("change", i), action).on_hover_text(action);
        let color = if !available {
            theme::text_tertiary()
        } else if response.hovered() {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        if available {
            hover(ui, &response);
        }
        icon(ui, rect.center().x, rect.center().y, 13., what, color);
        if response.clicked() && available {
            let n = n.unwrap_or(1);
            *v = (if i == 0 {
                n.saturating_sub(1)
            } else {
                n.saturating_add(1)
            })
            .clamp(1, max)
            .to_string()
        }
    }
}
fn help(ui: &mut Ui, text: &str) {
    ui.add_space(14.);
    ui.add(egui::Label::new(kit::text(text, 12.5, kit::REGULAR, theme::text_secondary())).wrap());
}

fn controls(ui: &mut Ui, d: &mut Draft, floor: bool) -> Option<Rule> {
    let id = d.id;
    if id.statement() {
        let names = [
            tr!("Latest"),
            tr!("Annual"),
            tr!("Quarterly"),
            tr!("Semiannual"),
            tr!("TTM"),
        ];
        let offset = usize::from(matches!(id, Growth(_)));
        let current = usize::from(d.rule.period).clamp(offset, 4);
        d.rule.period = current as u16;
        if let Some(i) = choose(
            ui,
            "report",
            tr!("Period"),
            &names[offset..],
            current - offset,
        ) {
            d.rule.period = (i + offset) as u16;
        }
    }
    if id.intervals() {
        let frames = [Interval::Day, Interval::Week, Interval::Month];
        let labels = [tr!("Daily"), tr!("Weekly"), tr!("Monthly")];
        let which = frames
            .iter()
            .position(|v| *v == d.rule.interval)
            .unwrap_or(0);
        if let Some(i) = choose(ui, "interval", tr!("Interval"), &labels, which) {
            d.rule.interval = frames[i];
        }
    }
    if id.months() {
        let mut labels = Performance::LABELS.to_vec();
        labels.push(tr!("Custom"));
        let custom = labels.len() - 1;
        let selected = if d.custom_horizon {
            custom
        } else {
            Performance::index(d.rule).unwrap_or(custom)
        };
        if let Some(index) = choose(ui, "horizon", tr!("Period"), &labels, selected) {
            d.custom_horizon = index == custom;
            if let Some(&months) = Performance::MONTHS.get(index) {
                d.rule.interval = if months == 0 {
                    Interval::Week
                } else {
                    Interval::Day
                };
                d.rule.period = months.max(1);
                d.period = d.rule.period.to_string();
            }
        }
        if d.custom_horizon {
            let weekly = d.rule.interval == Interval::Week;
            if let Some(i) = choose(
                ui,
                "duration-unit",
                tr!("Interval"),
                &[tr!("Weeks"), tr!("Months")],
                usize::from(!weekly),
            ) {
                d.rule.interval = if i == 0 {
                    Interval::Week
                } else {
                    Interval::Day
                };
            }
            stepper(
                ui,
                tr!("Length"),
                &mut d.period,
                if d.rule.interval == Interval::Week {
                    260
                } else {
                    60
                },
            );
        }
    } else if id.days() {
        stepper(
            ui,
            if id == Adr {
                tr!("Trading days")
            } else {
                tr!("Length")
            },
            &mut d.period,
            250,
        );
    }
    if id == MaDistance {
        let names = (0..12).map(ma::name).collect::<Vec<_>>();
        if let Some(i) = choose(
            ui,
            "length",
            "SMA",
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
            usize::from(d.rule.period).min(11),
        ) {
            d.rule.period = i as u16;
        }
        let unit_idx = usize::from(d.proximity.unit == ProximityUnit::Dollars);
        if let Some(i) = choose(ui, "proximity-unit", tr!("Unit"), &["%", "$"], unit_idx) {
            d.proximity.unit = if i == 0 {
                ProximityUnit::Percent
            } else {
                ProximityUnit::Dollars
            };
        }
        let side_idx = match d.proximity.side {
            ProximitySide::Any => 0,
            ProximitySide::Above => 1,
            ProximitySide::Below => 2,
        };
        if let Some(i) = choose(
            ui,
            "proximity-side",
            tr!("Side"),
            &[tr!("Either side"), tr!("Above"), tr!("Below")],
            side_idx,
        ) {
            d.proximity.side = match i {
                1 => ProximitySide::Above,
                2 => ProximitySide::Below,
                _ => ProximitySide::Any,
            };
        }
    }
    let cross = matches!(id, CrossSma | CrossEma);
    if id == Candle {
        let patterns = local_charts_market_core::screener::PATTERNS;
        if let Some(i) = choose(
            ui,
            "pattern",
            tr!("Pattern"),
            patterns,
            usize::from(d.rule.period).min(patterns.len() - 1),
        ) {
            d.rule.period = i as u16;
        }
    } else if cross {
        let names = [tr!("Crossing up"), tr!("Crossing down")];
        if let Some(i) = choose(
            ui,
            "direction",
            tr!("Condition"),
            &names,
            usize::from(d.rule.comparison == Below),
        ) {
            d.rule.comparison = if i == 0 { Above } else { Below };
        }
    } else {
        if floor {
            d.rule.comparison = AtLeast;
        } else {
            let ops = [AtLeast, Above, AtMost, Below, Between];
            let labels = [
                tr!("At least"),
                tr!("Above"),
                tr!("At most"),
                tr!("Below"),
                tr!("Between"),
            ];
            let index = ops
                .iter()
                .position(|&op| op == d.rule.comparison)
                .unwrap_or(0);
            if let Some(i) = choose(ui, "operator", tr!("Condition"), &labels, index) {
                d.rule.comparison = ops[i];
            }
        }
        let pair = d.rule.comparison == Between;
        amount_field(
            ui,
            "value",
            if pair || floor {
                tr!("Minimum")
            } else {
                tr!("Value")
            },
            &mut d.value,
        );
        if pair {
            amount_field(ui, "limit", tr!("Maximum"), &mut d.upper);
        }
    }
    let mut r = d.rule;
    if id.days() || id.months() {
        r.period = d.period.trim().parse().unwrap_or(0);
    }
    let next = normalized(id, r, &d.value, &d.upper).filter(|r| !floor || r.value > 0.);
    if next.is_none() {
        ui.add_space(16.);
        let error = if id.days() && !(1..=250).contains(&r.period) {
            format!("{}   1 – 250", tr!("Length"))
        } else if id.months()
            && (r.period == 0
                || r.period
                    > if r.interval == Interval::Week {
                        260
                    } else {
                        60
                    })
        {
            if r.interval == Interval::Week {
                format!("{}   1 – 260", tr!("Weeks"))
            } else {
                format!("{}   1 – 60", tr!("Months"))
            }
        } else {
            tr!("Invalid value").into()
        };
        ui.add(egui::Label::new(kit::text(&error, 12.5, kit::MEDIUM, kit::ORANGE)).wrap());
    }
    match id {
        Adr => help(
            ui,
            tr!("Average high-to-low range as a percentage of each day’s low."),
        ),
        MaDistance => help(
            ui,
            tr!("Measures the gap above or below the selected moving average."),
        ),
        MarketCap | Turnover => help(
            ui,
            tr!("Bare numbers are in millions of USD. You can also enter 500K, 300M or 1.5B."),
        ),
        AverageVolume | Volume | PreVolume | PostVolume => {
            help(ui, "500K = 500,000   ·   2M = 2,000,000")
        }
        _ if id.financial() => help(
            ui,
            tr!(
                "Uses SEC filings. Set an SEC contact in Market Data before running this filter. Some valuations also need Alpaca corporate actions."
            ),
        ),
        _ => {}
    }
    next
}
fn action(ui: &Ui, rect: Rect, key: &str, label: &str, primary: bool, enabled: bool) -> bool {
    let button = hit(ui, rect, key, label);
    let fg = theme::text_primary();
    let hover = enabled && (button.hovered() || button.has_focus());
    if primary {
        let color = if !enabled {
            theme::ink(30)
        } else if hover {
            fg.lerp_to_gamma(theme::background(), 0.15)
        } else {
            fg
        };
        ui.painter().rect_filled(rect, 5., color);
    }
    let ink = if !enabled {
        theme::text_tertiary()
    } else if primary {
        theme::background()
    } else if hover {
        fg
    } else {
        theme::text_secondary()
    };
    let text = kit::galley_fitted(
        ui,
        label,
        13.,
        if primary { kit::SEMIBOLD } else { kit::MEDIUM },
        ink,
        rect.width() - 8.,
    );
    ui.painter()
        .galley(rect.center() - text.size() * 0.5, text, ink);
    enabled && button.clicked()
}
pub(super) fn show(ui: &mut Ui, prefs: &mut Preferences, rect: Rect, d: &mut Draft) -> bool {
    let id = d.id;
    let fg = theme::text_primary();
    let gray = theme::text_secondary();
    let filters = prefs.filters();
    let active = d.original.is_some();
    ui.painter().rect_filled(rect, 0., theme::floating());
    for x in [rect.left(), rect.right()] {
        ui.painter()
            .vline(x, rect.y_range(), Stroke::new(1., theme::ink(27)));
    }
    let ui = &mut ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("criterion", id, d.original))
            .max_rect(rect),
    );
    ui.set_clip_rect(ui.clip_rect().intersect(rect));
    let head = strip(ui, 60.).shrink2(vec2(18., 0.));
    let close = hit(
        ui,
        at(head.right() - 22., head.center().y, 26., 28.),
        "discard",
        tr!("Close"),
    );
    hover(ui, &close);
    icon(
        ui,
        close.rect.center().x,
        close.rect.center().y,
        15.,
        Icon::Xmark,
        gray,
    );
    if close.clicked() {
        return true;
    }
    let name = match id {
        Adr => tr!("Average daily range"),
        Atr => tr!("Average true range"),
        Rsi => tr!("Relative strength index"),
        _ => name(id),
    };
    let title = if matches!(id, Growth(_)) {
        format!("{name} YoY")
    } else {
        name.to_string()
    };
    let text = kit::galley_fitted(ui, &title, 16., kit::SEMIBOLD, fg, head.width() - 31.);
    if text.elided {
        ui.interact(
            head.with_max_x(close.rect.left()),
            ui.scope_id().with("title"),
            Sense::hover(),
        )
        .on_hover_text(&title);
    }
    ui.painter().galley(
        pos2(head.left(), head.center().y - text.size().y * 0.5),
        text,
        fg,
    );
    let main = ui.available_rect_before_wrap();
    let foot = main.with_min_y(main.bottom() - 66.);
    let body = main.with_max_y(foot.top()).shrink2(vec2(18., 0.));
    let floor = id == MarketCap && !prefs.using_list();
    let content = &mut ui.new_child(egui::UiBuilder::new().max_rect(body));
    content.set_clip_rect(ui.clip_rect().intersect(body));
    let rule = egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .id_salt("edit-rule")
        .show(content, |ui| {
            let next = controls(ui, d, floor);
            let conflict = next.is_some_and(|n| {
                Some(n.field(id)) != d.original && filters.contains(prefs.preset, n.field(id))
            });
            if conflict {
                help(
                    ui,
                    tr!("This period is already in use. Choose a different period or interval."),
                );
            }
            if active
                && id.repeatable()
                && let Some(other) = d.sibling(&filters, prefs.preset)
            {
                ui.add_space(14.);
                let r = strip(ui, 32.);
                let response = hit(ui, r, "duplicate-filter", tr!("Add another copy"));
                hover(ui, &response);
                icon(ui, r.left() + 10., r.center().y, 14., Icon::Plus, fg);
                ma::label(
                    ui,
                    r.with_min_x(r.left() + 26.),
                    tr!("Add another copy"),
                    false,
                    fg,
                    12.5,
                    kit::MEDIUM,
                );
                if response.clicked() {
                    d.original = None;
                    d.rule = other;
                    d.custom_horizon = id.months() && Performance::index(other).is_none();
                    d.period = other.period.to_string();
                    ui.ctx().request_repaint();
                    return None;
                }
            }
            next.filter(|_| !conflict)
        })
        .inner;
    ui.painter()
        .hline(foot.x_range(), foot.top(), Stroke::new(1., theme::ink(24)));
    let row = foot.shrink2(vec2(16., 16.));
    let y = row.center().y;
    let apply_w =
        (size(ui, tr!("Apply"), 13., kit::SEMIBOLD) + 34.).clamp(78., (row.width() * 0.4).max(78.));
    let apply_r = at(row.right() - apply_w, y, apply_w, 33.);
    let cancel_w = (size(ui, tr!("Cancel"), 13., kit::MEDIUM) + 20.).min(row.width() * 0.32);
    let cancel = at(apply_r.left() - cancel_w - 8., y, cancel_w, 33.);
    if action(
        ui,
        apply_r,
        "commit-rule",
        tr!("Apply"),
        true,
        rule.is_some(),
    ) && let Some(r) = rule
    {
        apply_with_proximity(
            prefs,
            id,
            d.original,
            Some(r),
            (id == MaDistance).then_some(d.proximity),
        );
        return true;
    }
    if action(ui, cancel, "cancel-rule", tr!("Cancel"), false, true) {
        return true;
    }
    if active {
        let area = row
            .with_max_x(cancel.left() - 7.)
            .with_min_x(row.left() - 4.);
        let remove = hit(ui, area, "remove-rule", tr!("Remove")).on_hover_text(tr!("Remove"));
        let ink = if remove.hovered() {
            theme::down()
        } else {
            gray
        };
        icon(ui, area.left() + 10., y, 14., Icon::Trash, ink);
        if area.width() > 64. {
            ma::label(
                ui,
                area.with_min_x(area.left() + 23.),
                tr!("Remove"),
                false,
                ink,
                12.5,
                kit::MEDIUM,
            );
        }
        if remove.clicked() {
            apply(prefs, id, d.original, None);
            return true;
        }
    }
    false
}
