//! Chart settings. The navigation stays fixed while the current page scrolls.
//! On a narrow window the same destinations live in a single page picker.

mod appearance;
pub(in crate::ui) mod canvas;
pub(in crate::ui) mod compare;
mod events;
pub(crate) use events::{EventData, EventStatus};
mod indicators;
pub(in crate::ui) mod overlay;
pub mod overlay_popover;
mod rows;
mod scripts;
mod status_line;
pub(in crate::ui) mod style;
pub(in crate::ui) mod style_preview;
pub mod templates;

use super::card::ChartCard;
use super::scope::Selection;
use super::settings::compare::CompareInput;
use super::settings::templates::{TemplateAction, TemplateState};
use crate::i18n::tr;
use crate::model::IndicatorConfig;
use crate::model::chart::price_scale::PriceScaleMode;
use crate::model::pine::command::{NewScript, ScriptCommand};
use crate::store::SharedStore;
use crate::ui::icons::Icon;
use crate::ui::kit;
use crate::ui::kit::sheet;
use crate::ui::theme;
use appearance::appearance_page;
use eframe::egui::{self, Align, Id, Layout, Margin, Rect, Sense, Ui, Vec2, vec2};
use indicators::indicators_page;
use local_charts_calendar::concern;
use local_charts_market_core::DataSource;
use scripts::scripts_page;

const WIDTH: f32 = 874.;
const PAGE_HEIGHT: f32 = 536.;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Tab {
    #[default]
    Appearance,
    StatusLine,
    Scales,
    Canvas,
    Events,
    Indicators,
    Scripts,
    Overlays,
}

impl Tab {
    const ALL: [Self; 8] = [
        Self::Appearance,
        Self::StatusLine,
        Self::Scales,
        Self::Canvas,
        Self::Events,
        Self::Indicators,
        Self::Scripts,
        Self::Overlays,
    ];

    /// The pages a chart of `symbol` from `source` offers: CoinMarketCap's indices take no
    /// indicators or compared markets, a line chart takes no scripts, and events are a US
    /// stock's own or, on a market of currencies, its economies' releases.
    pub(crate) fn for_market(source: DataSource, symbol: &str) -> &'static [Self] {
        if source == DataSource::CoinMarketCap {
            &[Self::Appearance, Self::Scales, Self::Canvas]
        } else if !source.takes_indicators() {
            &[
                Self::Appearance,
                Self::StatusLine,
                Self::Scales,
                Self::Canvas,
                Self::Indicators,
                Self::Overlays,
            ]
        } else if source.is_us_stock(symbol) || concern::offered(source, symbol).is_some() {
            &Self::ALL
        } else {
            &[
                Self::Appearance,
                Self::StatusLine,
                Self::Scales,
                Self::Canvas,
                Self::Indicators,
                Self::Scripts,
                Self::Overlays,
            ]
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Indicators => tr!("Indicators"),
            Self::Scripts => tr!("Scripts"),
            Self::Appearance => tr!("Appearance"),
            Self::Canvas => tr!("Canvas"),
            Self::Scales => tr!("Scales and lines"),
            Self::Overlays => tr!("Compare"),
            Self::Events => tr!("Events"),
            Self::StatusLine => tr!("Status line"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Indicators => Icon::Waveform,
            Self::Scripts => Icon::AngleBrackets,
            Self::Appearance => Icon::Palette,
            Self::Canvas => Icon::MacWindow,
            Self::Scales => Icon::PriceScale,
            Self::Overlays => Icon::Compare,
            Self::Events => Icon::Calendar,
            Self::StatusLine => Icon::List,
        }
    }
}

#[derive(Default)]
pub struct ChartSettingsState {
    pub tab: Tab,
    axis: appearance::AxisPage,
    /// What the Scripts page's search field holds.
    script_query: String,
    templates: TemplateState,
    /// The Compare page's open cards, search and pending confirmation.
    compare: compare::CompareState,
    /// Destinations live only for this opening of the settings sheet.
    editing: Option<(u64, Selection)>,
    choosing: Option<Selection>,
}

impl ChartSettingsState {
    pub(crate) fn has_targets(&self, chart_id: u64) -> bool {
        self.editing.as_ref().is_some_and(|(id, _)| *id == chart_id)
    }

    pub(crate) fn setup_targets(
        &mut self,
        chart_id: u64,
        editing: Selection,
        mut copying: Selection,
    ) {
        self.choosing = None;
        self.editing = Some((chart_id, editing.keep_current()));
        copying.select_all();
        self.templates.copy_targets = Some(copying);
    }

    /// A script instance or a comparison belongs to this chart only.
    fn applicable_targets(&self) -> Option<&Selection> {
        let (_, targets) = self.editing.as_ref()?;
        (!matches!(self.tab, Tab::Scripts | Tab::Overlays)).then_some(targets)
    }

    pub(crate) fn targets(&self, chart_id: u64) -> Vec<u64> {
        self.applicable_targets()
            .filter(|selection| selection.contains(chart_id))
            .map_or_else(|| vec![chart_id], Selection::selected)
    }

    pub(crate) fn take_applied_template(
        &mut self,
    ) -> Option<crate::model::chart::template::ApplyScope> {
        self.templates.applied.take()
    }

    fn select_charts(&mut self, ctx: &egui::Context) {
        let Some(choices) = &mut self.choosing else {
            return;
        };
        let Some(confirmed) = choices.dialog(
            ctx,
            Id::unique("chart-settings-targets"),
            tr!("Choose charts to edit"),
            tr!("Each change updates only that setting on compatible charts. Scripts and comparisons stay on this chart."),
            tr!("Apply"),
            false,
        ) else { return };
        if confirmed && let Some((_, editing)) = &mut self.editing {
            *editing = choices.clone();
            // A full appearance copy offers the same destinations initially.
            // With single-chart editing its separate chooser can still pick any.
            if let Some(copying) = &mut self.templates.copy_targets {
                copying.select_all();
                if editing.len() > 1 {
                    for id in copying.selected() {
                        copying.set_selected(id, editing.contains(id));
                    }
                }
            }
        }
        self.choosing = None;
    }

    /// Says what an action on the whole workspace did, in the sheet's footer.
    pub fn say(&mut self, text: impl Into<String>) {
        self.templates.say(text);
    }
}

/// What the sheet reads and edits for one chart.
pub struct ChartSettingsContext<'a> {
    pub title: &'a str,
    pub symbol: &'a str,
    pub source: DataSource,
    pub indicators: &'a mut IndicatorConfig,
    pub card: &'a mut ChartCard,
    /// The chart's price-scale mode, which is not part of its appearance.
    pub scale_mode: PriceScaleMode,
    /// Whether the price scale grows downward, also kept out of the appearance.
    pub scale_inverted: bool,
    /// Where chart templates are kept.
    pub store: &'a SharedStore,
    /// The selected chart's marker sources, without asking for any new data.
    pub(crate) event_data: EventData,
}

/// What the sheet asks the workspace to do.
#[derive(Clone, Debug, PartialEq)]
pub enum ChartSettingsAction {
    Done,
    RemoveChart,
    OpenPineStudio,
    OpenAlpacaSettings,
    OpenSecSettings,
    /// Open (or put away) the Inputs and Style popover of an applied script, pointing at `Rect`.
    ConfigureScript(u64, Rect),
    ConfigureVolumeProfile,
    /// Put a script on the chart.
    AddScript(NewScript),
    /// Change a script on the chart.
    Script(ScriptCommand),
    /// Resets and presets intentionally cover a whole named group. A recipient
    /// may differ even where the source already has the requested defaults.
    ResetCanvas,
    ResetLabels,
    ResetLines,
    ResetColors,
    ResetStyle(crate::model::ChartType),
    CandlePreset(crate::model::chart::ib_desk::CandlePreset),
    /// Copy this chart's full look to the explicit destinations.
    CopyAppearance(crate::model::chart::template::ApplyScope, Vec<u64>),
    /// Read the price axis in this mode.
    SetScaleMode(PriceScaleMode),
    /// Turn the price scale over, or back.
    SetScaleInverted(bool),
    /// Write every chart's dates and times this way.
    SetMomentFormat(crate::model::MomentFormat),
    /// Show every chart's price alerts this way.
    SetAlertLook(crate::model::chart::alert_look::AlertLook),
    /// Change a compared market.
    Overlay(crate::model::overlay::OverlayCommand),
    /// Pick another market to compare, in the symbol picker.
    AddOverlay,
}

pub fn show(
    ctx: &egui::Context,
    state: &mut ChartSettingsState,
    mut c: ChartSettingsContext,
) -> Option<ChartSettingsAction> {
    let mut action = None;
    let had_dialog = state.templates.has_dialog() || state.choosing.is_some();
    let available = ctx.content_rect().size();
    let width = (available.x - 24.).clamp(270., WIDTH);
    let tabs = Tab::for_market(c.source, c.symbol);
    if !tabs.contains(&state.tab) {
        state.tab = tabs[0];
    }
    let ((), clicked_outside) =
        sheet::show_dismissable(ctx, Id::unique("chart-settings"), width, |ui| {
            let rail = rail_width(ui, tabs);
            let compact = width - rail < 490. || available.y < 462.;
            ui.add_space(13.);
            sheet::inset(ui, |ui| scoped_header(ui, state, &c));
            ui.add_space(12.);
            if compact {
                sheet::inset(ui, |ui| {
                    let labels: Vec<_> = tabs.iter().map(|tab| tab.title().to_owned()).collect();
                    let selected = tabs.iter().position(|tab| *tab == state.tab).unwrap_or(0);
                    if let Some(i) =
                        kit::menu_picker_fitted(ui, ui.available_width(), &labels, selected, true)
                    {
                        state.tab = tabs[i];
                    }
                });
                ui.add_space(10.);
            }
            rule(ui);
            let used = ui.cursor().top() - ui.max_rect().top();
            let height = (available.y - used - 78.).clamp(106., PAGE_HEIGHT);
            ui.allocate_ui_with_layout(
                vec2(width, height),
                Layout::left_to_right(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    if !compact {
                        ui.allocate_ui_with_layout(
                            vec2(rail, height),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(rail);
                                navigation(ui, state, tabs);
                            },
                        );
                        let (line, _) = ui.allocate_exact_size(vec2(1., height), Sense::hover());
                        ui.painter().rect_filled(line, 0., theme::ink(23));
                    }
                    let space = ui.available_width();
                    ui.allocate_ui_with_layout(
                        vec2(space, height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(space);
                            ui.spacing_mut().item_spacing.x = 8.;
                            egui::ScrollArea::vertical()
                                .id_salt(("chart-settings-page", state.tab as u8, state.axis as u8))
                                .max_height(height)
                                .min_scrolled_height(height)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    egui::Frame::new()
                                        .inner_margin(Margin::symmetric(
                                            if compact { 14 } else { 22 },
                                            16,
                                        ))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.spacing_mut().item_spacing.y = rows::SPACING;
                                            ui.push_id(("settings-page", state.tab as u8), |ui| {
                                                match state.tab {
                                                    Tab::Indicators => {
                                                        action = indicators_page(ui, &mut c)
                                                    }
                                                    Tab::Events => {
                                                        action = events::events_page(ui, &mut c)
                                                    }
                                                    Tab::StatusLine => {
                                                        status_line::page(ui, c.card)
                                                    }
                                                    Tab::Scripts => {
                                                        if let Some(next) =
                                                            scripts_page(ui, state, &mut c)
                                                        {
                                                            action = Some(next);
                                                        }
                                                    }
                                                    Tab::Appearance => {
                                                        if let Some(next) = appearance_page(
                                                            ui,
                                                            &mut c,
                                                            &mut state.templates,
                                                        ) {
                                                            action = Some(next);
                                                        }
                                                    }
                                                    Tab::Overlays => {
                                                        let input = CompareInput {
                                                            card: &*c.card,
                                                            chart_name: c.title,
                                                            scale_mode: c.scale_mode,
                                                            price_based: c
                                                                .card
                                                                .effective_chart_type(c.source)
                                                                .is_synthetic(),
                                                        };
                                                        if let Some(next) = compare::page(
                                                            ui,
                                                            &mut state.compare,
                                                            &input,
                                                        ) {
                                                            action = Some(next);
                                                        }
                                                    }
                                                    Tab::Scales => {
                                                        action = appearance::axes(
                                                            ui,
                                                            &mut c,
                                                            &mut state.axis,
                                                        )
                                                    }
                                                    Tab::Canvas => {
                                                        let multiple =
                                                            state.applicable_targets().is_some_and(
                                                                |selection| selection.len() > 1,
                                                            );
                                                        let (store, templates) =
                                                            (c.store, &mut state.templates);
                                                        if super::settings::canvas::show(
                                                            ui,
                                                            c.card,
                                                            Id::unique(("chart-canvas", c.symbol)),
                                                            multiple,
                                                            |ui, card| {
                                                                templates::menu(
                                                                    ui, templates, store, card,
                                                                )
                                                            },
                                                        ) {
                                                            action = Some(
                                                                ChartSettingsAction::ResetCanvas,
                                                            );
                                                        }
                                                    }
                                                }
                                            });
                                        });
                                });
                        },
                    );
                },
            );
            rule(ui);
            sheet::inset(ui, |ui| {
                if let Some(next) = footer(ui, state) {
                    action = Some(next);
                }
            });
        });
    // A click on the dimmed area around the sheet puts it away, like Done.
    if action.is_none() && clicked_outside && !had_dialog {
        action = Some(ChartSettingsAction::Done);
    }
    // A template dialog takes Escape first; a second press closes the sheet.
    if let Some(TemplateAction::ApplyToAll(scope)) =
        templates::dialogs(ctx, &mut state.templates, c.store, c.card)
    {
        let selected = state
            .templates
            .copy_targets
            .as_ref()
            .map(Selection::selected)
            .unwrap_or_default();
        action = Some(ChartSettingsAction::CopyAppearance(scope, selected));
    }
    state.select_charts(ctx);
    if action.is_none()
        && !state.templates.has_dialog()
        && state.choosing.is_none()
        && !had_dialog
        && ctx.input(|i| i.key_pressed(egui::Key::Escape))
    {
        action = Some(ChartSettingsAction::Done);
    }
    if matches!(
        &action,
        Some(
            ChartSettingsAction::Done
                | ChartSettingsAction::RemoveChart
                | ChartSettingsAction::ConfigureVolumeProfile
                | ChartSettingsAction::OpenPineStudio
                | ChartSettingsAction::AddOverlay
        )
    ) {
        // A later opening, even from an event marker, starts on one chart.
        state.editing = None;
        state.choosing = None;
        state.templates.copy_targets = None;
    }
    action
}

/// A hairline across the sheet, between the header, the page and the footer.
fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::separator());
}

fn scoped_header(ui: &mut Ui, state: &mut ChartSettingsState, c: &ChartSettingsContext) {
    let Some(targets) = state
        .applicable_targets()
        .filter(|targets| targets.choices().len() > 1)
    else {
        return header(ui, c);
    };
    let label = tr!(
        "Edit charts ({selected}/{total})",
        selected = targets.len(),
        total = targets.choices().len()
    );
    let width = kit::sheet_button_width(ui, &label, false);
    let clicked = if ui.available_width() < width + 211. {
        header(ui, c);
        ui.add_space(6.);
        kit::sheet_button(ui, &label, false, true)
            .on_hover_text(tr!("Choose charts to edit"))
            .clicked()
    } else {
        ui.horizontal(|ui| {
            let available = (ui.available_width() - width - ui.spacing().item_spacing.x).max(0.0);
            ui.allocate_ui_with_layout(vec2(available, 46.0), Layout::top_down(Align::Min), |ui| {
                header(ui, c)
            });
            kit::sheet_button(ui, &label, false, true)
                .on_hover_text(tr!("Choose charts to edit"))
                .clicked()
        })
        .inner
    };
    if clicked {
        state.choosing = Some(targets.clone());
    }
}

fn header(ui: &mut Ui, c: &ChartSettingsContext) {
    let subtitle = tr!(
        "{market} · Changes apply as you make them",
        market = c.source.name_beside(c.symbol)
    );
    sheet::header_with(ui, c.title, &subtitle, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(46.0), Sense::hover());
        kit::chart_icon(ui, rect.shrink(1.0), c.symbol, c.source, true);
    });
}

fn rail_width(ui: &Ui, tabs: &[Tab]) -> f32 {
    tabs.iter()
        .map(|tab| {
            kit::galley(
                ui,
                tab.title(),
                kit::size::BODY,
                kit::MEDIUM,
                theme::text_primary(),
                f32::INFINITY,
            )
            .size()
            .x + 67.
        })
        .fold(162., f32::max)
        .min(232.)
}

fn navigation(ui: &mut Ui, state: &mut ChartSettingsState, tabs: &[Tab]) {
    use crate::ui::icons;
    ui.spacing_mut().item_spacing.y = 2.;
    ui.add_space(10.);
    for &tab in tabs {
        if tab == Tab::Indicators {
            ui.add_space(7.);
            rule(ui);
            ui.add_space(7.);
        }
        let current = state.tab == tab;
        let text = kit::galley(
            ui,
            tab.title(),
            kit::size::BODY,
            if current { kit::MEDIUM } else { kit::REGULAR },
            if current {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
            ui.available_width() - 62.,
        );
        let (rect, response) = ui.allocate_exact_size(
            vec2(ui.available_width(), (text.size().y + 12.).max(34.)),
            Sense::click(),
        );
        let response = crate::ui::accessibility::label(response, tab.title())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let box_rect = rect.shrink2(vec2(8., 0.));
        if current || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(
                box_rect,
                5.,
                if current {
                    theme::selected_tint(false)
                } else {
                    kit::primary(0.06)
                },
            );
        }
        let icon = Rect::from_center_size(box_rect.left_center() + vec2(18., 0.), Vec2::splat(16.));
        icons::paint(
            ui.painter(),
            icon,
            tab.icon(),
            if current {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        );
        ui.painter().galley(
            icon.right_center() + vec2(9., -text.size().y * 0.5),
            text,
            egui::Color32::WHITE,
        );
        if response.clicked() {
            state.tab = tab;
        }
    }
}

/// The footer row: "Remove Chart" on the left, the last template action's notice, "Done" on the
/// right. (The Templates menu sits beside each page's Reset button.) Returns what a button asked
/// for. Removing is not confirmed: the chart's drawings are kept, so it can be added back.
fn footer(ui: &mut Ui, state: &mut ChartSettingsState) -> Option<ChartSettingsAction> {
    let mut action = None;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if kit::destructive_sheet_button(ui, Icon::Trash, tr!("Remove Chart")).clicked() {
            action = Some(ChartSettingsAction::RemoveChart);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if kit::sheet_button(ui, tr!("Done"), true, true).clicked() {
                action = Some(ChartSettingsAction::Done);
            }
            // What the last template action did, between the buttons.
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                templates::notice(ui, &mut state.templates);
            });
        });
    });
    ui.add_space(10.0);
    action
}

#[cfg(test)]
mod tests;
