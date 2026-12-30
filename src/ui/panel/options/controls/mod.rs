use super::*;
mod filters;
mod status;
#[derive(Default, Clone, Copy)]
pub(super) enum Filter {
    #[default]
    Menu,
    Strikes,
    Exchange,
    Columns,
}

fn menu_list(ui: &Ui, pinned: f32) -> egui::ScrollArea {
    // A popup that changes page inherits its old height for a frame.
    // Size from the window so the scroll area can grow on the new page.
    let limit = (ui.ctx().content_rect().height() - 20. - pinned)
        .clamp(kit::MENU_ROW_HEIGHT, kit::MENU_MAX_HEIGHT);
    let h = (limit / kit::MENU_ROW_HEIGHT).floor() * kit::MENU_ROW_HEIGHT;
    egui::ScrollArea::vertical()
        .min_scrolled_height(h)
        .max_height(h)
}

impl OptionChain {
    pub(super) fn controls(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        area: &mut Rect,
        actions: &mut Vec<Action>,
    ) -> Rect {
        let small = area.width() < 420.;
        let busy = matches!(s.state, State::Loading) && !self.selection.paused;
        let top = take(area, 30.).shrink2(vec2(5., 0.));
        let mut bar = strip(ui, top, "expiry");
        let symbol = &s.underlying.symbol;
        let spot = s
            .spot_price()
            .map_or_else(|| "—".to_owned(), |spot| price(spot.value));
        let mut value = format!("{symbol}   {spot} {}", s.underlying.currency);
        if !small && let Some(change) = s.change_pct {
            value.push_str(&format!("  {:+.2}%", change.value));
        }
        let natural = kit::galley(
            &bar,
            &value,
            size::CALLOUT,
            kit::REGULAR,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x;
        let symbol_width = (natural + 8.).min(if small {
            top.width() * 0.48
        } else {
            (top.width() * 0.48).min(300.)
        });
        let (rect, resp) = bar.allocate_exact_size(vec2(symbol_width, 26.), Sense::click());
        if resp.clicked()
            && !self.selection.paused
            && !matches!(s.state, State::Asleep | State::Lost(_))
        {
            self.selection.first = None;
        }
        label(
            &bar,
            rect,
            &value,
            Align::Min,
            size::CALLOUT,
            theme::text_primary(),
        );
        resp.on_hover_ui(|ui| {
            ui.label(&value);
            ui.label(tr!("Center on spot (C)"));
            ui.label(format!(
                "{} · {}",
                words::feed(s.spot_feed),
                clock(s.spot_price().map(|p| p.at_ms))
            ));
            if let Some(change) = s.change_pct {
                ui.label(format!(
                    "{:+.2}% · {}",
                    change.value,
                    clock(Some(change.at_ms))
                ));
            }
        });
        if busy {
            let (_, rect) = bar.allocate_space(vec2(12., 12.));
            kit::loading::LoadingIndicator::new()
                .size(12.)
                .paint_at(&bar, rect);
        }
        let enabled = !self.selection.paused && !matches!(s.state, State::Asleep | State::Lost(_));
        expiry_strip(&mut bar, &mut self.selection, s, enabled);
        let line = take(area, 30.).shrink2(vec2(4., 0.));
        let mut bar = strip(ui, line, "filters");
        bar.spacing_mut().item_spacing.x = if small { 2. } else { 5. };
        let mut sides = [
            kit::Segment::new(Sides::Calls, tr!("Calls")),
            kit::Segment::new(Sides::Puts, tr!("Puts")),
            kit::Segment::new(Sides::Both, tr!("Both")),
        ];
        if !small {
            sides.swap(1, 2);
        }
        let choices = &sides[..if small { 2 } else { 3 }];
        let id = bar.scope_id().with("sides");
        let short =
            kit::segments_width(&bar, choices) > line.width() - if small { 205. } else { 234. };
        let compact = [
            kit::Segment::new(Sides::Calls, "C").tooltip(tr!("Calls")),
            kit::Segment::new(Sides::Both, "C/P").tooltip(tr!("Both")),
            kit::Segment::new(Sides::Puts, "P").tooltip(tr!("Puts")),
        ];
        let pair = [compact[0], compact[2]];
        let choices: &[_] = if !short {
            choices
        } else if small {
            &pair
        } else {
            &compact
        };
        if let Some(side) = kit::segments(&mut bar, id, choices, self.sides, enabled) {
            self.selection.sides = side;
        }
        let wide = bar.available_width() > 525.;
        if small {
            filters::compact(
                &mut bar,
                &mut self.filters,
                &mut self.selection,
                s,
                enabled,
                area.width(),
            );
        } else {
            filters::strikes(&mut bar, &mut self.selection, enabled, wide);
            filters::route(&mut bar, &mut self.selection, s, enabled, wide);
        }
        if !small && icon(&mut bar, Icon::Target, tr!("Center on spot (C)"), enabled).clicked() {
            self.selection.first = None;
        }
        if (if wide {
            kit::push_button(&mut bar, Some(Icon::Layers), tr!("Strategy"), enabled)
        } else {
            icon(&mut bar, Icon::Layers, tr!("Strategy"), enabled)
        })
        .clicked()
        {
            self.selection.builder = !self.selection.builder;
        }
        let pause = if self.selection.paused {
            (Icon::PlayFill, tr!("Resume"))
        } else {
            (Icon::PauseFill, tr!("Pause"))
        };
        if icon(&mut bar, pause.0, pause.1, true).clicked() {
            self.selection.paused = !self.selection.paused;
        }
        if !small {
            filters::columns(
                &mut bar,
                &mut self.selection,
                wide,
                area.width(),
                table::timed(s),
            );
        }
        status::notice(ui, s, area, self.selection.paused, actions);
        bar.available_rect_before_wrap()
    }
}

pub(super) fn wants_menu(ui: &Ui, r: &Response) -> bool {
    r.clicked() || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(r))
}

fn expiry_strip(ui: &mut Ui, sel: &mut Selection, s: &Snapshot, enabled: bool) {
    let width = ui.available_width().clamp(35., 198.);
    let current = sel.expiry.as_ref().map(|e| {
        let full = words::expiry(s, e);
        let natural = kit::galley(
            ui,
            &full,
            size::BODY,
            kit::REGULAR,
            theme::text_primary(),
            f32::INFINITY,
        );
        if natural.size().x > width - 30. {
            words::date_and_days(s, e)
        } else {
            full
        }
    });
    let response = kit::picker_trigger(
        ui,
        width,
        24.,
        current.as_deref(),
        tr!("Expiration"),
        enabled && current.is_some(),
    );
    if enabled && current.is_some() && wants_menu(ui, &response) {
        let dates = sel
            .expiry
            .as_ref()
            .map(|e| s.dates(&e.series))
            .unwrap_or_default();
        let labels = dates
            .iter()
            .map(|e| kit::time_text::date_text(e.day * 86_400_000))
            .collect::<Vec<_>>();
        kit::fitted_menu(
            ui,
            &response,
            egui::RectAlign::BOTTOM_START,
            &labels,
            |ui| {
                menu_list(ui, 0.).show(ui, |ui| {
                    for (e, text) in dates.iter().zip(&labels) {
                        if marked(ui, text, sel.expiry.as_ref() == Some(e), true) {
                            sel.select(Some(e.clone()));
                            ui.close();
                        }
                    }
                });
            },
        );
    }
    if let Some(e) = sel.expiry.as_ref() {
        expiry_hint(response, s, e);
    }
    if ui.available_width() > 118.
        && let Some(selected) = sel.expiry.clone()
    {
        egui::ScrollArea::horizontal()
            .id_salt("dates")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show_viewport(ui, |ui, visible| {
                let width = 138.;
                let origin = ui.max_rect().min;
                let dates = s.dates(&selected.series);
                let current = dates.binary_search_by_key(&selected.day, |e| e.day).ok();
                let count = dates.len() - usize::from(current.is_some());
                let first = (visible.left() / width).floor() as usize;
                let end = (visible.right() / width).ceil() as usize;
                for slot in first..count.min(end) {
                    let index = slot + usize::from(current.is_some_and(|i| slot >= i));
                    let e = &dates[index];
                    let x = slot as f32 * width;
                    let rect = Rect::from_min_size(origin + vec2(x, 2.), vec2(width - 4., 26.));
                    let r = ui.interact(
                        rect,
                        kit::child_button_id(ui.scope_id(), e.day),
                        if enabled {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    if r.hovered() {
                        ui.painter().rect_filled(rect, 5., theme::ink(14));
                    }
                    label(
                        ui,
                        rect,
                        &words::expiry(s, e),
                        Align::Center,
                        size::CALLOUT,
                        theme::text_secondary(),
                    );
                    if r.clicked() {
                        sel.select(Some(e.clone()));
                    }
                    expiry_hint(r, s, e);
                }
                ui.set_min_size(vec2(count as f32 * width, 26.));
            });
    }
}

fn expiry_hint(r: Response, s: &Snapshot, e: &Expiry) {
    r.on_hover_ui(|ui| {
        ui.label(kit::time_text::date_text(e.day * 86_400_000));
        if let Some(iv) = s.atm_iv(e) {
            ui.label(format!(
                "{} · {:.1}% · {}",
                tr!("Estimated IV at the nearest strike"),
                iv.value * 100.,
                clock(Some(iv.at_ms))
            ));
        }
        ui.label(format!("IBKR · {}", clock(s.catalog_ms)));
    });
}

fn marked(ui: &mut Ui, label: &str, checked: bool, enabled: bool) -> bool {
    kit::menu_row(
        ui,
        kit::MenuRow {
            checked,
            enabled,
            ..kit::MenuRow::new(label)
        },
    )
    .clicked()
        && enabled
}
