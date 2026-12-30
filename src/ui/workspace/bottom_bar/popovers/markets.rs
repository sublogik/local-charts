use super::*;
use crate::model::bottom_bar::range::DAY_MS;
use local_charts_calendar::Importance;

pub(super) fn calendar(ui: &mut Ui, data: &Snapshot) -> Option<Action> {
    let mut action = None;
    let releases = data.calendar.as_ref()?;
    if data.calendar_loading {
        hint(ui, tr!("Loading…"));
    } else if data.calendar_error {
        hint(ui, tr!("Could not load events."));
    } else if let Some((next, rest)) = releases.split_first() {
        let local = next.at_ms + timezone::effective_offset_secs(next.at_ms) * 1000;
        let (y, m, d) = civil_from_days(local.div_euclid(DAY_MS));
        let impact = match next.importance {
            Importance::High => tr!("High"),
            Importance::Medium => tr!("Medium"),
            Importance::Low => tr!("Low"),
            Importance::None => "—",
        };
        line(ui, &datetime::date(y, m, d), impact);
        ui.label(kit::text(
            format!("{}  {}", next.country.to_uppercase(), next.name),
            kit::size::BODY + 2.,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        line(
            ui,
            &crate::ui::calendar::panel::time_of(next),
            &duration(next.at_ms - data.now),
        );
        kit::card_frame(false).show(ui, |ui| {
            ui.columns(3, |cols| {
                for (col, (label, value)) in cols.iter_mut().zip([
                    (tr!("Actual"), next.actual),
                    (tr!("Forecast"), next.forecast),
                    (tr!("Prior"), next.prior),
                ]) {
                    hint(col, label);
                    col.label(next.figure(value));
                }
            });
        });
        for e in rest.iter().take(4) {
            line(
                ui,
                &kit::time_text::date_time_text(e.at_ms, timezone::effective_offset_secs(e.at_ms)),
                &e.name,
            );
        }
    } else {
        hint(ui, tr!("No events"));
    }
    kit::menu_separator(ui);
    let mut lead = if data.reminders.enabled {
        data.reminders.lead_minutes
    } else {
        0
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!("Remind me"));
        kit::segmented(
            ui,
            ui.scope_id().with("remind"),
            &[(0, tr!("Off")), (5, "5m"), (15, "15m"), (30, "30m")],
            &mut lead,
        );
    });
    let mut next = data.reminders.clone();
    next.enabled = lead > 0;
    if next.enabled {
        next.lead_minutes = lead;
        kit::switch_row(ui, tr!("High impact only"), &mut next.high_only);
    }
    if next != data.reminders {
        action = Some(Action::Remind(next));
    }
    if link(ui, tr!("Open calendar")) {
        action = Some(Action::Calendar);
    }
    action
}

pub(super) fn quotes(
    ui: &mut Ui,
    state: &mut Details,
    data: &Snapshot,
    b: &Block,
) -> Option<Action> {
    let list = data.quotes.get(&b.id).map_or(&[][..], Vec::as_slice);
    let mut action = None;
    if let Some(stats) = data.lists_used.get(&b.id) {
        if stats.scanned && stats.at.is_none() {
            hint(ui, tr!("Run the screener to see movers for a large list."));
        } else {
            let n = stats.up + stats.down + stats.unchanged;
            line(ui, tr!("Coverage"), &format!("{n} / {}", stats.total));
            if let Some(at) = stats.at {
                line(
                    ui,
                    if stats.scanned {
                        tr!("Screener snapshot")
                    } else {
                        tr!("Oldest quote")
                    },
                    &kit::time_text::date_time_text(at, timezone::effective_offset_secs(at)),
                );
            }
            line(
                ui,
                tr!("Advances and declines"),
                &format!("↑ {}   ↓ {}   = {}", stats.up, stats.down, stats.unchanged),
            );
        }
        kit::menu_separator(ui);
    }
    if b.kind == Kind::Sectors {
        action = tray::markets::sectors(ui, list);
    }
    // Movers can change places between frames. Keep the chart button tied
    // to the instrument the person chose, even as the list reorders.
    if state
        .selected_quote
        .as_ref()
        .is_none_or(|(id, _)| *id != b.id)
    {
        state.selected_quote = list.first().map(|q| (b.id, q.instrument.clone()));
    }
    let chosen = state
        .selected_quote
        .as_ref()
        .and_then(|(_, selected)| list.iter().find(|q| q.instrument == *selected));
    if let Some(q) = chosen {
        let market = &q.instrument;
        line(
            ui,
            &market.source.display_symbol(&market.symbol),
            market.source.display_name(),
        );
        let direction = q.percent.map_or(0, |x| x.total_cmp(&0.) as i8);
        let color = ink(direction);
        ui.horizontal_wrapped(|ui| {
            ui.label(kit::text(
                quote_price(q),
                kit::size::TITLE2 + 4.,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.label(kit::text(
                quote_change(q, Change::Both),
                kit::size::BODY,
                kit::MEDIUM,
                color,
            ));
        });
        line(
            ui,
            &q.status(),
            &q.as_of.map_or("—".into(), |t| {
                kit::time_text::date_time_text(t, timezone::effective_offset_secs(t))
            }),
        );
        if q.spark.len() > 1 {
            let (r, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 65.), egui::Sense::hover());
            spark(ui, r.shrink(4.), &q.spark, color);
        }
    } else {
        hint(ui, tr!("No quote"));
    }
    if !list.is_empty() {
        kit::menu_separator(ui);
        for entry in list {
            let market = &entry.instrument;
            ui.horizontal(|ui| {
                let width = ui.available_width() - if b.kind == Kind::Quotes { 32. } else { 0. };
                ui.allocate_ui(vec2(width, kit::MENU_ROW_HEIGHT), |ui| {
                    let numbers = format!(
                        "{}  {}",
                        quote_price(entry),
                        quote_change(entry, Change::Percent)
                    );
                    let symbol = market.source.display_symbol(&market.symbol);
                    let title = if !entry.live() {
                        format!("{} · {}", symbol, entry.status())
                    } else {
                        symbol
                    };
                    if row(
                        ui,
                        &title,
                        Some(&numbers),
                        chosen.is_some_and(|q| std::ptr::eq(entry, q)),
                    ) {
                        state.selected_quote = Some((b.id, market.clone()));
                    }
                });
                if b.kind == Kind::Quotes
                    && icons::button(ui, Icon::Xmark, 14., theme::text_secondary(), tr!("Remove"))
                        .clicked()
                {
                    action = Some(Action::Unpin(b.id, market.clone()));
                }
            });
        }
        kit::menu_separator(ui);
        if let Some(q) = chosen
            && button(ui, tr!("Open chart"))
        {
            action = Some(Action::OpenChart(q.instrument.clone()));
        }
    }
    if link(
        ui,
        if b.kind == Kind::Quotes {
            tr!("Choose quotes")
        } else {
            tr!("Options")
        },
    ) {
        action = Some(Action::Edit(b.id));
    }
    action
}
