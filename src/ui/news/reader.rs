use super::*;
use egui::{Color32, Galley};
use std::sync::Arc;

// Keep only visible text layouts. A wire story may contain a very long line
// or thousands of paragraphs. Split at word boundaries when possible.
struct Block {
    bytes: Range<usize>,
    height: f32,
    layout: Option<Arc<Galley>>,
}

#[derive(Default)]
pub(super) struct Text {
    raw: Arc<str>,
    blocks: Vec<Block>,
    style: Option<(f32, f32, Color32)>,
    story: Option<StoryId>,
}

impl Text {
    #[cfg(test)]
    pub(super) fn layout_counts(&self) -> (usize, usize) {
        (
            self.blocks.iter().filter(|b| b.layout.is_some()).count(),
            self.blocks.len(),
        )
    }

    fn prepare(&mut self, raw: &Arc<str>, width: f32, scale: f32, color: Color32) {
        let style = Some((width, scale, color));
        if self.style == style && Arc::ptr_eq(&self.raw, raw) {
            return;
        }
        self.style = style;
        self.raw = raw.clone();
        self.blocks.clear();
        let mut start = 0;
        while start < raw.len() {
            let mut end = raw.floor_char_boundary((start + 2048).min(raw.len()));
            if end < raw.len() {
                let first = raw.ceil_char_boundary(start + 1024);
                let slice = &raw[first..end];
                if let Some(last) = slice.rfind('\n').or_else(|| slice.rfind(' ')) {
                    end = first + last + 1;
                }
            }
            let slice = &raw[start..end];
            let lines = slice
                .lines()
                .map(|line| (line.chars().count() as f32 * 7. / width).ceil().max(1.))
                .sum::<f32>();
            self.blocks.push(Block {
                bytes: start..end,
                height: lines * 16.,
                layout: None,
            });
            start = end;
        }
    }

    fn body(&mut self, ui: &mut Ui, raw: &Arc<str>) {
        let width = ui.available_width().max(1.);
        let color = theme::text_primary();
        self.prepare(raw, width, ui.ctx().pixels_per_point(), color);
        for block in &mut self.blocks {
            let at = ui.next_widget_position();
            if ui.is_rect_visible(Rect::from_min_size(at, vec2(width, block.height))) {
                let text = block.layout.get_or_insert_with(|| {
                    kit::paragraph(
                        ui,
                        raw[block.bytes.clone()].trim_end(),
                        kit::size::BODY,
                        kit::REGULAR,
                        color,
                        width,
                    )
                });
                block.height = text.size().y;
                ui.painter().galley(at, text.clone(), color);
            } else {
                block.layout = None;
            }
            ui.allocate_space(vec2(width, block.height));
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        reader: &Reader,
        snap: &Snapshot,
        prices: Option<&Prices>,
        actions: &mut Vec<Action>,
    ) {
        let context = &snap.context;
        let row = &reader.row;
        let changed = self.story.as_ref() != Some(&row.key);
        if changed {
            *self = Self {
                story: Some(row.key.clone()),
                ..Self::default()
            };
        }
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 28.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                ui.add_space(3.);
                let back = icon(ui, Icon::ChevronLeft, tr!("Back"), false);
                let label = link(ui, tr!("Back"));
                if back.clicked() || label.clicked() {
                    actions.push(Action::Back);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(3.);
                    if icon(ui, Icon::CopyDoc, tr!("Copy headline"), false).clicked() {
                        actions.push(Action::Intent(Intent::Copy(row.title.clone())));
                    }
                    if icon(
                        ui,
                        if row.read {
                            Icon::EyeSlash
                        } else {
                            Icon::Check
                        },
                        if row.read {
                            tr!("Mark as unread")
                        } else {
                            tr!("Mark as read")
                        },
                        false,
                    )
                    .clicked()
                    {
                        actions.push(Action::Read(row.key.clone(), !row.read));
                    }
                });
            },
        );
        kit::divider(ui);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("text")
            .auto_shrink([false; 2]);
        if changed {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 7.;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(kit::text(
                            row.key.source.label(),
                            kit::size::SUBHEADLINE,
                            kit::MEDIUM,
                            theme::text_secondary(),
                        ));
                        ui.label(kit::text(
                            list::timestamp(row.cursor.published),
                            kit::size::SUBHEADLINE,
                            kit::REGULAR,
                            theme::text_secondary(),
                        ));
                        for topic in &*row.topics {
                            if let Some(ticker) = list::ticker(topic, context)
                                && link(ui, ticker).clicked()
                            {
                                actions.push(Action::Intent(Intent::LinkSymbol(topic.clone())));
                            }
                        }
                    });
                    ui.add(
                        egui::Label::new(kit::text(
                            &*row.title,
                            15.,
                            kit::SEMIBOLD,
                            theme::text_primary(),
                        ))
                        .wrap(),
                    );
                    if let Some(prices) = prices {
                        reaction::reader(ui, prices, snap, row);
                    }
                    let mut url = row.link.as_ref();
                    match &reader.body {
                        Body::Loading => {
                            ui.horizontal(|ui| {
                                ui.add(kit::loading::LoadingIndicator::new().size(12.));
                                hint(ui, tr!("Loading article…"));
                            });
                        }
                        Body::Failed => {
                            hint(ui, tr!("Article unavailable"));
                            if link(ui, tr!("Retry")).clicked() {
                                actions.push(Action::RetryArticle(row.key.clone()));
                            }
                        }
                        Body::Ready(article) => {
                            url = article.link.as_ref().or(url);
                            if article.text.is_empty() {
                                if url.is_none() {
                                    hint(ui, tr!("No article text available"));
                                }
                            } else {
                                ui.scope(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.;
                                    self.body(ui, &article.text);
                                });
                            }
                        }
                    }
                    if let Some(url) = url
                        && link(ui, tr!("Open in browser"))
                            .on_hover_text(url.as_str())
                            .clicked()
                    {
                        actions.push(Action::Intent(Intent::Browse(url.clone())));
                    }
                    if context.canadian && link(ui, tr!("Open SEDAR+")).clicked() {
                        actions.push(Action::Intent(Intent::Browse(Link::sedar())));
                    }
                });
        });
    }
}

fn hint(ui: &mut Ui, message: &str) {
    ui.label(kit::text(
        message,
        kit::size::CALLOUT,
        kit::REGULAR,
        theme::text_secondary(),
    ));
}
