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

fn buttons(ui: &mut Ui, leg: &Leg, enabled: bool) -> Option<i32> {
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
            change = Some(delta);
        }
    }
    change
}

/// Keep every remove button reachable. If all pills would not fit, name
/// every leg in a fitted picker and put its controls beside the selection.
pub(super) fn draw(
    ui: &mut Ui,
    area: Rect,
    basket: &mut Basket,
    current: &mut usize,
    enabled: bool,
) -> bool {
    let mut row = strip(ui, area.shrink2(vec2(5., 0.)), "legs");
    row.spacing_mut().item_spacing.x = 2.;
    let mut edit = None;
    let legs = basket.legs();
    let names = legs.iter().map(name).collect::<Vec<_>>();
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
            .x + 76.
        })
        .sum::<f32>();
    if width > row.available_width() {
        *current = (*current).min(legs.len() - 1);
        let count = format!("{}/{}", *current + 1, legs.len());
        let (counter, _) = row.allocate_exact_size(vec2(32., 22.), Sense::hover());
        label(
            &row,
            counter,
            &count,
            Align::Min,
            size::SUBHEADLINE,
            theme::text_secondary(),
        );
        let picker_width = (row.available_width() - 66.).min(224.);
        let r = kit::picker_trigger(
            &mut row,
            picker_width,
            24.,
            Some(&names[*current]),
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
                                checked: i == *current,
                                ..kit::MenuRow::new(text)
                            },
                        )
                        .clicked()
                        {
                            *current = i;
                            ui.close();
                        }
                    }
                });
        });
        r.on_hover_text(legs[*current].contract.local_symbol.as_ref());
        edit = buttons(&mut row, &legs[*current], enabled).map(|d| (*current, d));
    } else {
        for (i, (leg, name)) in legs.iter().zip(&names).enumerate() {
            let color = if leg.quantity > 0 {
                theme::up()
            } else {
                theme::down()
            };
            row.label(kit::text(name, size::SUBHEADLINE, kit::REGULAR, color))
                .on_hover_text(leg.contract.local_symbol.as_ref());
            if let Some(delta) = buttons(&mut row, leg, enabled) {
                edit = Some((i, delta));
            }
            row.add_space(8.);
        }
    }
    if let Some((i, delta)) = edit {
        if delta == 0 {
            basket.remove(i);
        } else {
            let c = legs[i].contract.clone();
            basket.adjust(&c, delta);
        }
        return true;
    }
    false
}
