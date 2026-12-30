use super::*;

impl Ladder {
    pub(super) fn chip(
        &mut self,
        ui: &Ui,
        r: Rect,
        s: &Snapshot<'_>,
        cells: &mut Cells,
        o: Working,
        count: usize,
        actions: &mut Vec<Action>,
    ) {
        let ink = if !o.confirmed {
            Ink::Alert
        } else if o.client != 4320 {
            Ink::Soft
        } else if o.side == Side::Bid {
            Ink::Buy
        } else {
            Ink::Sell
        };
        ui.painter()
            .rect_filled(r.shrink(1.), 3., theme::with_alpha(ink.color(), 0.16));
        cells.put(
            ui,
            r,
            Value::Order(o.role, o.remaining.into(), count),
            ink,
            Align2::CENTER_CENTER,
            SMALL,
        );
        let key = (
            "working",
            s.generation,
            s.account,
            s.market.contract.conid,
            s.revision,
            o.permanent_id,
            o.price,
        );
        let response = ui.interact(r, ui.scope_id().with(key), Sense::click_and_drag());
        if response.hovered() {
            response.clone().on_hover_text(format!(
                "{} @ {} · {}",
                amount(o.remaining),
                price(o.price, 2),
                clock(o.at)
            ));
        }
        if count == 1
            && panel_pressed(ui, &response)
            && s.owned(&o)
            && let Ok(seen) = s.entry()
        {
            self.drag = Some((response.id, seen, o));
        }
        if !response.secondary_clicked()
            && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response))
        {
            return;
        }
        let (Some(grid), Ok(seen)) = (s.grid, s.seen()) else {
            return;
        };
        let group = GROUPS[self.settings.zoom];
        let here = grid.bucket(o.price, o.side, group);
        let orders: Vec<_> = s
            .orders
            .iter()
            .filter(|order| {
                order.side == o.side
                    && grid.bucket(order.price, o.side, group) == here
                    && s.owned(order)
            })
            .collect();
        if orders.is_empty() {
            return;
        }
        let captions: Vec<_> = orders
            .iter()
            .map(|o| {
                format!(
                    "{} @ {} · #{}",
                    amount(o.remaining),
                    price(o.price, 2),
                    o.permanent_id
                )
            })
            .collect();
        let labels = [tr!("Edit order"), tr!("Cancel order")];
        let rows: Vec<_> = captions
            .iter()
            .flat_map(|caption| labels.map(|label| (label, Some(caption.as_str()))))
            .collect();
        kit::fitted_context_menu(ui, &response, &rows, |ui| {
            for (o, caption) in orders.iter().zip(&captions) {
                for (i, label) in labels.into_iter().enumerate() {
                    let enabled = i == 1 || s.entry().is_ok();
                    let item = kit::MenuRow {
                        enabled,
                        shortcut: Some(caption),
                        destructive: i == 1,
                        ..kit::MenuRow::new(label)
                    };
                    let choice = kit::menu_row(ui, item);
                    if enabled && pressed(ui, &choice) {
                        self.menu = Some((i, seen.clone(), **o));
                    }
                    if enabled
                        && clicked(ui, &choice)
                        && let Some((action, previous, order)) = self.menu.take()
                        && order == **o
                        && action == i
                        && previous.same_account_read(&seen)
                    {
                        actions.push(if i == 0 {
                            Action::Edit {
                                seen: previous,
                                order: **o,
                                to: None,
                            }
                        } else {
                            Action::ReviewCancel {
                                seen: previous,
                                orders: vec![**o],
                            }
                        });
                        ui.close();
                    }
                }
            }
        });
    }
}
