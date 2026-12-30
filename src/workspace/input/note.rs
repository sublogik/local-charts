//! Notes belong to the exact provider and listing, across layouts and timeframes.
//! A single key per instrument also keeps them out of exported preferences.
use super::ChartWorkspace;
use crate::i18n::tr;
use crate::store::Store;
use crate::ui::{kit, shortcut, theme};
use egui::{self, Context};
use local_charts_market_core::{InstrumentId, lock::lock};

pub(in crate::workspace) struct Note {
    key: String,
    title: String,
    original: Option<String>,
    text: String,
    focus: bool,
    error: Option<String>,
}

impl Note {
    fn load(store: &Store, instrument: &InstrumentId, title: String) -> rusqlite::Result<Self> {
        let key = format!("localCharts.symbolNote.{}", instrument.key());
        let original = store.setting_strict::<String>(&key)?;
        let text = original.clone().unwrap_or_default();
        Ok(Self {
            key,
            title,
            original,
            text,
            focus: true,
            error: None,
        })
    }

    /// Only replace what was on screen when editing began. Another window may
    /// have saved a newer note in the meantime.
    fn save(&self, store: &Store) -> rusqlite::Result<bool> {
        store.in_transaction(|| {
            let current = store.setting_strict::<String>(&self.key)?;
            let next = (!self.text.trim().is_empty()).then_some(&self.text);
            if current.as_ref() == next {
                return Ok(true);
            }
            if current != self.original {
                return Ok(false);
            }
            if let Some(text) = next {
                store.set_setting(&self.key, text)?;
            } else {
                store.remove_setting(&self.key)?;
            }
            Ok(true)
        })
    }
}

impl ChartWorkspace {
    pub(in crate::workspace) fn open_symbol_note(&mut self, chart_id: u64) {
        let Some(chart) = self
            .charts
            .iter()
            .find(|c| c.id == chart_id && c.is_market())
        else {
            return;
        };
        let note = Note::load(
            &lock(&self.store),
            &Self::chart_instrument(chart),
            chart.display_title(),
        );
        match note {
            Ok(note) => self.symbol_note = Some(note),
            Err(e) => self.announce(
                tr!(
                    "Could not read this note. The saved copy is unchanged. {error}",
                    error = e
                ),
                true,
            ),
        }
    }

    pub(in crate::workspace) fn show_symbol_note(&mut self, ctx: &Context) {
        let Some(note) = self.symbol_note.as_mut() else {
            return;
        };
        let id = egui::Id::unique(("symbol-note", self.id));
        let width = (ctx.content_rect().width() - 36.).clamp(252., 512.);
        let mut save = ctx.input_mut(|i| shortcut::ACCEPT_EDITS.consume_once(i));
        let mut close = false;
        let (_, escaped) = kit::sheet::show_escapable(ctx, id, width, |ui| {
            egui::Frame::new().inner_margin(20).show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8., 10.);
                ui.label(kit::text(
                    tr!("Symbol note"),
                    18.,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                ));
                ui.label(kit::text(
                    &note.title,
                    14.,
                    kit::MEDIUM,
                    theme::text_secondary(),
                ));
                let key = id.with(&note.key);
                let focus = ui.memory(|m| m.has_focus(key));
                kit::field_frame(focus).show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - 245.).clamp(70., 308.))
                        .show(ui, |ui| {
                            let field = ui.add(
                                kit::TextEdit::multiline(&mut note.text)
                                    .id(key)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(7),
                            );
                            if std::mem::take(&mut note.focus) {
                                field.request_focus();
                            }
                        });
                });
                if let Some(error) = &note.error {
                    ui.label(kit::text(error, 13., kit::MEDIUM, kit::ORANGE));
                } else {
                    kit::field_hint(
                        ui,
                        tr!(
                            "Only on this computer. Open this note from any chart of this listing."
                        ),
                    );
                }
                ui.horizontal(|ui| {
                    let deleting = note.text.trim().is_empty();
                    let confirm = if deleting && note.original.is_some() {
                        tr!("Delete")
                    } else {
                        tr!("Save")
                    };
                    if kit::push_button(ui, None, confirm, !deleting || note.original.is_some())
                        .on_hover_text(shortcut::ACCEPT_EDITS.label())
                        .clicked()
                    {
                        save = true;
                    }
                    if kit::push_button(ui, None, tr!("Cancel"), true).clicked() {
                        close = true;
                    }
                });
            });
        });
        if save && !close && !escaped {
            match note.save(&lock(&self.store)){
                Ok(true)=>close=true,
                Ok(false)=>note.error=Some(tr!("This note changed in another window. Copy your edits, then reopen the note.").to_owned()),
                Err(e)=>note.error=Some(tr!("Could not save it: {error}",error=e)),
            }
        }
        if close || escaped {
            self.symbol_note = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::DataSource;
    #[test]
    fn a_covered_symbol_note_keeps_its_draft() {
        let mut workspace = crate::workspace::test_support::empty_workspace(1);
        let store = Store::open_in_memory().unwrap();
        workspace.symbol_note = Some(
            Note::load(
                &store,
                &InstrumentId::new(DataSource::Binance, "BTCUSDT"),
                "Example".into(),
            )
            .unwrap(),
        );
        kit::sheet::under_another_sheet("min-note", egui::vec2(960.0, 620.0), |ctx| {
            workspace.show_symbol_note(ctx);
            assert!(workspace.symbol_note.is_some());
        });
    }

    #[test]
    fn notes_are_local_to_a_listing_and_concurrent_edits_never_overwrite_newer_text() {
        let store = Store::open_in_memory().unwrap();
        let ib = InstrumentId::new(DataSource::Ibkr, "AAPL");
        let other = InstrumentId::new(DataSource::Schwab, "AAPL");
        let open = |id| Note::load(&store, id, "Apple".into()).unwrap();
        let mut first = open(&ib);
        let mut second = open(&ib);
        first.text = "First line\n두 번째 줄".into();
        assert!(first.save(&store).unwrap());
        second.text = "Second window".into();
        assert!(!second.save(&store).unwrap());
        assert_eq!(open(&ib).text, first.text);
        assert_eq!(open(&other).text, "");
        let mut newer = open(&ib);
        newer.text.clear();
        assert!(newer.save(&store).unwrap());
        assert!(open(&ib).original.is_none());
        store.set_setting(&first.key, &17).unwrap();
        assert!(Note::load(&store, &ib, "Apple".into()).is_err());
        assert!(first.save(&store).is_err());
        assert_eq!(store.setting::<u32>(&first.key), Some(17));
    }
}
