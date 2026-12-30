//! A story is only ever opened in the News reader. Provider text stays plain.
use super::{Action, Arc, Ui};
use crate::i18n::tr;
use crate::model::news::Brief;
use crate::ui::{kit, theme};

pub(super) fn requirement() -> &'static str {
    tr!("Headlines need a news feed for this market or portfolio.")
}

pub(super) fn stories(ui: &mut Ui, rows: &[Arc<Brief>]) -> Option<Action> {
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            kit::menu_separator(ui);
        }
        let clicked = ui
            .push_id(&row.target.key, |ui| {
                let source = row.target.key.source.label();
                let at = crate::ui::news::timestamp(row.published);
                ui.label(kit::text(
                    format!("{source} · {at}"),
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
                ui.add(
                    egui::Label::new(kit::text(
                        row.title.as_ref(),
                        kit::size::BODY,
                        kit::MEDIUM,
                        theme::text_primary(),
                    ))
                    .wrap()
                    .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            })
            .inner;
        if clicked {
            return Some(Action::ReadNews(row.target.clone()));
        }
    }
    None
}
