use super::*;

fn name(leg: &Leg) -> String {
    let c = &leg.contract;
    let strike = if c.strike.fract() == 0. {
        format!("{:.0}", c.strike)
    } else {
        price(c.strike)
    };
    let side = if c.right == Right::Call { "C" } else { "P" };
    format!(
        "{:+}  {}  {strike}{side}",
        leg.quantity,
        words::date(c.expiry.day)
    )
}

fn short_name(leg: &Leg, s: &Snapshot) -> String {
    let c = &leg.contract;
    let strike = if c.strike.fract() == 0. {
        format!("{:.0}", c.strike)
    } else {
        price(c.strike)
    };
    let side = if c.right == Right::Call { "C" } else { "P" };
    let mid = s
        .quote(c)
        .and_then(|q| q.mid().or(q.data[Column::Last]))
        .map(|f| format!(" @{}", price(f.value)))
        .unwrap_or_default();
    format!("{} {strike}{side}{mid}", words::date(c.expiry.day))
}

#[derive(Clone, Copy)]
enum LegEdit {
    Delta(i32),
    Remove,
    Flip,
    NudgeStrike(isize),
}

fn buttons(ui: &mut Ui, leg: &Leg, enabled: bool) -> Option<LegEdit> {
    let mut change = None;
    let id = kit::child_button_id(ui.scope_id(), leg.contract.id);
    for (delta, icon, hint) in [
        (-1, Icon::Minus, tr!("Decrease ratio")),
        (1, Icon::Plus, tr!("Increase ratio")),
        (0, Icon::Xmark, tr!("Remove")),
    ] {
        let (_, rect) = ui.allocate_space(vec2(18., 22.));
        let ok = enabled && (leg.quantity + delta).unsigned_abs() <= 999;
        if kit::hover_button(
            ui,
            rect,
            kit::child_button_id(id, delta),
            icon,
            hint,
            true,
            ok,
        )
        .clicked()
        {
            change = Some(if delta == 0 {
                LegEdit::Remove
            } else {
                LegEdit::Delta(delta)
            });
        }
    }
    change
}

/// Keep every remove button reachable. If all pills would not fit, name
/// every leg in a fitted picker and put its controls beside the selection.
pub(super) fn draw(
    ui: &mut Ui,
    area: Rect,
    sel: &mut Selection,
    s: &Snapshot,
    enabled: bool,
) -> bool {
    let analysis = s.mode == PanelMode::Analysis;
    let mut row = strip(ui, area.shrink2(vec2(5., 0.)), "legs");
    row.spacing_mut().item_spacing.x = 2.;
    let mut edit: Option<(usize, LegEdit)> = None;
    let legs = sel.basket.legs();
    let names: Vec<String> = if analysis {
        legs.iter().map(|leg| short_name(leg, s)).collect()
    } else {
        legs.iter().map(name).collect()
    };
    let extra = if analysis { 116. } else { 76. };
    let width = names
        .iter()
        .map(|n| {
            kit::galley(
                &row,
                n,
                size::SUBHEADLINE,
                kit::REGULAR,
                theme::text_primary(),
                f32::INFINITY,
            )
            .size()
            .x + extra
        })
        .sum::<f32>();
    if width > row.available_width() {
        sel.selected_leg = sel.selected_leg.min(legs.len() - 1);
        let idx = sel.selected_leg;
        let count = format!("{}/{}", idx + 1, legs.len());
        let (counter, _) = row.allocate_exact_size(vec2(32., 22.), Sense::hover());
        label(
            &row,
            counter,
            &count,
            Align::Min,
            size::SUBHEADLINE,
            theme::text_secondary(),
        );
        let picker_width = (row.available_width() - if analysis { 94. } else { 66. }).min(224.);
        let r = kit::picker_trigger(
            &mut row,
            picker_width,
            24.,
            Some(&names[idx]),
            "",
            true,
        );
        kit::fitted_menu(&row, &r, egui::RectAlign::TOP_START, &names, |ui| {
            egui::ScrollArea::vertical()
                .max_height(kit::MENU_MAX_HEIGHT)
                .show(ui, |ui| {
                    for (i, text) in names.iter().enumerate() {
                        if kit::menu_row(
                            ui,
                            kit::MenuRow {
                                checked: i == idx,
                                ..kit::MenuRow::new(text)
                            },
                        )
                        .clicked()
                        {
                            sel.selected_leg = i;
                            ui.close();
                        }
                    }
                });
        });
        r.on_hover_text(legs[idx].contract.local_symbol.as_ref());
        if analysis && side_badge(&mut row, &legs[idx], enabled).clicked() {
            edit = Some((idx, LegEdit::Flip));
        }
        if let Some(d) = buttons(&mut row, &legs[idx], enabled) {
            edit = Some((idx, d));
        }
    } else {
        for (i, (leg, text)) in legs.iter().zip(&names).enumerate() {
            let color = if leg.quantity > 0 {
                theme::up()
            } else {
                theme::down()
            };
            if analysis {
                if side_badge(&mut row, leg, enabled).clicked() {
                    edit = Some((i, LegEdit::Flip));
                }
                row.label(kit::text(
                    text,
                    size::SUBHEADLINE,
                    kit::REGULAR,
                    theme::text_primary(),
                ))
                .on_hover_text(leg.contract.local_symbol.as_ref());
                let id = kit::child_button_id(row.scope_id(), ("nudge", leg.contract.id));
                let (_, down_r) = row.allocate_space(vec2(16., 20.));
                if kit::hover_button(
                    &mut row,
                    down_r,
                    kit::child_button_id(id, -1),
                    Icon::ChevronLeft,
                    tr!("Strike down"),
                    true,
                    enabled,
                )
                .clicked()
                {
                    edit = Some((i, LegEdit::NudgeStrike(-1)));
                }
                let (_, up_r) = row.allocate_space(vec2(16., 20.));
                if kit::hover_button(
                    &mut row,
                    up_r,
                    kit::child_button_id(id, 1),
                    Icon::ChevronRight,
                    tr!("Strike up"),
                    true,
                    enabled,
                )
                .clicked()
                {
                    edit = Some((i, LegEdit::NudgeStrike(1)));
                }
            } else {
                row.label(kit::text(text, size::SUBHEADLINE, kit::REGULAR, color))
                    .on_hover_text(leg.contract.local_symbol.as_ref());
            }
            if let Some(delta) = buttons(&mut row, leg, enabled) {
                edit = Some((i, delta));
            }
            row.add_space(6.);
        }
    }
    if let Some((i, action)) = edit {
        sel.record_basket();
        match action {
            LegEdit::Remove => sel.basket.remove(i),
            LegEdit::Flip => sel.basket.flip(i),
            LegEdit::NudgeStrike(delta) => {
                sel.basket.nudge_leg_strike(s, i, delta);
            }
            LegEdit::Delta(delta) => {
                let c = sel.basket.legs()[i].contract.clone();
                sel.basket.adjust(&c, delta);
            }
        }
        return true;
    }
    false
}

/// Clickable `B 1` / `S 1` muted green/red badge that flips Buy ↔ Sell on click.
fn side_badge(ui: &mut Ui, leg: &Leg, enabled: bool) -> Response {
    let text = if leg.quantity > 0 {
        format!("B {}", leg.quantity)
    } else {
        format!("S {}", leg.quantity.abs())
    };
    let color = if leg.quantity > 0 {
        theme::up()
    } else {
        theme::down()
    };
    let w = (kit::galley(ui, &text, size::CAPTION, kit::MEDIUM, color, f32::INFINITY)
        .size()
        .x + 10.)
        .max(26.);
    let (rect, resp) = ui.allocate_exact_size(
        vec2(w, 18.),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    ui.painter().rect_filled(
        rect,
        4.,
        theme::with_alpha(color, if resp.hovered() && enabled { 0.28 } else { 0.16 }),
    );
    ui.painter().rect_stroke(
        rect,
        4.,
        (1., theme::with_alpha(color, 0.5)),
        egui::StrokeKind::Inside,
    );
    label(ui, rect, &text, Align::Center, size::CAPTION, color);
    resp.on_hover_text(tr!("Click to flip Buy / Sell"))
}
