//! One set of destinations for the two-column sheet and the narrow list/detail view.
use super::*;
use egui::{Pos2, Rect, Sense, Stroke, UiBuilder, Vec2, pos2};

// Four-point rhythm. The search, article and footer share one left edge.
const HEADER: f32 = 64.0;
const ARTICLE_MARGIN: f32 = 28.0;
const RAIL_MARGIN: f32 = 12.0;
const GROUP: f32 = 24.0;
const DIVIDER: f32 = 12.0;

fn glyph(ui: &Ui, at: Pos2, icon: Icon, size: f32, ink: egui::Color32) {
    icons::paint(
        ui.painter(),
        Rect::from_center_size(at, Vec2::splat(size)),
        icon,
        ink,
    );
}

impl Topic {
    fn mark(self, ui: &Ui, at: Pos2, ink: egui::Color32) {
        let icon = match self {
            Self::Feeds => Icon::Exchange,
            Self::SecEdgar => Icon::SecEdgarMark,
            Self::Layout => Icon::ChartGrid,
            Self::Sessions => Icon::Clock,
            Self::Studies => Icon::ChartLine,
            Self::Templates => Icon::Books,
            Self::Shortcuts => Icon::Pencil,
            Self::Calendar => Icon::Calendar,
            Self::Capture => Icon::Camera,
            Self::Paste => Icon::Clipboard,
            Self::Scan => Icon::Screener,
            Self::Missing => Icon::InfoCircle,
            Self::Privacy => Icon::Shield,
            Self::DeviceSync => Icon::Cycle,
            Self::Diagnostics => Icon::Gauge,
            _ => {
                if let Action::Settings(feed) | Action::Symbol(Some(feed)) = self.article(None).2 {
                    kit::source_logo::paint(
                        ui,
                        feed,
                        Rect::from_center_size(at, Vec2::splat(16.0)),
                    );
                }
                return;
            }
        };
        glyph(ui, at, icon, 16.0, ink);
    }
}

impl Help {
    pub(super) fn layout(
        &mut self,
        ui: &mut Ui,
        bounds: Rect,
        current: Option<DataSource>,
    ) -> (Option<Action>, bool) {
        let narrow = bounds.width() < 664.0;
        let split = bounds.left()
            + if bounds.width() >= 800.0 {
                240.0
            } else {
                216.0
            };
        let header = bounds.with_max_y(bounds.top() + if narrow { 92.0 } else { HEADER });
        let body = bounds.with_min_y(header.bottom());
        let line = Stroke::new(1.0, theme::ink(24));
        ui.painter().hline(header.x_range(), header.bottom(), line);
        let (matches, close) = self.header(ui, header, split, narrow);
        if matches.is_empty() {
            self.no_results(ui, body);
            return (None, close);
        }
        let mut article = body;
        if narrow {
            if !self.reading {
                self.contents(ui, body, &matches, true);
                return (None, close);
            }
            let top = body.with_max_y(body.top() + 40.0).shrink2(vec2(12.0, 4.0));
            let mut bar = ui.new_child(
                UiBuilder::new()
                    .max_rect(top)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            if kit::push_button(&mut bar, Some(Icon::ChevronLeft), tr!("Back"), true).clicked() {
                self.reading = false;
                self.query.clear();
                self.reveal = true;
                self.focus = true;
            }
            article.min.y += 40.0;
        } else {
            ui.painter().vline(split, body.y_range(), line);
            self.contents(ui, body.with_max_x(split), &matches, false);
            article.min.x = split;
        }
        let inset = if narrow { 16.0 } else { ARTICLE_MARGIN };
        let mut page = ui.new_child(UiBuilder::new().max_rect(article.shrink2(vec2(inset, 0.0))));
        page.spacing_mut().item_spacing = vec2(8.0, 0.0);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("help-article", self.chosen))
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_scroll) {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let result = scroll.show(&mut page, |ui| {
            ui.add_space(if narrow { 8.0 } else { 24.0 });
            let result = self.article(ui, current);
            ui.add_space(24.0);
            result
        });
        (result.inner, close)
    }

    fn header(
        &mut self,
        ui: &mut Ui,
        header: Rect,
        split: f32,
        narrow: bool,
    ) -> (Vec<Topic>, bool) {
        let cy = header.top() + if narrow { 24.0 } else { HEADER / 2.0 };
        let start = header.left() + if narrow { 16.0 } else { 24.0 };
        let end = header.right() - if narrow { 16.0 } else { 20.0 };
        let close_rect = Rect::from_center_size(pos2(end - 16.0, cy), Vec2::splat(32.0));
        let close =
            kit::dialog::close_button(ui, ui.scope_id().with("close-help"), close_rect).clicked();
        let max_x = if narrow { close_rect.left() } else { split };
        let heading = kit::galley_fitted(
            ui,
            tr!("Help & FAQ"),
            18.0,
            kit::SEMIBOLD,
            theme::text_primary(),
            max_x - start - 36.0,
        );
        glyph(
            ui,
            pos2(start + 9.0, cy),
            Icon::Books,
            18.0,
            theme::text_primary(),
        );
        ui.painter().galley(
            pos2(start + 28.0, cy - heading.size().y / 2.0),
            heading,
            theme::text_primary(),
        );

        let field = if narrow {
            Rect::from_min_max(
                pos2(start, header.top() + 48.0),
                pos2(end, header.bottom() - 12.0),
            )
        } else {
            Rect::from_min_max(
                pos2(split + ARTICLE_MARGIN, cy - 16.0),
                pos2(close_rect.left() - 16.0, cy + 16.0),
            )
        };
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(field)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let empty = self.query.is_empty();
        let search = kit::search_field(
            &mut row,
            ui.scope_id().with("help-search"),
            &mut self.query,
            tr!("Search help"),
            field.width(),
        );
        if self.focus || ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
            search.request_focus();
            self.focus = false;
        }
        let results = Topic::find(&self.query);
        let changed = search.changed() || empty != self.query.is_empty();
        if changed || !results.contains(&self.chosen) {
            self.chosen = results.first().copied().unwrap_or_default();
            self.reveal = true;
            self.reset_scroll = true;
            self.reading = results.len() == 1;
        }
        if !results.is_empty() && (search.has_focus() || search.lost_focus()) {
            let index = results
                .iter()
                .position(|topic| *topic == self.chosen)
                .unwrap_or(0);
            let next = if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                (index + 1) % results.len()
            } else if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                (index + results.len() - 1) % results.len()
            } else {
                index
            };
            if next != index {
                self.chosen = results[next];
                self.reveal = true;
                self.reset_scroll = true;
            }
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                self.reading = true;
                self.reset_scroll = true;
            }
        }
        (results, close)
    }

    fn no_results(&mut self, ui: &mut Ui, body: Rect) {
        let mut frame = ui.new_child(UiBuilder::new().max_rect(body.shrink(12.0)));
        frame.vertical_centered(|ui| {
            ui.add_space((body.height() * 0.5 - 64.0).max(0.0));
            ui.label(kit::text(
                tr!("No matches"),
                17.0,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.add_space(12.0);
            if kit::sheet_button(ui, tr!("Reset"), false, true).clicked() {
                self.query.clear();
                self.reading = false;
                self.focus = true;
            }
        });
    }

    fn contents(&mut self, ui: &mut Ui, rect: Rect, topics: &[Topic], narrow: bool) {
        let room = rect.shrink(RAIL_MARGIN);
        let mut rail = ui.new_child(UiBuilder::new().max_rect(room));
        rail.spacing_mut().item_spacing.y = 0.0;
        let groups = self.query.trim().is_empty();
        // The row height adapts to the actual viewport. Smaller windows keep
        // comfortable targets and scroll, rather than clipping the last topic.
        let headings = if groups {
            1 + topics
                .windows(2)
                .filter(|pair| pair[0].group() != pair[1].group())
                .count()
        } else {
            0
        };
        let groups_height = |title: f32, gap: f32| {
            headings as f32 * title + headings.saturating_sub(1) as f32 * gap
        };
        let compact = room.height() < topics.len() as f32 * 28.0 + groups_height(GROUP, DIVIDER);
        let (heading, gap) = if compact && !narrow {
            (20.0, 8.0)
        } else {
            (GROUP, DIVIDER)
        };
        let height = if narrow {
            40.0
        } else if groups {
            ((room.height() - groups_height(heading, gap)) / topics.len() as f32)
                .floor()
                .clamp(28.0, 32.0)
        } else {
            32.0
        };
        egui::ScrollArea::vertical()
            .id_salt(("help-topics", narrow))
            .auto_shrink([false, false])
            .show(&mut rail, |ui| {
                let mut prior = None;
                for &topic in topics {
                    let group = topic.group();
                    if groups && prior != Some(group) {
                        if prior.is_some() {
                            ui.add_space(gap);
                        }
                        let (r, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), heading),
                            Sense::hover(),
                        );
                        let title = kit::galley_fitted(
                            ui,
                            &group.to_uppercase(),
                            11.0,
                            kit::SEMIBOLD,
                            theme::text_secondary(),
                            r.width() - 24.0,
                        );
                        ui.painter().galley(
                            r.left_center() + vec2(12.0, -title.size().y / 2.0),
                            title,
                            theme::text_secondary(),
                        );
                        prior = Some(group);
                    }
                    self.topic_row(ui, topic, height, narrow);
                }
            });
    }

    fn topic_row(&mut self, ui: &mut Ui, topic: Topic, height: f32, narrow: bool) {
        let active = self.chosen == topic;
        let selected = active && (!narrow || !self.query.is_empty());
        let (r, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, selected, topic.name())
        });
        let hover = response.hovered() || response.has_focus();
        let ink = if selected || hover {
            theme::text_primary()
        } else {
            theme::text_primary().lerp_to_gamma(theme::text_secondary(), 0.56)
        };
        let available = r.width() - 52.0 - if narrow { 20.0 } else { 0.0 };
        let name = kit::galley_fitted(
            ui,
            topic.name(),
            13.5,
            if selected {
                kit::SEMIBOLD
            } else {
                kit::REGULAR
            },
            ink,
            available,
        );
        if selected || hover {
            ui.painter().rect_filled(
                r,
                6.0,
                if selected {
                    theme::selected_tint(hover)
                } else {
                    theme::ink(14)
                },
            );
        }
        topic.mark(ui, r.left_center() + vec2(20.0, 0.0), ink);
        ui.painter().galley(
            r.left_center() + vec2(40.0, -name.size().y / 2.0),
            name,
            ink,
        );
        if narrow {
            glyph(
                ui,
                r.right_center() - vec2(16.0, 0.0),
                Icon::ChevronRight,
                12.0,
                theme::text_secondary(),
            );
        }
        if active && self.reveal {
            response.scroll_to_me(None);
            self.reveal = false;
        }
        if response.clicked() {
            self.chosen = topic;
            self.reading = true;
            self.reset_scroll = true;
        }
    }
}
