//! Width-adaptive, strictly read-only Futures Term Structure & Contract Curve grid panel view
//! (`PanelKind::Futures`).
//!
//! Flat monochrome chrome (never blue), category & root pickers via `kit::fitted_menu`,
//! Settlement vs Last-Trade basis selector via `kit::segments`, term-structure KPI & contract
//! specs strip, interactive forward curve (`curve.rs`), and sortable contract table (`table.rs`).

mod curve;
mod table;

use crate::i18n::tr;
use crate::model::panel::futures::{
    FuturesCategory, FuturesCurveSnapshot, FuturesRootSpec, FuturesSettings, TermStructureState,
    format_signed_pct, format_signed_spread,
};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, Tone, size};
use crate::ui::theme;
use eframe::egui::{self, Align, Layout, RectAlign, Ui, vec2};
use local_charts_market_core::market::futures::CloseBasis;

const TOOLBAR_HEIGHT: f32 = 34.0;
const PAD: f32 = 10.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FuturesTier {
    /// `< 420 pt`: compact contract table (curve toggleable via icon).
    Small,
    /// `420..780 pt`: stacked forward curve + contract table.
    Medium,
    /// `>= 780 pt`: side-by-side forward curve (left) + contract table (right).
    Large,
}

impl FuturesTier {
    pub fn of(width: f32) -> Self {
        if width < 420.0 {
            Self::Small
        } else if width < 780.0 {
            Self::Medium
        } else {
            Self::Large
        }
    }
}

/// Interactive view state for one `PanelKind::Futures` grid slot.
#[derive(Clone, Debug, Default)]
pub struct FuturesView {
    pub settings: FuturesSettings,
}

impl FuturesView {
    pub fn with_settings(settings: FuturesSettings) -> Self {
        Self { settings }
    }
}

/// Events emitted by [`FuturesView::show`] back to its workspace panel adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FuturesEvent {
    SelectRoot(&'static str),
    OpenContract {
        symbol: String,
        name: String,
    },
    OpenContractInChart {
        chart_id: u64,
        symbol: String,
        name: String,
    },
    OpenContractInNewTab {
        symbol: String,
        name: String,
    },
    OpenContinuous {
        symbol: String,
        name: String,
    },
    AddToWatchlist {
        symbol: String,
        name: String,
    },
    SettingsChanged,
}

impl FuturesView {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        snapshot: &FuturesCurveSnapshot,
        chart_targets: &[(u64, String)],
    ) -> Vec<FuturesEvent> {
        let mut events = Vec::new();
        let width = ui.available_width();
        let tier = FuturesTier::of(width);

        self.show_toolbar(ui, snapshot.spec, tier, &mut events);
        kit::panel_divider(ui);

        show_summary_and_specs(ui, snapshot, tier);
        kit::panel_divider(ui);

        match tier {
            FuturesTier::Large if self.settings.show_curve => {
                let avail = ui.available_rect_before_wrap();
                let split_x = avail.left() + (avail.width() * 0.37).clamp(240.0, 380.0);
                let left_rect = egui::Rect::from_min_max(avail.min, egui::pos2(split_x - 1.0, avail.max.y));
                let right_rect = egui::Rect::from_min_max(egui::pos2(split_x + 1.0, avail.top()), avail.max);
                let _ = ui.allocate_rect(avail, egui::Sense::hover());

                let mut left_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(left_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                let hovered = curve::show(&mut left_ui, snapshot, left_rect.height().min(220.0));
                show_curve_footnote(&mut left_ui, snapshot);

                ui.painter().vline(
                    split_x,
                    avail.y_range(),
                    egui::Stroke::new(1.0, theme::separator()),
                );

                let mut right_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                table::show(
                    &mut right_ui,
                    &mut self.settings,
                    snapshot,
                    tier,
                    hovered,
                    chart_targets,
                    &mut events,
                );
            }
            _ => {
                let avail_h = ui.available_height();
                let hovered = if self.settings.show_curve && avail_h >= 210.0 {
                    let h = if tier == FuturesTier::Small { 98.0 } else { 122.0 };
                    let hovered = curve::show(ui, snapshot, h);
                    kit::panel_divider(ui);
                    hovered
                } else {
                    None
                };
                table::show(
                    ui,
                    &mut self.settings,
                    snapshot,
                    tier,
                    hovered,
                    chart_targets,
                    &mut events,
                );
            }
        }

        events
    }

    fn show_toolbar(
        &mut self,
        ui: &mut Ui,
        spec: &'static FuturesRootSpec,
        tier: FuturesTier,
        events: &mut Vec<FuturesEvent>,
    ) {
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(width, TOOLBAR_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(PAD);

                // Root selector menu (grouped by category) via kit::fitted_menu
                let root_btn_label = if tier == FuturesTier::Small {
                    format!("{} · {}", spec.root, spec.exchange)
                } else {
                    format!("{} · {}", spec.root, spec.name)
                };
                let btn = kit::sheet_button(ui, &root_btn_label, false, true);
                let all_items: Vec<String> = FuturesCategory::ALL
                    .iter()
                    .flat_map(|cat| {
                        cat.roots()
                            .map(|r| format!("{} · {} ({})", r.root, r.name, r.exchange))
                    })
                    .collect();
                let refs: Vec<&str> = all_items.iter().map(String::as_str).collect();
                kit::fitted_menu(ui, &btn, RectAlign::BOTTOM_START, &refs, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            for (ci, cat) in FuturesCategory::ALL.iter().enumerate() {
                                if ci > 0 {
                                    kit::menu_separator(ui);
                                }
                                kit::menu_heading(ui, cat.label());
                                for r in cat.roots() {
                                    let row_lbl = format!("{} · {} ({})", r.root, r.name, r.exchange);
                                    let active = r.root == spec.root;
                                    if kit::menu_row(
                                        ui,
                                        kit::MenuRow {
                                            checked: active,
                                            ..kit::MenuRow::new(&row_lbl)
                                        },
                                    )
                                    .clicked()
                                    {
                                        self.settings.root = r.root.to_owned();
                                        events.push(FuturesEvent::SelectRoot(r.root));
                                        events.push(FuturesEvent::SettingsChanged);
                                        ui.close();
                                    }
                                }
                            }
                        });
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(PAD);
                    ui.spacing_mut().item_spacing.x = 6.0;

                    // Toggle curve mini-chart
                    let curve_col = if self.settings.show_curve {
                        theme::text_primary()
                    } else {
                        theme::text_tertiary()
                    };
                    if icons::button(
                        ui,
                        Icon::LineWithMarkers,
                        24.0,
                        curve_col,
                        tr!("Toggle forward curve"),
                    )
                    .clicked()
                    {
                        self.settings.show_curve = !self.settings.show_curve;
                        events.push(FuturesEvent::SettingsChanged);
                    }

                    // Open continuous chart button on Medium/Large
                    if tier != FuturesTier::Small {
                        let cont_btn = tr!("Open continuous");
                        if kit::sheet_button(ui, cont_btn, false, true).clicked() {
                            events.push(FuturesEvent::OpenContinuous {
                                symbol: spec.yahoo_continuous.to_owned(),
                                name: format!("{} · {}", spec.root, spec.name),
                            });
                        }
                    }

                    // Last-Trade vs Settlement basis toggle (Medium/Large)
                    if tier != FuturesTier::Small {
                        let choices = [
                            kit::Segment::new(CloseBasis::LastTrade, tr!("Last")),
                            kit::Segment::new(CloseBasis::Settlement, tr!("Settle")),
                        ];
                        let prev = self.settings.price_basis;
                        if let Some(next) = kit::segments(
                            ui,
                            ui.scope_id().with("futures-basis"),
                            &choices,
                            prev,
                            true,
                        ) && next != prev
                        {
                            self.settings.price_basis = next;
                            events.push(FuturesEvent::SettingsChanged);
                        }
                    }
                });
            },
        );
    }
}

fn show_summary_and_specs(ui: &mut Ui, snapshot: &FuturesCurveSnapshot, tier: FuturesTier) {
    let spec = snapshot.spec;
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(PAD as i8, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);

            // Row 1: Term structure badge + Calendar spread M1->M2 + Annualized roll yield + Roll warning
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                let tone = match snapshot.state {
                    TermStructureState::Contango => Tone::Warning,
                    TermStructureState::Backwardation => Tone::Good,
                    TermStructureState::Flat => Tone::Neutral,
                };
                kit::status_badge(ui, snapshot.state.label(), tone);

                if let Some(spread) = &snapshot.front_spread {
                    let spr_txt = format_signed_spread(spread.spread_abs, spec.decimals);
                    let roll_txt = format_signed_pct(spread.annualized_roll_yield_pct);
                    let line = tr!(
                        "{near}→{far} {spread} ({roll} ann.)",
                        near = spread.near_symbol,
                        far = spread.far_symbol,
                        spread = spr_txt,
                        roll = roll_txt
                    );
                    ui.label(kit::text(&line, size::CAPTION, MEDIUM, theme::text_primary()));
                } else {
                    ui.label(kit::text(
                        tr!("Awaiting deferred contract quotes"),
                        size::CAPTION,
                        REGULAR,
                        theme::text_tertiary(),
                    ));
                }

                if let Some(front) = snapshot.contracts.first()
                    && front.roll_soon
                {
                    let roll_badge = tr!("Roll in {days}d", days = front.days_to_roll);
                    kit::status_badge(ui, &roll_badge, Tone::Warning);
                }
            });

            // Row 2: Contract specifications (exchange, tick size & value, point value, currency, settlement)
            let specs_line = if tier == FuturesTier::Small {
                tr!(
                    "{exchange} · Tick {tick} · Pt {pt} {ccy}",
                    exchange = spec.exchange,
                    tick = format_compact_spec(spec.tick_size),
                    pt = format_compact_spec(spec.point_value),
                    ccy = spec.currency
                )
            } else {
                tr!(
                    "{exchange} · Tick {tick} ({tick_val} {ccy}) · Point {pt} {ccy} · {settlement}",
                    exchange = spec.exchange,
                    tick = format_compact_spec(spec.tick_size),
                    tick_val = format_compact_spec(spec.tick_value()),
                    pt = format_compact_spec(spec.point_value),
                    ccy = spec.currency,
                    settlement = spec.settlement.label()
                )
            };
            ui.label(kit::text(
                &specs_line,
                size::CAPTION,
                REGULAR,
                theme::text_secondary(),
            ));
        });
}

fn show_curve_footnote(ui: &mut Ui, snapshot: &FuturesCurveSnapshot) {
    if let Some(slope) = &snapshot.curve_slope {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(PAD as i8, 6))
            .show(ui, |ui| {
                let spr = format_signed_spread(slope.spread_abs, snapshot.spec.decimals);
                let ann = format_signed_pct(slope.annualized_roll_yield_pct);
                let note = tr!(
                    "Curve {near}→{far}: {spread} · {days}d · {roll} ann. roll",
                    near = slope.near_symbol,
                    far = slope.far_symbol,
                    spread = spr,
                    days = slope.day_gap,
                    roll = ann
                );
                ui.label(kit::text(&note, size::CAPTION, REGULAR, theme::text_tertiary()));
            });
    }
}

fn format_compact_spec(v: f64) -> String {
    if !v.is_finite() {
        return "—".to_owned();
    }
    if (v - v.round()).abs() < 1e-6 && v.abs() >= 1.0 {
        format!("{v:.0}")
    } else if v.abs() >= 1.0 {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        let s = format!("{v:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}
