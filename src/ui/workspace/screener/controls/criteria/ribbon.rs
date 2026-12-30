//! A single home for applied rules. The rail is only for finding a preset or
//! field. Selecting the field name opens the editor, selecting a single amount
//! edits it in place, and the small cross removes just that instance.
use super::*;

struct Item {
    id: Metric,
    rule: Rule,
    label: String,
    amount: String,
    unit: ProximityUnit,
    name_width: f32,
    amount_width: f32,
}

impl Item {
    fn width(&self) -> f32 {
        self.name_width + self.amount_width + 23.
    }
}

impl Desk {
    pub fn ribbon(&mut self, ui: &mut Ui, prefs: &mut Preferences, hidden: &mut bool) {
        let filters = prefs.filters();
        let mut active = filters.active(prefs.preset).collect::<Vec<_>>();
        active.sort_by_cached_key(|(id, r)| {
            let days = if id.months() {
                if r.interval == local_charts_market_core::screener::Interval::Week {
                    7
                } else {
                    30
                }
            } else {
                1
            };
            (
                name(*id).to_lowercase(),
                u32::from(r.period) * days,
                r.interval,
            )
        });
        let items = active
            .into_iter()
            .map(|(id, r)| {
                let mut label = title(id, r);
                let mode = match id {
                    MaDistance => filters.ma_proximity(r.period),
                    MaSelected => {
                        let group = filters.ma_selection().unwrap_or_default();
                        label = format!("SMA · ≥{}/{}", group.required(), group.mask.count_ones());
                        group.proximity
                    }
                    _ => MaProximity::default(),
                };
                match mode.side {
                    ProximitySide::Any => {}
                    ProximitySide::Above => label.push_str(" ↑"),
                    ProximitySide::Below => label.push_str(" ↓"),
                }
                let amount = limits(id, r, mode.unit);
                let name_width = size(ui, &label, 12.5, kit::REGULAR)
                    + size(ui, operator(r.comparison), 12.5, kit::MEDIUM)
                    + 15.;
                let amount_width = if self.quick.as_ref().is_some_and(|q| q.key == r.field(id)) {
                    80.
                } else {
                    (size(ui, &amount, 12.5, kit::MEDIUM) + 10.).max(26.)
                };
                Item {
                    id,
                    rule: r,
                    label,
                    amount,
                    unit: mode.unit,
                    name_width,
                    amount_width,
                }
            })
            .collect::<Vec<_>>();
        let fg = theme::text_primary();
        let gray = theme::text_secondary();
        let add_text = tr!("Add filter");
        let reset_text = tr!("Reset");
        let full = ui.available_width();
        let with_text = full > 630. || items.is_empty();
        let lead_width = if with_text {
            size(ui, add_text, 12.5, kit::MEDIUM) + 36.
        } else {
            30.
        };
        let reset_width = (size(ui, reset_text, 12., kit::MEDIUM) + 16.).min(88.);
        let space = (full - lead_width - reset_width - 42.).max(40.);
        // When two rows are needed, split near the middle instead of leaving
        // one condition stranded below. Keep both actions within reach. Docked beside
        // charts there may be room for neither half: they fill three rows then, and scroll
        // sideways in two where even that is too little, so the results keep their height.
        let total: f32 = items.iter().map(Item::width).sum();
        let widest = items.iter().map(Item::width).fold(0., f32::max);
        let rows = items.iter().fold((1, 0.), |(rows, x), item| {
            if x > 0. && x + item.width() > space {
                (rows + 1, item.width())
            } else {
                (rows, x + item.width())
            }
        });
        let fill = total / 2. + widest / 2. > space && rows.0 <= 3;
        let mut x = 0.;
        let mut line = 0;
        let mut positions = Vec::with_capacity(items.len());
        for item in &items {
            let next = if fill {
                x > 0. && x + item.width() > space
            } else {
                line == 0 && x > 0. && total > space && 2. * x + item.width() >= total
            };
            if next {
                line += 1;
                x = 0.;
            }
            positions.push((x, line));
            x += item.width();
        }
        let width = positions
            .iter()
            .zip(&items)
            .map(|((x, _), v)| x + v.width())
            .fold(space, f32::max);
        let height = 42. + line as f32 * 32.;
        let row = strip(ui, height);
        let y = row.top() + 20.;
        let add = hit(
            ui,
            at(row.left() + 12., y, lead_width, 29.),
            "add-top",
            add_text,
        )
        .on_hover_text(add_text);
        hover(ui, &add);
        icon(ui, add.rect.left() + 14., y, 15., Icon::Plus, fg);
        if with_text {
            ma::label(
                ui,
                add.rect.with_min_x(add.rect.left() + 27.),
                add_text,
                false,
                fg,
                12.5,
                kit::MEDIUM,
            );
        }
        if add.clicked() {
            *hidden = false;
            self.find_filter();
        }
        let reset = hit(
            ui,
            at(row.right() - 12. - reset_width, y, reset_width, 29.),
            "restore",
            reset_text,
        );
        let changed = filters != prefs.preset.defaults();
        hover(ui, &reset);
        ma::label(
            ui,
            reset.rect.shrink2(vec2(7., 0.)),
            reset_text,
            true,
            if changed || reset.hovered() { fg } else { gray },
            12.,
            kit::MEDIUM,
        );
        if reset.clicked() {
            prefs.set_filters(prefs.preset.defaults());
            self.draft = None;
            self.quick = None;
        }
        let clip = Rect::from_min_size(pos2(add.rect.right() + 9., row.top()), vec2(space, height));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(clip));
        child.set_clip_rect(child.clip_rect().intersect(clip));
        let list = egui::ScrollArea::horizontal()
            .id_salt("active-filters")
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                let area = ui
                    .allocate_exact_size(vec2(width, height - 4.), Sense::hover())
                    .0;
                for (item, (x, line)) in items.iter().zip(positions) {
                    let y = area.top() + 20. + 32. * line as f32;
                    let rect = at(area.left() + x, y, item.width(), 28.);
                    if x > 0. {
                        divider(ui, rect.left(), y);
                    }
                    self.active_item(ui, prefs, hidden, item, rect);
                }
            });
        let view = list.inner_rect;
        let beyond = kit::scroll::Beyond::of(
            list.state.clamped_offset().x,
            list.content_size.x,
            view.width(),
        );
        kit::scroll::fade_sides(ui.painter(), view, theme::background(), beyond);
        rule(ui, row);
    }

    fn active_item(
        &mut self,
        ui: &mut Ui,
        prefs: &mut Preferences,
        hidden: &mut bool,
        item: &Item,
        rect: Rect,
    ) {
        let id = item.id;
        let r = item.rule;
        let key = r.field(id);
        let y = rect.center().y;
        let name_rect = rect.with_max_x(rect.left() + item.name_width);
        let edit = at(name_rect.right(), y, item.amount_width, 26.);
        let gray = theme::text_secondary();
        let fg = theme::text_primary();
        let by_name = hit(ui, name_rect, ("active", key), &item.label);
        hover(ui, &by_name);
        if id == MaSelected
            && by_name.hovered()
            && let Some(group) = prefs.filters().ma_selection()
        {
            let names = (0..12)
                .filter(|i| group.mask & (1 << i) != 0)
                .map(ma::name)
                .collect::<Vec<_>>();
            by_name
                .clone()
                .on_hover_text(format!("{}\n{}", name(id), names.join(" · ")));
        }
        if by_name.clicked() {
            *hidden = false;
            self.open_rule(prefs, id, Some(r));
        }
        let selected = self.draft.as_ref().is_some_and(|d| d.original == Some(key));
        let color = if by_name.hovered() || selected {
            fg
        } else {
            gray
        };
        ma::label(
            ui,
            name_rect.with_min_x(rect.left() + 8.),
            &item.label,
            false,
            color,
            12.5,
            kit::REGULAR,
        );
        ma::label(
            ui,
            name_rect,
            operator(r.comparison),
            true,
            gray,
            12.5,
            kit::MEDIUM,
        );
        if let Some(q) = &mut self.quick
            && q.key == key
        {
            if q.edit(ui, prefs, self.daily, r, edit) {
                self.quick = None;
            }
        } else {
            let amount = hit(ui, edit, ("active-value", key), &item.amount);
            hover(ui, &amount);
            if amount.clicked() {
                if r.comparison == Between || matches!(id, Candle | CrossSma | CrossEma) {
                    *hidden = false;
                    self.open_rule(prefs, id, Some(r));
                } else {
                    self.draft = None;
                    self.quick = Some(Quick {
                        id,
                        key,
                        unit: item.unit,
                        value: item.amount.clone(),
                        focus: true,
                    });
                    ui.ctx().request_repaint();
                }
            }
            ma::label(
                ui,
                edit.with_min_x(edit.left() + 5.),
                &item.amount,
                false,
                fg,
                12.5,
                kit::MEDIUM,
            );
        }
        let remove = hit(
            ui,
            at(edit.right(), y, 20., 24.),
            ("remove", key),
            tr!("Remove"),
        )
        .on_hover_text(tr!("Remove"));
        hover(ui, &remove);
        icon(
            ui,
            remove.rect.center().x,
            y,
            11.,
            Icon::Xmark,
            if remove.hovered() { fg } else { gray },
        );
        if remove.clicked() {
            apply(prefs, self.daily, id, Some(key), None);
            self.draft = None;
            self.quick = None;
        }
    }
}
