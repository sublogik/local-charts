//! Single-line summaries and the taller, independently scrollable cards.
use super::super::{editor, news};
use super::*;

fn tall(k: Kind) -> bool {
    use Kind::*;
    matches!(
        k,
        Sectors | Holdings | Watchlist | Breadth | Quotes | Headlines | Positions
    )
}

pub(super) fn draw(
    ui: &mut Ui,
    state: &mut State,
    bar: &Bar,
    data: &Snapshot,
    overflow: &[&Block],
) -> Option<Action> {
    let full = data.tray.size == Size::Full;
    let hidden = |b: &Block| b.expanded_only || overflow.iter().any(|o| o.id == b.id);
    let enabled = bar
        .blocks
        .iter()
        .filter(|b| b.visible && (b.expanded_only || data.available(b.kind)));
    let mut blocks = enabled.clone().filter(|b| hidden(b)).collect::<Vec<_>>();
    // Keep the person's order. With nothing tall in overflow the tray can
    // still show the full list behind a one-line quote or movers summary.
    if blocks.is_empty() || (full && !blocks.iter().any(|b| tall(b.kind))) {
        blocks = enabled
            .clone()
            .filter(|b| hidden(b) || tall(b.kind))
            .collect();
    }
    if blocks.is_empty() || (full && !blocks.iter().any(|b| tall(b.kind))) {
        blocks = enabled.collect();
    }
    if blocks.is_empty() {
        return ui
            .centered_and_justified(|ui| {
                kit::push_button(ui, Some(Icon::Plus), tr!("Customize status bar"), true)
                    .clicked()
                    .then_some(Action::Edit(0))
            })
            .inner;
    }
    state
        .tray
        .cards
        .retain(|id, _| full && blocks.iter().any(|b| b.id == *id));
    if !full {
        return quick_lines(ui, state, bar, data, &blocks);
    }
    // Lead with the tall cards, then keep overflowed controls reachable.
    // A stable pass preserves the chosen order within each set.
    blocks.sort_by_key(|b| !tall(b.kind));
    let mut action = None;
    let rect = ui.max_rect();
    let groups = columns(&blocks, rect.width());
    let sum: f32 = groups.iter().map(|g| weight(g)).sum();
    let mut x = rect.left();
    for group in groups {
        let width = rect.width() * weight(group) / sum;
        if x > rect.left() {
            ui.painter()
                .vline(x, rect.y_range(), Stroke::new(1., theme::separator()));
        }
        let area = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()))
            .shrink2(vec2(10., 6.));
        let mut card = ui.new_child(UiBuilder::new().id_salt(group[0].id).max_rect(area));
        card.set_clip_rect(area.intersect(ui.clip_rect()));
        action = column(&mut card, state, bar, data, group).or(action);
        x += width;
    }
    action
}

fn quick_lines(
    ui: &mut Ui,
    state: &mut State,
    bar: &Bar,
    data: &Snapshot,
    blocks: &[&Block],
) -> Option<Action> {
    let split = data.tray.size == Size::Three && blocks.len() > 1;
    let per_row = if split {
        blocks.len().div_ceil(2)
    } else {
        blocks.len()
    };
    let rect = ui.max_rect();
    let h = rect.height() / if split { 2. } else { 1. };
    let mut action = None;
    for (i, chunk) in blocks.chunks(per_row).enumerate() {
        let row = Rect::from_min_size(rect.min + vec2(0., i as f32 * h), vec2(rect.width(), h));
        if i > 0 {
            ui.painter().hline(
                row.x_range(),
                row.top(),
                Stroke::new(1., theme::separator()),
            );
        }
        let mut line = ui.new_child(UiBuilder::new().id_salt(("line", i)).max_rect(row));
        line.set_clip_rect(row.intersect(ui.clip_rect()));
        let area = egui::ScrollArea::horizontal()
            .auto_shrink(false)
            .show(&mut line, |ui| {
                strip::quick(ui, Some(state), bar, data, chunk, h)
            });
        let beyond = kit::scroll::Beyond::of(
            area.state.clamped_offset().x,
            area.content_size.x,
            row.width(),
        );
        kit::scroll::fade_sides(ui.painter(), row, theme::chrome(), beyond);
        action = area.inner.or(action);
    }
    action
}

// Narrow windows group adjacent blocks as tabs. Where possible keep all
// four columns of a sector row and give the remaining cards equal room.
fn columns<'a>(blocks: &'a [&'a Block], width: f32) -> Vec<&'a [&'a Block]> {
    let first_funds = blocks[0].kind == Kind::Sectors;
    let room = width - if first_funds { 110. } else { 0. };
    let count = ((room / 245.).floor() as usize).clamp(1, blocks.len());
    let mut groups = Vec::with_capacity(count);
    let mut rest = blocks;
    for n in (1..=count).rev() {
        let len = if n > 1 && rest[0].kind == Kind::Sectors {
            1
        } else {
            // Leave an odd item at the end, so a pair of movers
            // and a pair of indices/news can stay adjacent.
            rest.len() / n
        };
        let (head, tail) = rest.split_at(len);
        groups.push(head);
        rest = tail;
    }
    groups
}

fn weight(group: &[&Block]) -> f32 {
    if group.iter().any(|b| b.kind == Kind::Sectors) {
        1.6
    } else if group.len() == 1 && group[0].kind == Kind::Headlines {
        1.28
    } else {
        1.
    }
}

pub(in super::super) fn quick_title<'a>(b: &Block, data: &'a Snapshot) -> Option<&'a str> {
    (!b.rotate && matches!(b.kind, Kind::Sectors | Kind::Watchlist | Kind::Holdings))
        .then(|| title(b, data, true))
}

fn title<'a>(b: &Block, data: &'a Snapshot, short: bool) -> &'a str {
    match b.kind {
        Kind::Holdings if short => tr!("Portfolio"),
        Kind::Watchlist => data
            .lists
            .iter()
            .find(|(id, _, _)| b.list.is_none_or(|v| *id == v))
            .map_or_else(|| labels::name(b.kind), |(_, name, _)| name.as_str()),
        Kind::Quotes
            if !b.picks.is_empty() && b.picks.iter().all(|i| i.source.is_index(&i.symbol)) =>
        {
            tr!("Indices")
        }
        _ => labels::name(b.kind),
    }
}

fn tabs(ui: &mut Ui, data: &Snapshot, group: &[&Block], current: &mut usize) {
    let buttons = group
        .iter()
        .enumerate()
        .map(|(i, b)| kit::Segment::new(i, title(b, data, true)))
        .collect::<Vec<_>>();
    if buttons.len() > 1 && kit::segments_width(ui, &buttons) <= ui.available_width() {
        if let Some(pick) = kit::segments(ui, ui.scope_id().with("tabs"), &buttons, *current, true)
        {
            *current = pick;
        }
        return;
    }
    if buttons.len() > 1 {
        for (icon, label, step) in [
            (Icon::ChevronLeft, tr!("Previous"), buttons.len() - 1),
            (Icon::ChevronRight, tr!("Next"), 1),
        ] {
            if icons::button(ui, icon, 22., theme::text_secondary(), label).clicked() {
                *current = (*current + step) % buttons.len();
            }
        }
    }
    let full_title = title(group[*current], data, false);
    let title = title(group[*current], data, group.len() > 1);
    ui.add(
        egui::Label::new(kit::text(
            title,
            kit::size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
        ))
        .truncate(),
    )
    .on_hover_text(full_title);
}

fn column(
    ui: &mut Ui,
    state: &mut State,
    bar: &Bar,
    data: &Snapshot,
    group: &[&Block],
) -> Option<Action> {
    let id = ui.scope_id().with("selected");
    let selected = if state
        .tray
        .reveal
        .is_some_and(|id| group.iter().any(|b| b.id == id))
    {
        state.tray.reveal.take()
    } else {
        ui.data(|d| d.get_temp::<u64>(id))
    };
    let mut current = group
        .iter()
        .position(|b| Some(b.id) == selected)
        .unwrap_or(0);
    let private = |b: &Block| {
        matches!(
            b.kind,
            Kind::Holdings | Kind::Positions | Kind::Portfolio | Kind::Profit
        )
    };
    let action = ui
        .horizontal(|ui| {
            let mut action = None;
            ui.spacing_mut().item_spacing.x = 2.;
            let controls = if group.iter().any(|b| private(b)) {
                52.
            } else {
                26.
            };
            let width = (ui.available_width() - controls).max(1.);
            ui.allocate_ui(vec2(width, 26.), |ui| {
                ui.set_min_width(width);
                tabs(ui, data, group, &mut current);
            });
            let b = group[current];
            if private(b) {
                let (icon, label) = if data.private {
                    (Icon::EyeSlash, tr!("Show figures"))
                } else {
                    (Icon::Eye, tr!("Hide figures"))
                };
                if icons::button(ui, icon, 22., theme::text_secondary(), label).clicked() {
                    action = Some(Action::SetPrivacy(!data.private));
                }
            }
            let options = icons::button(
                ui,
                Icon::Ellipsis,
                23.,
                theme::text_secondary(),
                tr!("Options"),
            );
            popovers::options(ui, &options, bar, b).or(action)
        })
        .inner;
    let b = group[current];
    ui.data_mut(|d| d.insert_temp(id, b.id));
    state.tray.show(b, b.picks.len());
    ui.spacing_mut().item_spacing.y = 4.;
    kit::scroll::keep_bars_visible(ui);
    let area = egui::ScrollArea::vertical()
        .id_salt(("card", b.id))
        .auto_shrink(false)
        .show(ui, |ui| {
            if !data.available(b.kind) {
                ui.label(kit::text(
                    editor::needs(b.kind),
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
                return None;
            }
            match b.kind {
                Kind::Sectors | Kind::Quotes | Kind::Watchlist | Kind::Breadth => {
                    markets::quotes(ui, b, data)
                }
                Kind::Holdings => movers::holdings(ui, b, data),
                Kind::Positions => positions::positions(ui, data.account.as_ref()?),
                Kind::Headlines => news::stories(ui, data.headlines.as_deref()?),
                _ => popovers::content(
                    ui,
                    state.tray.cards.entry(b.id).or_default(),
                    data,
                    b.kind,
                    Some(b),
                    true,
                ),
            }
        });
    kit::scroll::fade_page(ui, &area, theme::chrome());
    area.inner.or(action)
}
