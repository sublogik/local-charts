//! Create or edit one price alert: what to watch for, at what level, how often, a note
//! and the webhooks it posts to. A pure view over a `PriceAlertEditorState`; all the
//! parsing, hints and summary live on its `model::alert::draft::PriceAlertDraft` so they are
//! testable and the host (which owns the quote layer and the alert store) only feeds prices in
//! and takes the alert out.

mod options;

use crate::i18n::tr;
use crate::model::alert::draft::{Direction, HintTone, PriceAlertDraft};
use crate::model::alert::watch::Measure;
use crate::model::alert::{
    AlertAsset, AlertFrequency, AlertSound, AlertSoundRepeat, FxRates, PriceAlert, PriceUnit,
};
use crate::model::webhook::WebhookEndpoint;
use crate::service::sound::{Sounder, SystemSounder};
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::store::SharedStore;
use crate::ui::chart::symbol_picker::{ScriptPick, SymbolPicker};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, SEMIBOLD, size};
use crate::ui::{theme, webhook::picker};
use eframe::egui::{self, Color32, Id, Pos2, Rect, Sense, Stroke, Vec2};

pub const PERCENT_OPTIONS: [u32; 5] = [1, 2, 5, 10, 20];

/// The price-alert sheet: the draft it edits, and what only the sheet needs.
pub struct PriceAlertEditorState {
    pub draft: PriceAlertDraft,
    /// Set by the host when an identical alert already exists.
    pub identical: bool,
    focus_value: bool,
    /// Whether the sound card shows its options.
    sound_open: bool,
    delivery: super::delivery::Editor,
    options: options::Options,
    market_picker: Option<Box<SymbolPicker>>,
    confirming_delete: bool,
}

impl PriceAlertEditorState {
    pub fn new(asset: AlertAsset, existing: Option<PriceAlert>) -> Self {
        Self {
            draft: PriceAlertDraft::new(asset, existing),
            identical: false,
            focus_value: true,
            sound_open: false,
            delivery: Default::default(),
            options: Default::default(),
            market_picker: None,
            confirming_delete: false,
        }
    }

    pub(crate) fn select_drawing(&mut self, levels: Vec<super::drawing::Level>) {
        self.options.set_levels(levels, &mut self.draft);
    }

    /// Reads the market from the shared quote book.
    pub fn feed_from_book(&mut self, book: &WatchlistQuoteBook, rates: &FxRates) {
        let quote = book.get_by_key(&self.draft.asset().key());
        self.draft.feed_quote(quote.as_ref(), rates);
    }
}

// MARK: View

/// Quote-demand owner for a sheet open in tab `tab`, clear of the tab ids the watchlist
/// sidebars use and of the alert runtime's own owner.
pub fn quote_owner(tab: u64) -> u64 {
    (1 << 62) + tab
}

/// Quote-demand owner for the sheet the Alerts window hosts (Edit).
pub const ALERTS_WINDOW_QUOTE_OWNER: u64 = u64::MAX - 2;

#[derive(Clone, Debug, PartialEq)]
pub enum PriceAlertEditorOutcome {
    Save(Box<PriceAlert>),
    Delete(Box<PriceAlert>),
    OpenMarketSettings(local_charts_market_core::DataSource),
    Cancel,
    /// "Add in Settings" from the empty webhook list; the sheet stays open.
    OpenWebhookSettings,
}

const WIDTH: f32 = 480.0;
const INSET: f32 = 24.0;
const MAX_FORM_HEIGHT: f32 = 620.0;

fn direction_icon(direction: Direction) -> Icon {
    match direction {
        Direction::Crossing => Icon::ArrowUpDown,
        Direction::Above => Icon::ArrowUpRight,
        Direction::Below => Icon::ArrowDownRight,
        Direction::Rises => Icon::ArrowUp,
        Direction::Falls => Icon::ArrowDown,
    }
}

pub fn show(
    ctx: &egui::Context,
    state: &mut PriceAlertEditorState,
    endpoints: &[WebhookEndpoint],
    store: &SharedStore,
    now_ms: i64,
) -> Option<PriceAlertEditorOutcome> {
    let mut outcome = None;
    let modal_id = kit::sheet::window_id(ctx, Id::unique("price-alert-editor"));
    let picking = state
        .market_picker
        .as_deref()
        .is_some_and(SymbolPicker::is_open);
    let blocked = state.confirming_delete
        || picking
        || state.delivery.typing
        || kit::focus::any_menu_open(ctx)
        || kit::popover::is_open(ctx);
    let submit = !blocked && ctx.input_mut(|i| crate::ui::shortcut::ACCEPT_EDITS.consume_once(i));
    let escape = kit::sheet::Escape::before(ctx, modal_id);
    let shown = egui::Modal::new(modal_id)
        .backdrop_color(Color32::from_black_alpha(110))
        .frame(
            egui::Frame::new()
                .fill(theme::floating())
                .corner_radius(12.0)
                .stroke(Stroke::new(1.0, theme::ink(22)))
                .shadow(egui::Shadow {
                    offset: [0, 12],
                    blur: 40,
                    spread: 0,
                    color: Color32::from_black_alpha(130),
                }),
        )
        .show(ctx, |ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            egui::ScrollArea::vertical()
                .id_salt("price-alert-form")
                .max_height(MAX_FORM_HEIGHT.min(ctx.content_rect().height() - 140.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::same(INSET as i8))
                        .show(ui, |ui| {
                            ui.set_width(WIDTH - INSET * 2.0);
                            if form(ui, state, endpoints, store, now_ms) {
                                outcome = Some(PriceAlertEditorOutcome::OpenWebhookSettings);
                            }
                        });
                });
            let (line, _) = ui.allocate_exact_size(Vec2::new(WIDTH, 1.0), Sense::hover());
            ui.painter().hline(
                line.x_range(),
                line.center().y,
                Stroke::new(1.0, theme::separator()),
            );
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(INSET as i8, 16))
                .show(ui, |ui| {
                    ui.set_width(WIDTH - INSET * 2.0);
                    if let Some(footer) = footer(ui, state, now_ms) {
                        outcome = Some(footer);
                    }
                });
        });
    // The top sheet owns Enter, Escape and the backdrop, including its closing frame.
    if let Some(picker) = state
        .market_picker
        .as_mut()
        .filter(|picker| picker.is_open())
    {
        return match picker.show_for_script(ctx)? {
            ScriptPick::Settings(source) => {
                Some(PriceAlertEditorOutcome::OpenMarketSettings(source))
            }
            ScriptPick::Market(instrument) => {
                if state
                    .draft
                    .switch_market(AlertAsset::from_instrument(instrument))
                {
                    state.identical = false;
                    state.focus_value = true;
                    ctx.request_repaint();
                }
                None
            }
        };
    }
    if state.confirming_delete {
        let original = state.draft.existing()?;
        let decision = kit::confirm(
            ctx,
            modal_id.with("delete"),
            &kit::Confirm {
                icon: Icon::Trash,
                title: tr!("Delete this alert?"),
                message: &tr!(
                    "The {symbol} alert is removed. Its trigger history is kept.",
                    symbol = original.asset.symbol
                ),
                destructive: tr!("Delete"),
            },
        )?;
        state.confirming_delete = false;
        return (decision == kit::ConfirmOutcome::Confirmed)
            .then(|| PriceAlertEditorOutcome::Delete(Box::new(original.clone())));
    }
    // A click on the dimmed area around the sheet cancels it, like Escape. A click that only
    // closed a pop-up (a menu, the date picker) does not, nor does the second click of a double
    // click whose first one opened the sheet.
    let outside = &shown.backdrop_response;
    if outside.clicked() && !outside.double_clicked() && !shown.any_popup_open {
        outcome = Some(PriceAlertEditorOutcome::Cancel);
    }
    let escape = escape.pressed(ctx, &shown);
    let enter = ctx.input(|input| crate::ui::shortcut::OPEN_ROW.peek(input));
    let typing_message = ctx.memory(|memory| {
        memory.has_focus(
            Id::unique("price-alert-webhooks")
                .with("message")
                .with("text"),
        )
    });
    if escape {
        outcome = Some(PriceAlertEditorOutcome::Cancel);
    } else if !blocked
        && (submit || enter && !typing_message)
        && outcome.is_none()
        && state.draft.can_save()
    {
        outcome = state
            .draft
            .result(now_ms)
            .map(|alert| PriceAlertEditorOutcome::Save(Box::new(alert)));
    }
    outcome
}

fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.label(kit::text(
        title,
        size::SUBHEADLINE + 1.0,
        SEMIBOLD,
        theme::text_primary(),
    ));
}

fn hint(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(kit::text(text, size::CAPTION + 0.5, kit::REGULAR, color)).wrap());
}

/// Returns whether "Add in Settings" was clicked in the webhook section.
fn form(
    ui: &mut egui::Ui,
    state: &mut PriceAlertEditorState,
    endpoints: &[WebhookEndpoint],
    store: &SharedStore,
    now_ms: i64,
) -> bool {
    if header(ui, state) {
        let picker = state
            .market_picker
            .get_or_insert_with(|| Box::new(SymbolPicker::new(store.clone())));
        let market = &state.draft.asset().instrument;
        picker.open_for_script(&market.symbol, Some(market.source));
        ui.ctx().request_repaint();
    }
    ui.add_space(18.0);
    price_card(ui, state);
    if let Some(note) = state.draft.freshness_note() {
        ui.add_space(8.0);
        hint(ui, &note, theme::text_secondary());
    }
    ui.add_space(18.0);

    state.options.subject(ui, store, &mut state.draft, now_ms);
    ui.add_space(14.);
    let measure = state.draft.watch.measure;
    if measure != Measure::Volume {
        section_title(
            ui,
            if measure == Measure::Price {
                tr!("Alert me when the price")
            } else {
                tr!("Direction")
            },
        );
        ui.add_space(8.0);
        let items: Vec<kit::TabItem<Direction>> = Direction::ALL
            .into_iter()
            .filter(|d| measure == Measure::Price || !d.is_percent())
            .map(|direction| kit::TabItem {
                value: direction,
                title: direction.title(),
                icon: direction_icon(direction),
                count: 0,
            })
            .collect();
        let before = state.draft.direction;
        kit::tab_bar_tight(
            ui,
            Id::unique("price-alert-direction"),
            &items,
            &mut state.draft.direction,
        );
        if state.draft.direction != before {
            state.focus_value = true;
        }
        ui.add_space(8.0);
        hint(ui, state.draft.direction.blurb(), theme::text_secondary());
        ui.add_space(18.0);
    }
    if matches!(measure, Measure::Price | Measure::Volume) {
        value_section(ui, state);
        ui.add_space(18.0);
    }

    // How often: a slim row, since most alerts keep the default.
    ui.horizontal(|ui| {
        ui.label(kit::text(
            tr!("How often"),
            size::SUBHEADLINE + 1.0,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            kit::segmented(
                ui,
                Id::unique("price-alert-frequency"),
                &[
                    (AlertFrequency::Once, tr!("Once")),
                    (AlertFrequency::EveryTime, tr!("Every time")),
                ],
                &mut state.draft.frequency,
            );
        });
    })
    .response
    .on_hover_text(if state.draft.frequency == AlertFrequency::Once {
        tr!("Fires once, then waits until you turn it back on.")
    } else {
        tr!("Fires on each crossing, re-arming in between.")
    });
    ui.add_space(18.0);

    state.options.rules(ui, &mut state.draft);
    ui.add_space(14.);
    let note_id = Id::unique("price-alert-note");
    let focused = ui.memory(|memory| memory.has_focus(note_id));
    kit::field_frame(focused).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            icons::inline(ui, Icon::List, 13.0, theme::text_secondary());
            let width = ui.available_width();
            kit::plain_field(
                ui,
                note_id,
                &mut state.draft.note,
                tr!("Add a note (optional)"),
                size::BODY,
                kit::REGULAR,
                width,
            );
        });
    });
    ui.add_space(18.0);

    sound_section(ui, &mut state.draft, &mut state.sound_open);
    ui.add_space(18.0);

    state.delivery.price(ui, store, &mut state.draft);
    ui.add_space(18.0);
    let context = state.draft.example_context(now_ms);
    let mut message = std::mem::take(&mut state.draft.webhook_message);
    let open_settings = picker::send_section(
        ui,
        Id::unique("price-alert-webhooks"),
        &mut state.draft.sends_to_webhooks,
        &mut state.draft.webhook_ids,
        endpoints,
        Some((&mut message, &context)),
    );
    state.draft.webhook_message = message;

    if state.identical {
        ui.add_space(18.0);
        kit::notice_card(
            ui,
            Icon::TriangleFill,
            kit::ORANGE,
            tr!("An identical alert already exists"),
            Some(tr!("Saving adds a second one that fires at the same time.")),
            None,
        );
    }
    open_settings
}

/// The sound this alert plays: a card with a switch, which folds the sound, a button to hear it
/// and how often it repeats. Folded, it says what is chosen.
fn sound_section(ui: &mut egui::Ui, draft: &mut PriceAlertDraft, open: &mut bool) {
    let detail = if draft.sound_enabled {
        tr!(
            "{sound} · {repeat}",
            sound = draft.picked_sound.sound.label(),
            repeat = draft.picked_sound.repeat.label()
        )
    } else {
        tr!("Play a sound when this alert triggers.").to_string()
    };
    let mut picked = draft.picked_sound;
    kit::folding_toggle_card(
        ui,
        Id::unique("price-alert-sound"),
        Icon::Waveform,
        tr!("Sound alert"),
        &detail,
        &mut draft.sound_enabled,
        open,
        |ui| {
            option_label(ui, tr!("Sound"));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // The choices take what the button leaves, so both rows span the card.
                let play = kit::sheet_button_width(ui, tr!("Play"), false);
                let sounds: Vec<(AlertSound, &str)> = AlertSound::ALL
                    .iter()
                    .map(|sound| (*sound, sound.label()))
                    .collect();
                kit::segmented_filling(
                    ui,
                    Id::unique("price-alert-sound-pick"),
                    &sounds,
                    &mut picked.sound,
                    ui.available_width() - play - 8.0,
                );
                // Hearing it needs no alert to fire; the master switch is for alerts, not for this.
                if kit::sheet_button_beside_segments(ui, tr!("Play")).clicked() {
                    SystemSounder.play_alert(picked);
                }
            });
            ui.add_space(14.0);
            option_label(ui, tr!("Repeat"));
            let repeats: Vec<(AlertSoundRepeat, String)> = AlertSoundRepeat::ALL
                .iter()
                .map(|repeat| (*repeat, repeat.label()))
                .collect();
            let repeats: Vec<(AlertSoundRepeat, &str)> = repeats
                .iter()
                .map(|(repeat, label)| (*repeat, label.as_str()))
                .collect();
            kit::segmented_filling(
                ui,
                Id::unique("price-alert-sound-repeat"),
                &repeats,
                &mut picked.repeat,
                ui.available_width(),
            );
        },
    );
    draft.picked_sound = picked;
}

/// The name of an option, above its control.
fn option_label(ui: &mut egui::Ui, label: &str) {
    ui.label(kit::text(
        label,
        size::SUBHEADLINE,
        kit::REGULAR,
        theme::text_secondary(),
    ));
    ui.add_space(4.0);
}

fn header(ui: &mut egui::Ui, state: &PriceAlertEditorState) -> bool {
    let asset = state.draft.asset();
    let symbol = asset.source().display_symbol(&asset.instrument.symbol);
    let switch = state.draft.can_switch_market();
    let (row, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 46.0),
        if switch {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let icon = Rect::from_min_size(row.min + Vec2::new(0.0, 1.0), Vec2::splat(40.0));
    super::alert_icon(ui, icon, state.draft.asset());
    kit::source_badge(ui, icon, state.draft.asset().source());
    let left = icon.right() + 3.0 + 14.0;
    let width = row.right() - left - if switch { 24. } else { 0. };
    let title = kit::galley(
        ui,
        if state.draft.is_new() {
            tr!("Create Price Alert")
        } else {
            tr!("Edit Price Alert")
        },
        size::TITLE2 + 1.0,
        SEMIBOLD,
        theme::text_primary(),
        width,
    );
    let source = asset.source().name_beside(&asset.instrument.symbol);
    let description = if asset.name == asset.symbol || asset.name == symbol {
        format!("{symbol} · {source}")
    } else {
        format!("{symbol} · {} · {source}", asset.name)
    };
    let subtitle = kit::galley(
        ui,
        &description,
        size::SUBHEADLINE + 1.0,
        kit::REGULAR,
        theme::text_secondary(),
        width,
    );
    let top = row.center().y - (title.size().y + 2.0 + subtitle.size().y) / 2.0;
    let title_height = title.size().y;
    ui.painter()
        .galley(Pos2::new(left, top), title, theme::text_primary());
    ui.painter().galley(
        Pos2::new(left, top + title_height + 2.0),
        subtitle,
        theme::text_secondary(),
    );
    if !switch {
        return false;
    }
    let label = tr!("Symbol: {symbol}. Search for another", symbol = symbol);
    let response = crate::ui::accessibility::label(response, label.clone())
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(row.right() - 10., row.center().y),
            Vec2::splat(13.),
        ),
        Icon::ChevronDown,
        if response.hovered() {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    response.clicked()
}

fn price_card(ui: &mut egui::Ui, state: &PriceAlertEditorState) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 66.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 12.0, theme::quaternary(0.35));
    painter.rect_stroke(
        rect,
        12.0,
        Stroke::new(1.0, kit::hairline()),
        egui::StrokeKind::Inside,
    );
    let caption = kit::galley(
        ui,
        tr!("Current price"),
        size::CAPTION + 0.5,
        kit::REGULAR,
        theme::text_secondary(),
        200.0,
    );
    let value = kit::digits(
        ui,
        &state
            .draft
            .current_price()
            .map_or_else(|| "—".to_owned(), |price| state.draft.format_price(price)),
        size::TITLE2 + 1.0,
        SEMIBOLD,
        theme::text_primary(),
        rect.width() - 160.0,
    );
    let top = rect.center().y - (caption.size().y + 2.0 + value.size().y) / 2.0;
    let caption_height = caption.size().y;
    ui.painter().galley(
        Pos2::new(rect.left() + 14.0, top),
        caption,
        theme::text_secondary(),
    );
    ui.painter().galley(
        Pos2::new(rect.left() + 14.0, top + caption_height + 2.0),
        value,
        theme::text_primary(),
    );
    let (label, tone) = price_badge(
        state.draft.current_price().is_some(),
        state.draft.asset().data_delay(),
    );
    kit::paint_status_badge(ui, rect.right() - 14.0, rect.center().y, &label, tone);
}

/// What the current price card says of its price: "Live" only for a market published as it trades.
fn price_badge(has_price: bool, delay: Option<std::time::Duration>) -> (String, kit::Tone) {
    match (has_price, delay) {
        (false, _) => (tr!("No price yet").to_owned(), kit::Tone::Warning),
        (true, Some(delay)) => (crate::model::labels::data_delay(delay), kit::Tone::Warning),
        (true, None) => (tr!("Live").to_owned(), kit::Tone::Good),
    }
}

/// The value input with its label in front of it, like a row in a settings form.
fn value_field(ui: &mut egui::Ui, id: Id, label: &str, content: impl FnOnce(&mut egui::Ui, bool)) {
    let focused = ui.memory(|memory| memory.has_focus(id));
    // Clicking anywhere on the row, label included, focuses the field. The hit area is last
    // frame's row, registered before the contents so the currency menu still gets its clicks.
    let row_key = id.with("row");
    let row_clicked = ui
        .data(|data| data.get_temp::<Rect>(row_key))
        .is_some_and(|rect| {
            ui.interact(rect, row_key, Sense::click())
                .on_hover_cursor(egui::CursorIcon::Text)
                .clicked()
        });
    let response = kit::field_frame(focused)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(kit::text(
                    label,
                    size::SUBHEADLINE + 1.0,
                    kit::MEDIUM,
                    theme::text_secondary(),
                ));
                let (divider, _) = ui.allocate_exact_size(Vec2::new(1.0, 18.0), Sense::hover());
                ui.painter().vline(
                    divider.center().x,
                    divider.y_range(),
                    Stroke::new(1.0, theme::separator()),
                );
                content(ui, focused);
            });
        })
        .response;
    ui.data_mut(|data| data.insert_temp(row_key, response.rect));
    // After the text box exists: its own press check gives up a focus taken before it, as the
    // press was not on it.
    if row_clicked {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
}

/// Puts the caret in a number's field with all of it selected, so that typing replaces it.
fn focus_all(ui: &egui::Ui, field: &egui::Response, value: &str) {
    field.request_focus();
    let mut typed = egui::TextEdit::load_state(ui.ctx(), field.id).unwrap_or_default();
    typed
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(value.chars().count()),
        )));
    typed.store(ui.ctx(), field.id);
}

fn value_section(ui: &mut egui::Ui, state: &mut PriceAlertEditorState) {
    let focus = std::mem::take(&mut state.focus_value);
    if state.draft.watch.measure == Measure::Volume {
        let id = Id::unique("price-alert-volume");
        value_field(ui, id, tr!("Minimum volume"), |ui, _| {
            let response = kit::plain_field(
                ui,
                id,
                &mut state.draft.target,
                "0",
                15.,
                SEMIBOLD,
                ui.available_width(),
            );
            if focus {
                focus_all(ui, &response, &state.draft.target);
            }
        });
        return;
    }
    if state.draft.direction.is_percent() {
        let id = Id::unique("price-alert-percent");
        value_field(ui, id, tr!("Percent change"), |ui, _| {
            let width = ui.available_width() - 24.0;
            let response =
                kit::plain_field(ui, id, &mut state.draft.percent, "0", 15.0, SEMIBOLD, width);
            if focus {
                focus_all(ui, &response, &state.draft.percent);
            }
            ui.label(kit::text("%", 15.0, kit::REGULAR, theme::text_secondary()));
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for option in PERCENT_OPTIONS {
                let text = option.to_string();
                if kit::value_chip(ui, &format!("{option}%"), state.draft.percent == text).clicked()
                {
                    state.draft.percent = text;
                }
            }
        });
        if state.draft.watch.list.is_some() {
            ui.add_space(8.);
            hint(
                ui,
                tr!("Each market starts from its first eligible price."),
                theme::text_secondary(),
            );
        } else if let Some(blocker) = state.draft.percentage_blocker() {
            ui.add_space(8.0);
            hint(ui, blocker, kit::ORANGE);
        } else if let Some(level) = state
            .draft
            .condition()
            .and_then(|condition| condition.target())
        {
            ui.add_space(8.0);
            hint(
                ui,
                &tr!("Fires at {price}", price = state.draft.format_price(level)),
                theme::text_secondary(),
            );
        }
        return;
    }

    let id = Id::unique("price-alert-target");
    let mut unit = state.draft.unit();
    let asset = state.draft.asset().clone();
    let group = state.draft.watch.list.is_some();
    value_field(ui, id, tr!("Target price"), |ui, _| {
        if !group {
            ui.label(kit::text(
                unit.glyph(&asset),
                15.0,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        }
        let width = if group {
            ui.available_width()
        } else {
            ui.available_width() - 52.0
        };
        let response = kit::plain_field(
            ui,
            id,
            &mut state.draft.target,
            "0.00",
            15.0,
            SEMIBOLD,
            width,
        );
        if focus {
            focus_all(ui, &response, &state.draft.target);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !group {
                currency_menu(ui, &asset, &mut unit);
            }
        });
    });
    state.draft.set_unit(unit);
    if group {
        return;
    }
    let offsets = state.draft.offset_options();
    if !offsets.is_empty() {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for offset in offsets {
                if kit::value_chip(
                    ui,
                    &offset.label(),
                    state.draft.target == offset.target_text,
                )
                .clicked()
                {
                    state.draft.target = offset.target_text;
                }
            }
        });
    }
    if let Some((text, tone)) = state.draft.target_hint() {
        ui.add_space(8.0);
        hint(
            ui,
            &text,
            match tone {
                HintTone::Warning => kit::ORANGE,
                HintTone::Neutral => theme::text_secondary(),
            },
        );
    }
}

/// The currency the alert is checked in, as a borderless menu at the end of the price field.
fn currency_menu(ui: &mut egui::Ui, asset: &AlertAsset, unit: &mut PriceUnit) {
    let label = kit::galley(
        ui,
        &unit.short_label(asset),
        size::BODY - 0.5,
        SEMIBOLD,
        theme::text_primary(),
        60.0,
    );
    let (rect, response) =
        ui.allocate_exact_size(label.size() + Vec2::new(22.0, 6.0), Sense::click());
    let response = crate::ui::accessibility::label(response, tr!("Currency"))
        .on_hover_text(tr!("Currency the alert is checked in"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() {
        ui.painter().rect_filled(rect, 5.0, kit::primary(0.08));
    }
    ui.painter().galley(
        Pos2::new(rect.left() + 4.0, rect.center().y - label.size().y / 2.0),
        label,
        theme::text_primary(),
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            Pos2::new(rect.right() - 7.0, rect.center().y),
            Vec2::splat(8.0),
        ),
        Icon::ChevronUpDown,
        theme::text_secondary(),
    );
    let choices = PriceUnit::choices(asset);
    let labels: Vec<String> = choices
        .iter()
        .map(|choice| choice.menu_label(asset))
        .collect();
    kit::fitted_menu(ui, &response, egui::RectAlign::BOTTOM_END, &labels, |ui| {
        for (option, label) in choices.iter().copied().zip(&labels) {
            let icon = if option == *unit {
                Icon::Check
            } else {
                Icon::Circle
            };
            // Only the chosen one carries a mark.
            if kit::menu_item_marked(ui, icon, label, option == *unit) {
                *unit = option;
                ui.close();
            }
        }
    });
}

fn footer(
    ui: &mut egui::Ui,
    state: &mut PriceAlertEditorState,
    now_ms: i64,
) -> Option<PriceAlertEditorOutcome> {
    let mut outcome = None;
    let problem = state.draft.problem(now_ms);
    let summary = problem
        .map(str::to_owned)
        .or_else(|| state.draft.summary())
        .unwrap_or_else(|| state.draft.missing().to_owned());
    hint(ui, &summary, theme::text_secondary());
    ui.add_space(10.);
    let label = if state.draft.is_new() {
        tr!("Create Alert")
    } else {
        tr!("Save Changes")
    };
    let gap = 12.;
    let pair = kit::sheet_button_width(ui, label, true)
        + gap
        + kit::sheet_button_width(ui, tr!("Cancel"), false);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(gap, 6.);
        if !state.draft.is_new()
            && kit::destructive_sheet_button(ui, Icon::Trash, tr!("Delete…")).clicked()
        {
            state.confirming_delete = true;
        }
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width().max(pair), 30.),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if kit::sheet_button(ui, label, true, problem.is_none() && state.draft.can_save())
                    .clicked()
                {
                    outcome = state
                        .draft
                        .result(now_ms)
                        .map(|alert| PriceAlertEditorOutcome::Save(Box::new(alert)));
                }
                if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                    outcome = Some(PriceAlertEditorOutcome::Cancel);
                }
            },
        );
    });
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::ui::render_tests::Screen;
    use local_charts_market_core::{DataSource, InstrumentId};

    fn test_store() -> SharedStore {
        std::sync::Arc::new(std::sync::Mutex::new(
            crate::store::Store::open_in_memory().unwrap(),
        ))
    }

    /// The sound card is one place: a click on its header turns it on and opens it, the next folds
    /// it down to what is chosen, and the one after opens it again.
    #[test]
    fn the_sound_card_opens_folds_and_says_what_is_chosen() {
        use crate::model::alert::{AlertSoundChoice, AlertSoundRepeat};
        use crate::ui::render_tests::Clicker;
        let mut draft = PriceAlertDraft::new(
            AlertAsset::new(
                local_charts_market_core::InstrumentId::new(
                    local_charts_market_core::DataSource::Binance,
                    "BTCUSDT",
                ),
                "BTC",
                "Bitcoin",
            ),
            None,
        );
        draft.picked_sound = AlertSoundChoice {
            sound: AlertSound::Bell,
            repeat: AlertSoundRepeat::Twice,
        };
        let mut open = false;
        let mut screen = Clicker::new(egui::vec2(480.0, 400.0));
        let frame = |screen: &mut Clicker, draft: &mut PriceAlertDraft, open: &mut bool| {
            screen.frame(Vec::new(), &mut |ui| sound_section(ui, draft, open));
            screen.words()
        };
        let words = frame(&mut screen, &mut draft, &mut open);
        assert!(words.contains(&"Play a sound when this alert triggers.".to_owned()));
        assert!(!words.contains(&"Play".to_owned()), "off: no options");

        screen.click_text("Sound alert", &mut |ui| {
            sound_section(ui, &mut draft, &mut open)
        });
        assert!(
            draft.sound_enabled && open,
            "a click turns it on and opens it"
        );
        let words = frame(&mut screen, &mut draft, &mut open);
        assert!(words.contains(&"Play".to_owned()));
        assert!(words.contains(&"Repeat".to_owned()));

        screen.click_text("Sound alert", &mut |ui| {
            sound_section(ui, &mut draft, &mut open)
        });
        assert!(draft.sound_enabled && !open, "the next click only folds it");
        let words = frame(&mut screen, &mut draft, &mut open);
        assert!(!words.contains(&"Play".to_owned()));
        assert!(
            words.contains(&"Bell · 2 times".to_owned()),
            "folded, it says what is chosen: {words:?}"
        );

        screen.click_text("Sound alert", &mut |ui| {
            sound_section(ui, &mut draft, &mut open)
        });
        assert!(draft.sound_enabled && open, "and the one after opens it");
    }

    /// A press anywhere on the row, past the typed number included, focuses the number.
    #[test]
    fn a_press_on_the_blank_part_of_the_value_row_focuses_the_number() {
        use crate::ui::render_tests::Clicker;
        let id = Id::unique("price-alert-focus-test");
        let mut text = "65000".to_owned();
        let mut body = |ui: &mut egui::Ui| {
            value_field(ui, id, "Price", |ui, _| {
                kit::plain_field(ui, id, &mut text, "0", 15.0, SEMIBOLD, 60.0);
            });
        };
        let mut screen = Clicker::new(egui::vec2(480.0, 200.0));
        screen.frame(Vec::new(), &mut body);
        screen.click_at(egui::Pos2::new(420.0, 20.0), &mut body);
        assert!(screen.context().memory(|memory| memory.has_focus(id)));
    }

    #[test]
    fn escape_while_editing_keeps_the_price_alert_draft() {
        use crate::ui::kit::focus::testing::{key, type_into};
        let store = test_store();
        let mut screen = Screen::new(egui::vec2(960.0, 620.0));
        let ctx = screen.ctx.clone();
        let mut state = PriceAlertEditorState::new(asset(), None);
        let mut frame = |events: Vec<egui::Event>| {
            let mut result = None;
            let taking_picture = events.is_empty();
            let output = screen.run(events, |ui| {
                result = show(ui.ctx(), &mut state, &[], &store, 5000)
            });
            if taking_picture {
                screen.save("min-price-alert", output);
            }
            result
        };
        type_into(
            &ctx,
            Id::unique("price-alert-target"),
            Some("250"),
            |events| {
                assert!(frame(events).is_none());
            },
        );
        let escape = || vec![key(egui::Key::Escape, egui::Modifiers::NONE)];
        assert!(frame(escape()).is_none());
        assert!(matches!(
            frame(escape()),
            Some(PriceAlertEditorOutcome::Cancel)
        ));
        assert_eq!(state.draft.target, "250");
        assert!(!ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    }

    #[test]
    fn primary_enter_submits_only_a_valid_alert() {
        let store = test_store();
        use egui::{Event, Key, Modifiers as M};
        let mut screen = Screen::new(egui::vec2(920., 780.));
        let modifiers = M::COMMAND
            | if crate::ui::shortcut::is_mac() {
                M::MAC_CMD
            } else {
                M::CTRL
            };
        let mut press = |state: &mut PriceAlertEditorState| {
            let mut result = None;
            let keys = [true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed,
                    modifiers,
                    repeat: false,
                })
                .collect();
            let _ = screen.run(keys, |ui| {
                result = show(ui.ctx(), state, &[], &store, 5000).or(result.take());
            });
            result
        };
        assert!(press(&mut PriceAlertEditorState::new(asset(), None)).is_none());
        let alert = PriceAlert::new(
            asset(),
            crate::model::alert::AlertCondition::CrossesAbove { target: 250. },
            100,
        );
        let mut edit = PriceAlertEditorState::new(asset(), Some(alert.clone()));
        assert!(
            matches!(press(&mut edit),Some(PriceAlertEditorOutcome::Save(saved)) if saved.id==alert.id)
        );
    }

    #[test]
    fn quick_targets_move_the_level_without_changing_direction() {
        use crate::ui::render_tests::Clicker;
        let mut state = PriceAlertEditorState::new(asset(), None);
        state.draft.direction = Direction::Below;
        state.draft.set_current_price(Some(200.));
        let mut screen = Clicker::new(egui::vec2(480., 240.));
        for (label, target) in [("−3%", 194.), ("+3%", 206.), ("0%", 200.)] {
            let mut draw = |ui: &mut egui::Ui| value_section(ui, &mut state);
            screen.frame(vec![], &mut draw);
            screen.click_text(label, &mut draw);
            assert_eq!(state.draft.direction, Direction::Below);
            assert_eq!(state.draft.parsed_target(), Some(target));
        }
    }

    #[test]
    fn the_percent_change_field_uses_the_interface_language() {
        crate::i18n::with_locale(Locale::PSEUDO, || {
            let mut state = PriceAlertEditorState::new(asset(), None);
            let mut screen = Screen::new(egui::vec2(480., 240.));
            for direction in [Direction::Rises, Direction::Falls] {
                state.draft.direction = direction;
                let output = screen.run(vec![], |ui| value_section(ui, &mut state));
                let words = Screen::words(&output);
                assert!(
                    words.iter().any(|s| s == tr!("Percent change")),
                    "{words:?}"
                );
            }
        });
    }

    #[test]
    fn the_editor_offers_symbol_search_for_new_and_saved_alerts() {
        use crate::ui::render_tests::Clicker;
        let saved = PriceAlert::new(
            asset(),
            crate::model::alert::AlertCondition::Crosses { target: 200. },
            1,
        );
        for existing in [None, Some(saved)] {
            let mut screen = Clicker::new(egui::vec2(480., 240.));
            let state = PriceAlertEditorState::new(asset(), existing);
            screen.frame(vec![], &mut |ui| {
                header(ui, &state);
            });
            screen.rect_of("Symbol: BTCUSDT. Search for another");
        }
    }

    #[test]
    fn enter_in_the_symbol_picker_replaces_the_market_and_does_not_save() {
        use crate::ui::render_tests::Clicker;
        let store = test_store();
        let mut state = PriceAlertEditorState::new(asset(), None);
        state.market_picker = Some(Box::new(SymbolPicker::offline(store.clone())));
        state.draft.target = "180".into();
        state.draft.set_current_price(Some(200.));
        let mut screen = Clicker::new(egui::vec2(960., 820.));
        egui_extras::install_image_loaders(&screen.context());
        let picker_open = std::cell::Cell::new(false);
        let mut draw = |ui: &mut egui::Ui| {
            let picking = state.market_picker.as_ref().unwrap().is_open();
            let result = show(ui.ctx(), &mut state, &[], &store, 1);
            picker_open.set(state.market_picker.as_ref().unwrap().is_open());
            assert!(
                result.is_none(),
                "editor returned {result:?} while picking={picking}, events={:?}",
                ui.input(|input| input.events.clone())
            );
        };
        for _ in 0..4 {
            screen.frame(vec![], &mut draw);
        }
        assert!(screen.rects_of("Delete…").is_empty());
        screen.save("alert-choose-market", &mut draw);
        screen.click_text("Create Price Alert", &mut draw);
        assert!(picker_open.get(), "the header must open the picker");
        let spread = "BINANCE:BTCUSDT-COINBASE:BTC-USD";
        screen.frame(vec![egui::Event::Text(spread.into())], &mut draw);
        for _ in 0..5 {
            screen.frame(vec![], &mut draw);
        }
        screen.press_key(egui::Key::Enter, &mut draw);
        assert_eq!(
            state.draft.asset().instrument,
            InstrumentId::new(DataSource::Formula, spread)
        );
        assert!(state.draft.target.is_empty());
        assert_eq!(state.draft.current_price(), None);
    }

    /// Escape in the number first ends the typing, then closes the sheet, and each press is spent.
    #[test]
    fn escape_ends_typing_before_it_cancels_the_alert() {
        let store = test_store();
        let mut screen = Screen::new(egui::vec2(920., 780.));
        let mut state = PriceAlertEditorState::new(asset(), None);
        let mut frame = |events: Vec<egui::Event>| {
            let (mut outcome, mut left_over) = (None, false);
            let _ = screen.run(events, |ui| {
                outcome = show(ui.ctx(), &mut state, &[], &store, 5000).or(outcome.take());
                left_over = ui.input(|input| input.key_pressed(egui::Key::Escape));
            });
            (outcome, left_over)
        };
        let escape = || {
            vec![crate::ui::kit::focus::testing::key(
                egui::Key::Escape,
                egui::Modifiers::NONE,
            )]
        };
        frame(Vec::new());
        frame(vec![egui::Event::Text("65000".into())]);
        assert_eq!(frame(escape()).0, None, "the draft is not thrown away");
        frame(Vec::new());
        assert_eq!(
            frame(escape()),
            (Some(PriceAlertEditorOutcome::Cancel), false)
        );
        assert_eq!(state.draft.target, "65000");
    }

    /// The first click of a double click on the chart opens the sheet; its second lands beside it.
    #[test]
    fn the_double_click_that_opened_the_sheet_does_not_close_it_and_a_later_click_does() {
        let store = test_store();
        let mut screen = Screen::new(egui::vec2(920., 780.));
        let mut state = PriceAlertEditorState::new(asset(), None);
        let beside = egui::pos2(900.0, 400.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: beside,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let click = || vec![button(true), button(false)];
        let mut frame = |open: bool, events: Vec<egui::Event>| {
            let mut outcome = None;
            let _ = screen.run(events, |ui| {
                if open {
                    outcome = show(ui.ctx(), &mut state, &[], &store, 5000).or(outcome.take());
                }
            });
            outcome
        };
        frame(false, vec![egui::Event::PointerMoved(beside)]);
        // The sheet opens in the frame of the first click and answers from the second one on.
        frame(true, click());
        frame(true, Vec::new());
        assert_eq!(frame(true, click()), None);
        // Longer than a double click takes.
        for _ in 0..10 {
            assert_eq!(frame(true, Vec::new()), None);
        }
        assert_eq!(frame(true, click()), Some(PriceAlertEditorOutcome::Cancel));
    }

    #[test]
    fn a_late_price_is_not_called_live() {
        let late = Some(std::time::Duration::from_secs(900));
        assert_eq!(price_badge(true, late).0, "15 min delayed");
        assert_eq!(price_badge(true, None).0, "Live");
        assert_eq!(price_badge(false, late).0, "No price yet");
    }

    fn asset() -> AlertAsset {
        AlertAsset::new(
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTC",
            "Bitcoin",
        )
    }

    /// How much of the sheet must come out unbounded in a locale. The pseudo-locale is longer
    /// than any real language; a row of five titles may then ellipsize, but the segments must
    /// still stay in the sheet.
    #[derive(Clone, Copy)]
    enum Cuts {
        Nothing,
        NotInTheRow,
        RowMayCut,
    }

    /// Draws the sheet in `locale` and checks its condition row: every type on screen, the last
    /// segment inside the sheet, and the titles whole where the language has a real length.
    fn the_row_fits(locale: Locale, cuts: Cuts) {
        let store = test_store();
        crate::i18n::with_locale(locale, || {
            let mut screen = Screen::new(egui::vec2(560.0, 1000.0));
            let mut state = PriceAlertEditorState::new(asset(), None);
            let mut output = None;
            for _ in 0..4 {
                output = Some(screen.run(Vec::new(), |ui| {
                    show(ui.ctx(), &mut state, &[], &store, 0);
                }));
            }
            let output = output.expect("the sheet drew");
            let words = Screen::words(&output);
            let titles: Vec<&str> = Direction::ALL
                .iter()
                .map(|direction| direction.title())
                .collect();
            for title in &titles {
                assert!(
                    words.iter().any(|word| word == title),
                    "{locale:?}: {title:?} is not on screen"
                );
            }
            // The modal is centred in the 560 pt screen, so it starts at 40 pt. The title's own
            // right edge is what may hang past the sheet: its left edge alone would pass even
            // with the title painted 24 pt out into the backdrop.
            let sheet_right = (560.0 - WIDTH) / 2.0 + WIDTH;
            let form_right = sheet_right - INSET;
            let last = Screen::rect_of(&output, titles[4]).expect("the fifth title drew");
            assert!(
                last.right() <= form_right + 0.5,
                "{locale:?}: the fifth title ends at {}, past the sheet's {form_right}",
                last.right()
            );
            let truncated = Screen::truncated_text(&output);
            match cuts {
                Cuts::Nothing => assert!(truncated.is_empty(), "{locale:?} cut {truncated:?}"),
                Cuts::NotInTheRow => {
                    for title in &titles {
                        assert!(
                            !truncated.iter().any(|text| text == title),
                            "{locale:?} cut the condition {title:?}: {truncated:?}"
                        );
                    }
                }
                Cuts::RowMayCut => {}
            }
        });
    }

    #[test]
    fn all_five_condition_types_fit_one_row() {
        the_row_fits(Locale::ENGLISH, Cuts::Nothing);
        // Polish is the measured worst case (252 pt of titles against a 432 pt form), and any
        // longer pl/de/zh/hi translation must fail here rather than start to ellipsize.
        for locale in Locale::all().filter(|locale| locale.is_natural()) {
            the_row_fits(locale, Cuts::NotInTheRow);
        }
    }

    #[test]
    fn the_condition_row_stays_inside_the_sheet_in_the_pseudo_locale() {
        the_row_fits(Locale::PSEUDO, Cuts::RowMayCut);
    }

    #[test]
    #[ignore = "renders sample sheets for visual inspection"]
    fn gallery_of_the_price_alert_sound() {
        use crate::model::alert::{AlertSoundChoice, AlertSoundRepeat};
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::theme::AppTheme;
        use local_charts_market_core::{DataSource, InstrumentId};
        if gallery_dir().is_none() {
            return;
        }
        let asset = AlertAsset::new(
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTC",
            "Bitcoin",
        );
        for (name, theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            for case in ["off", "folded", "open"] {
                let store = test_store();
                let mut state = PriceAlertEditorState::new(asset.clone(), None);
                state.draft.sound_enabled = case != "off";
                state.sound_open = case == "open";
                state.draft.picked_sound = AlertSoundChoice {
                    sound: AlertSound::Bell,
                    repeat: AlertSoundRepeat::Twice,
                };
                let mut screen = Screen::new(egui::vec2(640.0, 900.0));
                egui_extras::install_image_loaders(&screen.ctx);
                crate::ui::theme::apply(&screen.ctx, theme);
                let mut last = None;
                for _ in 0..9 {
                    crate::ui::theme::sync(&screen.ctx);
                    last = Some(screen.run(Vec::new(), |ui| {
                        let _ = show(ui.ctx(), &mut state, &[], &store, 1_000);
                    }));
                }
                screen.save(&format!("price-alert-sound-{case}-{name}"), last.unwrap());
            }
            // The card by itself, whole, as the documentation shows it.
            let mut draft = PriceAlertDraft::new(asset.clone(), None);
            draft.sound_enabled = true;
            draft.picked_sound = AlertSoundChoice {
                sound: AlertSound::Bell,
                repeat: AlertSoundRepeat::Twice,
            };
            let mut open = true;
            let mut screen = Screen::new(egui::vec2(480.0, 250.0));
            crate::ui::theme::apply(&screen.ctx, theme);
            let mut last = None;
            for _ in 0..9 {
                crate::ui::theme::sync(&screen.ctx);
                last = Some(screen.run(Vec::new(), |ui| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().inner_margin(egui::Margin::same(8)))
                        .show(ui, |ui| sound_section(ui, &mut draft, &mut open));
                }));
            }
            screen.save(&format!("price-alert-sound-card-{name}"), last.unwrap());
        }
    }
}
