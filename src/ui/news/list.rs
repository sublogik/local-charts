use super::*;
use crate::service::system::timezone::local_utc_offset_secs as offset;
use egui::{Color32, Galley, Sense, Stroke, pos2};
use local_charts_market_core::calendar::civil_from_days;
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};

pub(super) fn height(width: f32) -> f32 {
    if width < 420. { 38. } else { 46. }
}

#[derive(PartialEq)]
struct Style {
    width: f32,
    scale: f32,
    primary: Color32,
    secondary: Color32,
    tertiary: Color32,
    locale: u64,
    day: i64,
    zone: i64,
}

#[derive(Default)]
pub(super) struct Lines {
    style: Option<Style>,
    cache: HashMap<i64, Line>,
    #[cfg(test)]
    pub(super) built: usize,
    pub(super) top: Option<(StoryId, f32)>,
    revision: u64,
    scope: Settings,
    audience: Audience,
    seek: Seek,
    context: Context,
}

impl Lines {
    pub(super) fn with_top(top: Option<(StoryId, f32)>) -> Self {
        Self {
            top,
            ..Self::default()
        }
    }

    fn reading_position(&self, rows: &[Headline], height: f32) -> Option<f32> {
        let (key, fraction) = self.top.as_ref()?;
        let index = rows.iter().position(|r| &r.key == key)?;
        Some((index as f32 + fraction) * height)
    }

    pub(super) fn selection_changed(&self, snap: &Snapshot) -> bool {
        self.style.is_some()
            && snap.state != State::Asleep
            && (self.scope != snap.settings
                || self.audience != snap.audience
                || self.seek != snap.page.seek
                || snap.settings.scope == Scope::Symbol
                    && self.context.symbol != snap.context.symbol)
    }

    fn same_labels(&self, context: &Context) -> bool {
        self.context.symbol == context.symbol
            && Arc::ptr_eq(&self.context.watchlist, &context.watchlist)
            && Arc::ptr_eq(&self.context.positions, &context.positions)
    }
}

struct Line {
    key: StoryId,
    title: Arc<str>,
    topics: Arc<[Topic]>,
    read: bool,
    stamp: Option<i64>,
    headline: Arc<Galley>,
    time: Arc<Galley>,
    source: Arc<Galley>,
    tickers: Vec<(Topic, Arc<Galley>)>,
    visible: bool,
    show_move: bool,
    movement: Option<reaction::Move>,
}

fn local_day(ms: i64) -> i64 {
    (ms.div_euclid(1000) + offset(ms)).div_euclid(86_400)
}

fn when(ms: Option<i64>, day: i64) -> String {
    let Some(ms) = ms else { return "—".into() };
    let story = local_day(ms);
    if story == day {
        return kit::time_text::clock_time(ms, offset(ms));
    }
    let (year, month, d) = civil_from_days(story);
    if year == civil_from_days(day).0 {
        i18n::datetime::month_day(year, month, d)
    } else {
        i18n::datetime::date(year, month, d)
    }
}

pub(super) fn short_time(ms: i64, now: i64) -> String {
    when(Some(ms), local_day(now))
}

pub(crate) fn timestamp(ms: Option<i64>) -> String {
    ms.map_or_else(
        || "—".into(),
        |t| kit::time_text::date_time_text(t, offset(t)),
    )
}

pub(super) fn ticker<'a>(topic: &'a Topic, context: &'a Context) -> Option<&'a str> {
    if let Topic::Cik(cik) = topic {
        context
            .listings()
            .find(|s| s.cik == Some(*cik))
            .map(|s| s.ticker.as_ref())
    } else {
        topic.ticker()
    }
}

impl Line {
    fn matches(&self, row: &Headline) -> bool {
        self.key == row.key
            && self.title == row.title
            && self.topics == row.topics
            && self.read == row.read
            && self.stamp == row.cursor.published
    }

    fn new(
        ui: &Ui,
        row: &Headline,
        context: &Context,
        style: &Style,
        h: f32,
        show_move: bool,
    ) -> Self {
        let width = style.width - 18. - if show_move { reaction::WIDTH } else { 0. };
        let headline = kit::galley_rows(
            ui,
            &row.title,
            kit::size::BODY,
            if row.read { kit::REGULAR } else { kit::MEDIUM },
            if row.read {
                style.secondary
            } else {
                style.primary
            },
            width,
            if h < 46. { 1 } else { 2 },
        );
        let time = kit::galley(
            ui,
            &when(row.cursor.published, style.day),
            kit::size::CAPTION,
            kit::REGULAR,
            style.tertiary,
            width,
        );
        let source = kit::galley(
            ui,
            row.key.source.label(),
            kit::size::CAPTION,
            kit::MEDIUM,
            style.secondary,
            width * 0.4,
        );
        let tickers = row
            .topics
            .iter()
            .filter_map(|topic| {
                let ticker = ticker(topic, context)?;
                let label = kit::galley(
                    ui,
                    ticker,
                    kit::size::CAPTION,
                    kit::MEDIUM,
                    style.secondary,
                    width * 0.28,
                );
                Some((topic.clone(), label))
            })
            .take(3)
            .collect();
        Self {
            key: row.key.clone(),
            title: row.title.clone(),
            topics: row.topics.clone(),
            stamp: row.cursor.published,
            read: row.read,
            headline,
            time,
            source,
            tickers,
            visible: true,
            show_move,
            movement: None,
        }
    }

    fn paint(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        row: &Headline,
        selected: bool,
        reaction: Option<Reaction<'_>>,
        actions: &mut Vec<Action>,
    ) -> bool {
        let id = ui.make_persistent_id(("row", &row.key));
        let response = ui
            .interact(rect, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let p = ui.painter();
        if selected || response.hovered() {
            p.rect_filled(
                rect,
                0.,
                if selected {
                    theme::selected_tint(response.hovered())
                } else {
                    theme::card_fill(true)
                },
            );
        }
        let right = if let Some(data) = &reaction {
            reaction::row(ui, rect, data, &mut self.movement);
            rect.right() - reaction::WIDTH
        } else {
            rect.right()
        };
        let x = rect.left() + 9.;
        let y = rect.bottom() - 9.;
        let title_y = rect.top() + ((rect.height() - 16. - self.headline.size().y) * 0.5).max(0.);
        p.galley(
            pos2(x, title_y),
            self.headline.clone(),
            theme::text_primary(),
        );
        p.galley(
            pos2(x, y - self.time.size().y * 0.5),
            self.time.clone(),
            theme::text_secondary(),
        );
        let mut x = x + self.time.size().x + 9.;
        let source = Rect::from_min_size(pos2(x, y - 6.5), vec2(self.source.size().x + 8., 13.));
        p.rect_filled(source, 3., theme::control_fill());
        p.galley(
            source.center() - self.source.size() * 0.5,
            self.source.clone(),
            theme::text_secondary(),
        );
        x = source.right() + 7.;
        for (index, (topic, label)) in self.tickers.iter().enumerate() {
            let chip = Rect::from_min_size(pos2(x, y - 7.5), vec2(label.size().x + 8., 15.));
            if chip.right() > right - 6. {
                break;
            }
            let hit = ui
                .interact(chip, kit::child_button_id(id, index), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            p.rect_stroke(
                chip,
                3.,
                Stroke::new(
                    1.,
                    if hit.hovered() {
                        theme::text_secondary()
                    } else {
                        theme::border()
                    },
                ),
                egui::StrokeKind::Inside,
            );
            p.galley(
                chip.center() - label.size() * 0.5,
                label.clone(),
                theme::text_secondary(),
            );
            if hit.clicked() {
                actions.push(Action::Intent(Intent::LinkSymbol(topic.clone())));
            }
            x = chip.right() + 5.;
        }
        p.hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(0.5, theme::border()),
        );
        if response.hovered() {
            response.clone().on_hover_ui(|ui| {
                if let Some(data) = &reaction {
                    reaction::figures(ui, data);
                }
                ui.label(kit::text(
                    &*row.title,
                    kit::size::BODY,
                    kit::MEDIUM,
                    theme::text_primary(),
                ));
                ui.label(kit::text(
                    timestamp(row.cursor.published),
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            });
        }
        if menu_active(&response) {
            context_menu(ui, &response, row, actions);
        }
        response.clicked()
    }
}

fn context_menu(ui: &Ui, response: &egui::Response, row: &Headline, actions: &mut Vec<Action>) {
    let mark = if row.read {
        tr!("Mark as unread")
    } else {
        tr!("Mark as read")
    };
    let copy = tr!("Copy headline");
    let open = tr!("Open in browser");
    let labels = [(mark, None), (copy, None), (open, None)];
    kit::fitted_context_menu(
        ui,
        response,
        &labels[..if row.link.is_some() { 3 } else { 2 }],
        |ui| {
            if kit::menu_item(
                ui,
                if row.read {
                    Icon::EyeSlash
                } else {
                    Icon::Check
                },
                mark,
                true,
                false,
            ) {
                actions.push(Action::Read(row.key.clone(), !row.read));
                ui.close();
            }
            if kit::menu_item(ui, Icon::CopyDoc, copy, true, false) {
                actions.push(Action::Intent(Intent::Copy(row.title.clone())));
                ui.close();
            }
            if let Some(url) = &row.link
                && kit::menu_item(ui, Icon::ArrowUpRightSquare, open, true, false)
            {
                actions.push(Action::Intent(Intent::Browse(url.clone())));
                ui.close();
            }
        },
    );
}

impl View {
    pub(super) fn list(
        &mut self,
        ui: &mut Ui,
        snap: &Snapshot,
        prices: Option<&Prices>,
        actions: &mut Vec<Action>,
    ) {
        let rows = &snap.page.rows;
        let mut area = ui.available_rect_before_wrap();
        if snap.page.has_newer || snap.page.has_older || snap.more_history || offers_finnhub(snap) {
            let mut bottom = area;
            bottom.min.y = (bottom.max.y - 26.).max(area.min.y);
            area.max.y = bottom.min.y;
            footer(&mut pane(ui, bottom, "footer"), snap, actions);
        }
        if !area.is_positive() {
            return;
        }
        let ui = &mut pane(ui, area, "rows");
        let prices = prices.filter(|_| ui.available_width() >= 300.);
        // Every match comes from the same chart and ends at the same close.
        // No price column at all for an unrelated or out-of-range page.
        if let Some(data) = prices.and_then(|p| rows.iter().find_map(|row| p.reaction(snap, row))) {
            reaction::heading(ui, &data);
            area = ui.available_rect_before_wrap();
        }
        if rows.is_empty() {
            self.visible = 0..0;
            self.lines = Lines::default();
            let rect = ui.available_rect_before_wrap();
            let mut offered = controls::offered(snap).peekable();
            let message = if snap.state == State::Loading || snap.refreshing {
                tr!("Loading…")
            } else if snap.wants().symbols.is_some_and(<[_]>::is_empty) {
                match snap.settings.scope {
                    Scope::Symbol => tr!("Choose a symbol"),
                    Scope::Watchlist => tr!("Watchlist is empty"),
                    _ => tr!("No positions"),
                }
            } else if offered.peek().is_none() {
                if snap.state == State::Lost {
                    ui.vertical_centered(|ui| {
                        ui.add_space(((rect.height() - kit::size::CALLOUT) * 0.5).max(0.));
                        if link(ui, tr!("Reconnect")).clicked() {
                            actions.push(Action::Intent(Intent::Reconnect));
                        }
                    });
                    return;
                }
                tr!("Unavailable")
            } else if offered.all(|p| snap.settings.disabled.contains(&p.source)) {
                tr!("Choose a news source")
            } else if !snap.settings.search.is_empty() {
                tr!("No matching headlines")
            } else if snap.settings.unread {
                tr!("No unread headlines")
            } else {
                tr!("No headlines yet")
            };
            if snap.state == State::Loading || snap.refreshing {
                kit::loading::message(ui, rect, message);
            } else {
                let text = kit::galley(
                    ui,
                    message,
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                    rect.width(),
                );
                ui.painter().galley(
                    rect.center() - text.size() * 0.5,
                    text,
                    theme::text_secondary(),
                );
            }
            return;
        }
        let asleep = snap.state == State::Asleep;
        let width = ui.available_width();
        let h = height(width);
        let style = Style {
            width,
            scale: ui.ctx().pixels_per_point(),
            primary: theme::text_primary(),
            secondary: theme::text_secondary(),
            tertiary: theme::text_tertiary(),
            locale: i18n::revision(),
            day: local_day(snap.now),
            zone: offset(snap.now),
        };
        let lines = &mut self.lines;
        if lines.style.as_ref() != Some(&style) || !lines.same_labels(&snap.context) {
            lines.cache.clear();
            lines.context.clone_from(&snap.context);
        }
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("headlines")
            .auto_shrink([false; 2]);
        if asleep {
            scroll = scroll.vertical_scroll_offset(0.);
        } else if let Some(index) = self.reveal.take() {
            // Use the list's actual width and height after splitting the reader.
            let top = index as f32 * h;
            let min = (top + h - area.height()).min(top);
            let y = self.restore.take().unwrap_or(self.scroll).clamp(min, top);
            scroll = scroll.vertical_scroll_offset(y);
        } else if let Some(y) = self.restore.take() {
            // Headlines may have arrived or the slot may have resized in sleep.
            let offset = if y > 0. {
                lines.reading_position(rows, h).unwrap_or(y)
            } else {
                0.
            };
            scroll = scroll.vertical_scroll_offset(offset);
        } else if lines.scope != snap.settings {
            scroll = scroll.vertical_scroll_offset(0.);
        } else if lines.revision != snap.revision && lines.top.is_some() {
            // At the live edge new arrivals simply become the first row.
            scroll = scroll.vertical_scroll_offset(lines.reading_position(rows, h).unwrap_or(0.));
        }
        if lines.scope != snap.settings {
            lines.scope.clone_from(&snap.settings);
        }
        lines.revision = snap.revision;
        lines.seek = snap.page.seek;
        lines.audience.clone_from(&snap.audience);
        for line in lines.cache.values_mut() {
            line.visible = false;
        }
        let out = scroll.show_rows(ui, h, rows.len(), |ui, range| {
            self.visible = 0..0;
            for index in range {
                let row = &rows[index];
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), h));
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                if self.visible.is_empty() {
                    self.visible.start = index;
                }
                self.visible.end = index + 1;
                let reaction = prices.and_then(|p| p.reaction(snap, row));
                let show_move = reaction.is_some();
                let line = match lines.cache.entry(row.cursor.row) {
                    Entry::Occupied(entry)
                        if entry.get().matches(row) && entry.get().show_move == show_move =>
                    {
                        entry.into_mut()
                    }
                    entry => {
                        #[cfg(test)]
                        {
                            lines.built += 1;
                        }
                        entry
                            .insert_entry(Line::new(ui, row, &snap.context, &style, h, show_move))
                            .into_mut()
                    }
                };
                line.visible = true;
                let selected = self.selected.as_ref() == Some(&row.key)
                    || snap.reader.as_ref().is_some_and(|r| r.row.key == row.key);
                if line.paint(ui, rect, row, selected, reaction, actions) {
                    self.selected = Some(row.key.clone());
                    actions.push(Action::Open(row.key.clone()));
                }
            }
        });
        lines.cache.retain(|_, l| l.visible);
        lines.style = Some(style);
        if !asleep {
            self.scroll = out.state.clamped_offset().y;
            let index = self.scroll / h;
            lines.top = if self.scroll > 0. {
                rows.get(index as usize)
                    .map(|r| (r.key.clone(), index.fract()))
            } else {
                None
            };
        }
    }
}

/// Whether Finnhub, not set up yet, would add to what the page can read now.
fn offers_finnhub(snap: &Snapshot) -> bool {
    matches!(snap.state, State::Lost | State::ReadOnly(_))
        && !snap.providers.iter().any(|p| p.source == Source::Finnhub)
}

fn footer(ui: &mut Ui, snap: &Snapshot, actions: &mut Vec<Action>) {
    kit::divider(ui);
    ui.allocate_ui_with_layout(
        ui.available_size(),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add_space(3.);
            if snap.page.has_newer
                && let Some(row) = snap.page.rows.first()
            {
                if icon(ui, Icon::ChevronLeft, tr!("Newer headlines"), false).clicked() {
                    actions.push(Action::Page(Seek::Newer(row.cursor)));
                }
                if link(ui, tr!("Latest")).clicked() {
                    actions.push(Action::Page(Seek::Latest));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(3.);
                let older = snap.page.rows.last().filter(|_| snap.page.has_older);
                // A missed interval can be near the top of a long archive.
                // Keep its fetch action reachable alongside the paging arrow.
                let fill = snap.more_history && (older.is_none() || snap.incomplete);
                if let Some(row) = older
                    && (icon(ui, Icon::ChevronRight, tr!("Older headlines"), false).clicked()
                        || !fill && link(ui, tr!("Older headlines")).clicked())
                {
                    actions.push(Action::Page(Seek::Older(row.cursor)));
                }
                if fill {
                    if link(ui, tr!("Load more headlines")).clicked() {
                        actions.push(Action::More);
                    }
                } else if older.is_none()
                    && offers_finnhub(snap)
                    && link(ui, tr!("Add Finnhub…")).clicked()
                {
                    actions.push(Action::Intent(Intent::ConfigureFinnhub));
                }
            });
        },
    );
}
