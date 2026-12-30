use super::*;

impl Ticket {
    /// Embed in the eye button. The plot menu uses the very same choices.
    pub fn visibility_menu(
        &mut self,
        ui: &mut Ui,
        response: &egui::Response,
        s: &Snapshot,
    ) -> Vec<Action> {
        let mut actions = vec![];
        if !s.privacy && !matches!(s.state, State::Off | State::Asleep) {
            let labels = visibility_labels();
            kit::fitted_menu(ui, response, egui::RectAlign::BOTTOM_END, &labels, |ui| {
                visibility_rows(ui, &mut self.visibility, &labels, &mut actions);
            });
        }
        actions
    }

    /// Pass the plot's captured native price, not a converted axis label or
    /// the pointer's location after the menu has opened.
    pub fn context_menu(
        &mut self,
        ui: &mut Ui,
        response: &egui::Response,
        s: &Snapshot,
        native_price: f64,
    ) -> Vec<Action> {
        self.sync(s);
        if matches!(s.state, State::Off | State::Asleep) || s.privacy {
            return vec![];
        }
        if response.secondary_clicked() {
            let price = s
                .market
                .routes
                .first()
                .and_then(|r| landing(&r.bands, native_price));
            self.overlay.context = Some((s.market.clone(), price));
        } else if !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response)) {
            self.overlay.context = None;
            return vec![];
        }
        let Some((market, p)) = self.overlay.context.clone() else {
            return vec![];
        };
        let mut actions = vec![];
        let types = [
            (Side::Buy, Kind::Limit),
            (Side::Sell, Kind::Limit),
            (Side::Buy, Kind::Stop),
            (Side::Sell, Kind::Stop),
        ];
        let price = labels::number(p);
        let labels = types.map(|(side, kind)| {
            format!(
                "IBKR {} · {} {} @ {price}",
                labels::environment(s),
                labels::side(side),
                labels::kind(kind)
            )
        });
        let menu = visibility_labels();
        let mut rows = labels
            .iter()
            .map(|l| (l.as_str(), None))
            .collect::<Vec<_>>();
        rows.push((menu[0], None));
        kit::fitted_context_menu(ui, response, &rows, |ui| {
            for ((side, kind), label) in types.into_iter().zip(&labels) {
                let enabled = p.is_some()
                    && s.writable(false).is_ok()
                    && !s.synthetic
                    && market == s.market
                    && market.routes.first().is_some_and(|r| {
                        market.allows(r, kind, Tif::Day, Session::Regular).is_ok()
                    });
                if kit::menu_item(ui, Icon::ArrowLeftRight, label, enabled, false)
                    && let Some(p) = p
                {
                    let mut fields = Fields {
                        kind,
                        ..Default::default()
                    };
                    if kind.limit() {
                        fields.limit = p.to_string();
                    } else {
                        fields.trigger = p.to_string();
                    }
                    self.load(
                        s,
                        Draft {
                            side,
                            fields,
                            ..Default::default()
                        },
                    );
                    actions.push(Action::OpenTicket);
                    ui.close();
                }
            }
            kit::menu_separator(ui);
            kit::menu_submenu(ui, kit::MenuRow::new(menu[0]), 0., |ui| {
                kit::menu_fit(ui, &menu);
                visibility_rows(ui, &mut self.visibility, &menu, &mut actions);
            });
        });
        actions
    }
}

fn visibility_labels() -> [&'static str; 9] {
    [
        tr!("Trading on chart"),
        tr!("Positions"),
        tr!("Entry orders"),
        tr!("Stop losses"),
        tr!("Take profits"),
        tr!("Past trades"),
        tr!("Quick buttons"),
        tr!("Show quick buttons on all charts"),
        tr!("Hide quick buttons on all charts"),
    ]
}

fn visibility_rows(ui: &mut Ui, v: &mut Visibility, labels: &[&str; 9], actions: &mut Vec<Action>) {
    egui::ScrollArea::vertical()
        .max_height(ui.ctx().content_rect().height() - 18.)
        .show(ui, |ui| {
            for (i, (label, on)) in labels
                .iter()
                .zip([
                    &mut v.enabled,
                    &mut v.position,
                    &mut v.entries,
                    &mut v.stops,
                    &mut v.targets,
                    &mut v.trades,
                    &mut v.quick,
                ])
                .enumerate()
            {
                if kit::menu_row(
                    ui,
                    kit::MenuRow {
                        checked: *on,
                        ..kit::MenuRow::new(label)
                    },
                )
                .clicked()
                {
                    *on = !*on;
                }
                if i == 0 || i == 5 {
                    kit::menu_separator(ui);
                }
            }
            for (label, on) in [(labels[7], true), (labels[8], false)] {
                if kit::menu_item(ui, Icon::Eye, label, true, false) {
                    v.quick = on;
                    actions.push(Action::ShowQuickEverywhere(on));
                    ui.close();
                }
            }
        });
}
