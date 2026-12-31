//! Compact New tab launcher: symbol search front and center, saved layouts, available tools
//! with small native icons and plain labels, and calm secondary setup/settings actions.
//!
//! No decorative images, no animated backdrop, no provider-first gatekeeping, and no inactive
//! shortcuts that appear usable.

mod tiles;

use crate::i18n::tr;
use crate::model::panel::desk::DeskPreset;
use crate::ui::chart::picker_kit::recents::RecentMarket;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, size};
use crate::ui::theme;
use eframe::egui::{self, Align, Id, Layout, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};
use local_charts_market_core::DataSource;

/// Maximum width of the compact launcher column.
const CONTENT_WIDTH: f32 = 760.0;
const SEARCH_HEIGHT: f32 = 36.0;
const LAYOUT_CARD_WIDTH: f32 = 236.0;
const LAYOUT_CARD_HEIGHT: f32 = 54.0;
const TOOL_TILE_HEIGHT: f32 = 38.0;
const RECENT_CHIP_WIDTH: f32 = 172.0;
const RECENT_CHIP_HEIGHT: f32 = 34.0;
/// Maximum recent-market shortcuts shown inline on the compact launcher.
pub const RECENT_LIMIT: usize = 6;

/// One saved layout as its card shows it.
pub struct LayoutSummary {
    pub id: u64,
    pub name: String,
    pub chart_count: usize,
    /// The timeframes of its charts, as one text (`1D`, or `1h/4h`).
    pub timeframe: String,
    /// The first few markets, as `(source, symbol)`.
    pub previews: Vec<(DataSource, String)>,
}

/// Every tool offered by the New tab launcher works end-to-end on a blank tab.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LauncherTool {
    Watchlist,
    Screener,
    News,
    OptionChain,
    OrderChains,
    Benchmarks,
    Alerts,
    Calendar,
    Portfolio,
    PineStudio,
    Templates,
}

impl LauncherTool {
    pub const ALL: [Self; 11] = [
        Self::Watchlist,
        Self::Screener,
        Self::News,
        Self::OptionChain,
        Self::OrderChains,
        Self::Benchmarks,
        Self::Alerts,
        Self::Calendar,
        Self::Portfolio,
        Self::PineStudio,
        Self::Templates,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Watchlist => tr!("Watchlists"),
            Self::Screener => tr!("Stock screener"),
            Self::News => tr!("News"),
            Self::OptionChain => tr!("Option chain"),
            Self::OrderChains => tr!("Order chains"),
            Self::Benchmarks => tr!("Benchmarks"),
            Self::Alerts => tr!("Alerts"),
            Self::Calendar => tr!("Economic calendar"),
            Self::Portfolio => tr!("Portfolio Tracker"),
            Self::PineStudio => "Pine Studio",
            Self::Templates => tr!("Indicator templates"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Watchlist => Icon::Watchlist,
            Self::Screener => Icon::Screener,
            Self::News => Icon::News,
            Self::OptionChain => Icon::ChainLinked,
            Self::OrderChains => Icon::Repeat,
            Self::Benchmarks => Icon::BarChart,
            Self::Alerts => Icon::Bell,
            Self::Calendar => Icon::Calendar,
            Self::Portfolio => Icon::Briefcase,
            Self::PineStudio => Icon::AngleBrackets,
            Self::Templates => Icon::Books,
        }
    }

    pub(super) fn id_salt(self) -> &'static str {
        match self {
            Self::Watchlist => "watchlist",
            Self::Screener => "screener",
            Self::News => "news",
            Self::OptionChain => "option-chain",
            Self::OrderChains => "order-chains",
            Self::Benchmarks => "benchmarks",
            Self::Alerts => "alerts",
            Self::Calendar => "calendar",
            Self::Portfolio => "portfolio",
            Self::PineStudio => "pine-studio",
            Self::Templates => "templates",
        }
    }
}

/// Which sidebar tools are currently docked open on this blank tab.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OpenTools {
    pub watchlist: bool,
    pub screener: bool,
    pub news: bool,
    pub option_chain: bool,
    pub order_chains: bool,
    pub benchmarks: bool,
    pub alerts: bool,
    pub calendar: bool,
}

impl OpenTools {
    fn is_open(self, tool: LauncherTool) -> bool {
        match tool {
            LauncherTool::Watchlist => self.watchlist,
            LauncherTool::Screener => self.screener,
            LauncherTool::News => self.news,
            LauncherTool::OptionChain => self.option_chain,
            LauncherTool::OrderChains => self.order_chains,
            LauncherTool::Benchmarks => self.benchmarks,
            LauncherTool::Alerts => self.alerts,
            LauncherTool::Calendar => self.calendar,
            LauncherTool::Portfolio | LauncherTool::PineStudio | LauncherTool::Templates => false,
        }
    }
}

pub struct EmptyStateInput<'a> {
    /// Newest first, remembered recent markets.
    pub recents: &'a [RecentMarket],
    pub layouts: &'a [LayoutSummary],
    /// Docked right-side tools currently open on this tab.
    pub open_tools: OpenTools,
    /// `true` = single-day (`1D`), `false` = linked three-pane (`1m · 15m · 1W`).
    pub single_pane: bool,
}

/// What the page remembers between frames.
#[derive(Default)]
pub struct EmptyStateState {
    pub query: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EmptyStateAction {
    /// Open the symbol picker in Add mode (when search is empty).
    AddChart,
    /// Submit a typed symbol, company name, or provider-prefixed query (e.g. `IBKR:MESH7`).
    SubmitSearch(String),
    /// Toggle single-day (`1D`) vs linked three-pane (`1m · 15m · 1W`) launch.
    SetSinglePane(bool),
    OpenRecent(usize),
    RemoveRecent(usize),
    ClearRecents,
    OpenLayout(u64),
    ApplyDesk(DeskPreset),
    OpenTool(LauncherTool),
    OpenSettings,
    OpenMarketData,
    OpenSetupAssistant,
    ImportTradingView,
    OpenHelp,
}

pub struct EmptyStateOutput {
    pub actions: Vec<EmptyStateAction>,
}

/// Validates a launcher search query while keeping provider prefixes (`IBKR:MESH7`), numeric
/// tickers (`000660`), dotted tickers (`BRK.B`), and company names intact. Rejects URLs.
pub fn parse_query(raw: &str) -> Result<Option<&str>, ()> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.contains("://") {
        return Err(());
    }
    if let Some((prefix, rest)) = text.split_once(':') {
        let rest = rest.trim();
        if prefix.trim().is_empty()
            || rest.is_empty()
            || rest.contains(':')
            || rest.starts_with("//")
        {
            return Err(());
        }
    }
    if !text.chars().any(char::is_alphanumeric) {
        return Err(());
    }
    Ok(Some(text))
}

pub fn show(ui: &mut Ui, input: &EmptyStateInput, state: &mut EmptyStateState) -> EmptyStateOutput {
    let area = ui.max_rect();
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("empty-state")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let estimated = if input.recents.is_empty() && input.layouts.is_empty() {
                390.0
            } else {
                520.0
            };
            ui.add_space(((area.height() - estimated) * 0.22).clamp(18.0, 56.0));
            centred(ui, (area.width() - 40.0).clamp(240.0, CONTENT_WIDTH), |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                // Header: plain title + compact chart-layout segmented choice.
                header(ui, input.single_pane, &mut actions);
                ui.add_space(12.0);

                // Symbol search front and center (no provider selection required first).
                search_bar(ui, state, &mut actions);

                // Compact recent strip (only shown when the user has recent markets).
                let recents = &input.recents[..input.recents.len().min(RECENT_LIMIT)];
                if !recents.is_empty() {
                    ui.add_space(18.0);
                    if tiles::section_heading(ui, tr!("Recent"), Some(tr!("Clear"))) {
                        actions.push(EmptyStateAction::ClearRecents);
                    }
                    ui.add_space(8.0);
                    tiles::grid(
                        ui,
                        recents.len(),
                        RECENT_CHIP_WIDTH,
                        4,
                        RECENT_CHIP_HEIGHT,
                        |ui, index, rect| {
                            let market = &recents[index];
                            let response = tiles::recent_chip(
                                ui,
                                rect,
                                index,
                                &market.symbol,
                                &market.full_symbol,
                                market.source,
                            );
                            kit::fitted_context_menu(
                                ui,
                                &response,
                                &[(tr!("Remove from Recent"), None)],
                                |ui| {
                                    if kit::menu_item(
                                        ui,
                                        Icon::Trash,
                                        tr!("Remove from Recent"),
                                        true,
                                        false,
                                    ) {
                                        actions.push(EmptyStateAction::RemoveRecent(index));
                                        ui.close();
                                    }
                                },
                            );
                            if response.clicked() {
                                actions.push(EmptyStateAction::OpenRecent(index));
                            }
                        },
                    );
                }

                // Curated Trading Desk starting layouts.
                ui.add_space(22.0);
                tiles::section_heading(ui, tr!("Desk layouts"), None);
                ui.add_space(8.0);
                let min_desk_w = tiles::desk_min_width(ui);
                tiles::grid(
                    ui,
                    DeskPreset::ALL.len(),
                    min_desk_w,
                    2,
                    LAYOUT_CARD_HEIGHT,
                    |ui, index, rect| {
                        let preset = DeskPreset::ALL[index];
                        if tiles::desk_card(ui, rect, preset).clicked() {
                            actions.push(EmptyStateAction::ApplyDesk(preset));
                        }
                    },
                );

                // Saved layouts section.
                ui.add_space(22.0);
                tiles::section_heading(ui, tr!("Saved layouts"), None);
                ui.add_space(8.0);
                if input.layouts.is_empty() {
                    tiles::empty_layouts_note(
                        ui,
                        tr!("Save a layout from the layout menu and it will show up here."),
                    );
                } else {
                    tiles::grid(
                        ui,
                        input.layouts.len(),
                        LAYOUT_CARD_WIDTH,
                        3,
                        LAYOUT_CARD_HEIGHT,
                        |ui, index, rect| {
                            if tiles::layout_card(ui, rect, &input.layouts[index]).clicked() {
                                actions.push(EmptyStateAction::OpenLayout(input.layouts[index].id));
                            }
                        },
                    );
                }

                // Available tools section: small native icons, plain labels, every item live.
                ui.add_space(22.0);
                tiles::section_heading(ui, tr!("Available tools"), None);
                ui.add_space(8.0);
                let min_tool_w = tiles::tool_min_width(ui);
                tiles::grid(
                    ui,
                    LauncherTool::ALL.len(),
                    min_tool_w,
                    4,
                    TOOL_TILE_HEIGHT,
                    |ui, index, rect| {
                        let tool = LauncherTool::ALL[index];
                        if tiles::tool_tile(ui, rect, tool, input.open_tools.is_open(tool))
                            .clicked()
                        {
                            actions.push(EmptyStateAction::OpenTool(tool));
                        }
                    },
                );

                // Calm secondary setup & settings footer (never provider-first).
                ui.add_space(24.0);
                tiles::divider(ui);
                ui.add_space(10.0);
                footer(ui, &mut actions);
            });
            ui.add_space(24.0);
        });
    EmptyStateOutput { actions }
}

fn header(ui: &mut Ui, single_pane: bool, actions: &mut Vec<EmptyStateAction>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        ui.label(kit::text(
            tr!("New tab"),
            size::TITLE2 + 3.0,
            SEMIBOLD,
            theme::text_primary(),
        ));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut single = single_pane;
            kit::segmented_filling(
                ui,
                ui.scope_id().with("desk-layout"),
                &[(true, "1D"), (false, "1m · 15m · 1W")],
                &mut single,
                182.0,
            );
            if single != single_pane {
                actions.push(EmptyStateAction::SetSinglePane(single));
            }
        });
    });
}

fn search_bar(ui: &mut Ui, state: &mut EmptyStateState, actions: &mut Vec<EmptyStateAction>) {
    let field_id = Id::unique("empty-launcher-search");
    let button_label = tr!("Search");
    let button_galley = kit::galley(
        ui,
        button_label,
        size::BODY,
        MEDIUM,
        theme::text_primary(),
        f32::INFINITY,
    );
    let button_width = (button_galley.size().x + 28.0).max(76.0);
    let total_width = ui.available_width();
    let gap = 8.0;
    let field_width = (total_width - button_width - gap).max(120.0);

    let can_submit = parse_query(&state.query).is_ok();
    let enter = ui.memory(|m| m.has_focus(field_id))
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));

    let mut submit_clicked = false;
    let mut field_response = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, 0.0);
        let focused = ui.memory(|m| m.has_focus(field_id));
        let (rect, box_response) =
            ui.allocate_exact_size(vec2(field_width, SEARCH_HEIGHT), Sense::click());
        let hovered = box_response.hovered() || focused;
        ui.painter()
            .rect_filled(rect, 8.0, theme::card_fill(hovered));
        ui.painter().rect_stroke(
            rect,
            8.0,
            Stroke::new(
                1.0,
                if focused {
                    theme::with_alpha(theme::text_secondary(), 0.7)
                } else {
                    theme::card_border(hovered)
                },
            ),
            StrokeKind::Inside,
        );
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), Vec2::splat(15.0)),
            Icon::Magnifier,
            if focused || hovered {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        );
        let has_text = !state.query.is_empty();
        let clear_room = if has_text { 30.0 } else { 10.0 };
        let edit_rect = Rect::from_min_max(
            pos2(rect.left() + 34.0, rect.top() + 7.0),
            pos2(rect.right() - clear_room, rect.bottom() - 7.0),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(edit_rect));
        let edit = child.add(
            kit::TextEdit::singleline(&mut state.query)
                .id(field_id)
                .frame(egui::Frame::NONE)
                .hint_text(kit::text(
                    tr!("Search symbol…"),
                    size::BODY + 1.0,
                    REGULAR,
                    theme::text_tertiary(),
                ))
                .font(egui::FontId::proportional(size::BODY + 1.0))
                .text_color(theme::text_primary())
                .desired_width(edit_rect.width().max(40.0)),
        );
        let edit = crate::ui::accessibility::label(edit, tr!("Search markets"));
        if box_response.clicked() && !edit.has_focus() {
            edit.request_focus();
        }
        if has_text {
            let clear_rect = Rect::from_center_size(
                pos2(rect.right() - 16.0, rect.center().y),
                Vec2::splat(20.0),
            );
            let clear = ui
                .interact(clear_rect, field_id.with("clear"), Sense::click())
                .on_hover_text(tr!("Clear"))
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let clear = crate::ui::accessibility::button(clear, tr!("Clear"), true);
            icons::paint(
                ui.painter(),
                Rect::from_center_size(clear_rect.center(), Vec2::splat(11.0)),
                Icon::Xmark,
                if clear.hovered() {
                    theme::text_primary()
                } else {
                    theme::text_secondary()
                },
            );
            if clear.clicked() {
                state.query.clear();
                edit.request_focus();
            }
        }
        field_response = Some(edit);

        // Matching neutral Search button.
        let sense = if can_submit {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (btn_rect, btn) = ui.allocate_exact_size(vec2(button_width, SEARCH_HEIGHT), sense);
        let btn = crate::ui::accessibility::button(btn, button_label, can_submit);
        let btn = if can_submit {
            btn.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            btn
        };
        let btn_hovered = can_submit && (btn.hovered() || btn.has_focus());
        ui.painter().rect_filled(
            btn_rect,
            8.0,
            kit::primary(if !can_submit {
                0.04
            } else if btn.is_pointer_button_down_on() {
                0.18
            } else if btn_hovered {
                0.13
            } else {
                0.08
            }),
        );
        ui.painter().rect_stroke(
            btn_rect,
            8.0,
            Stroke::new(1.0, theme::card_border(btn_hovered)),
            StrokeKind::Inside,
        );
        let text_color = if can_submit {
            theme::text_primary()
        } else {
            theme::text_tertiary()
        };
        ui.painter().galley_with_override_text_color(
            pos2(
                btn_rect.center().x - button_galley.size().x / 2.0,
                btn_rect.center().y - button_galley.size().y / 2.0,
            ),
            button_galley,
            text_color,
        );
        submit_clicked = can_submit && btn.clicked();
    });

    if enter || submit_clicked {
        match parse_query(&state.query) {
            Ok(Some(query)) => {
                if let Some(field) = field_response {
                    field.surrender_focus();
                }
                actions.push(EmptyStateAction::SubmitSearch(query.to_owned()));
            }
            Ok(None) => {
                if let Some(field) = field_response {
                    field.surrender_focus();
                }
                actions.push(EmptyStateAction::AddChart);
            }
            Err(()) => {}
        }
    }

    if parse_query(&state.query).is_err() {
        ui.add_space(6.0);
        ui.label(kit::text(
            tr!("Enter a symbol, company name, or provider prefix."),
            size::CAPTION + 1.0,
            MEDIUM,
            kit::ORANGE,
        ));
    }
}

fn footer(ui: &mut Ui, actions: &mut Vec<EmptyStateAction>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        if tiles::footer_action(ui, "settings", Icon::Sliders, tr!("Settings")).clicked() {
            actions.push(EmptyStateAction::OpenSettings);
        }
        if tiles::footer_action(ui, "market-data", Icon::Key, tr!("Market Data")).clicked() {
            actions.push(EmptyStateAction::OpenMarketData);
        }
        if tiles::footer_action(ui, "setup", Icon::Sparkles, tr!("Setup Assistant")).clicked() {
            actions.push(EmptyStateAction::OpenSetupAssistant);
        }
        if tiles::footer_action(
            ui,
            "import",
            Icon::Download,
            tr!("Import from TradingView\u{2026}"),
        )
        .clicked()
        {
            actions.push(EmptyStateAction::ImportTradingView);
        }
        if tiles::footer_action(ui, "help", Icon::Help, tr!("Help & FAQ")).clicked() {
            actions.push(EmptyStateAction::OpenHelp);
        }
    });
}

/// Runs `add` in a column `width` wide (less when there is no room) in the middle of `ui`.
fn centred<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = width.min(ui.available_width());
    let left = ui.cursor().left() + (ui.available_width() - width) / 2.0;
    let room = Rect::from_min_size(
        pos2(left, ui.cursor().top()),
        vec2(width, ui.available_height().min(10_000.0)),
    );
    ui.scope_builder(UiBuilder::new().max_rect(room), add).inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::{Clicker, Screen, gallery_dir};
    use crate::ui::theme::AppTheme;
    use local_charts_market_core::Timeframe;

    fn recent(symbol: &str, source: DataSource) -> RecentMarket {
        RecentMarket {
            symbol: symbol.into(),
            full_symbol: symbol.into(),
            source,
            base: None,
            quote: None,
            names: Default::default(),
            etf: false,
        }
    }

    fn layout(id: u64, name: &str, count: usize, tf: Timeframe, previews: &[(&str, DataSource)]) -> LayoutSummary {
        LayoutSummary {
            id,
            name: name.into(),
            chart_count: count,
            timeframe: tf.label(),
            previews: previews
                .iter()
                .map(|(sym, src)| (*src, (*sym).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn idle_launcher_requests_no_animation_frames() {
        let ctx = egui::Context::default();
        let input = EmptyStateInput {
            recents: &[],
            layouts: &[],
            open_tools: OpenTools::default(),
            single_pane: true,
        };
        let mut state = EmptyStateState::default();
        let raw = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 700.0))),
            ..Default::default()
        };
        for _ in 0..20 {
            let mut out = ctx.run_ui(raw(), |ui| {
                show(ui, &input, &mut state);
            });
            out.textures_delta.clear();
        }
        let mut out = ctx.run_ui(raw(), |ui| {
            show(ui, &input, &mut state);
        });
        out.textures_delta.clear();
        let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(
            delay > std::time::Duration::from_secs(1),
            "idle New tab should not request animation repaints, got {delay:?}"
        );
    }

    #[test]
    fn search_opens_picker_empty_and_preserves_prefixes_and_tickers_on_submit() {
        let input = EmptyStateInput {
            recents: &[],
            layouts: &[],
            open_tools: OpenTools::default(),
            single_pane: false,
        };
        // Empty submit opens the symbol picker without any provider choice first.
        {
            let mut screen = Clicker::new(vec2(960.0, 720.0));
            let mut state = EmptyStateState::default();
            let mut actions = Vec::new();
            let mut draw = |ui: &mut Ui| {
                actions.extend(show(ui, &input, &mut state).actions);
            };
            for _ in 0..3 {
                screen.frame(vec![], &mut draw);
            }
            screen.click("Search", &mut draw);
            assert_eq!(actions, vec![EmptyStateAction::AddChart]);
        }

        // Typed queries (tickers, IBKR prefixes, numeric listings, crypto pairs) submit intact.
        for text in ["NVDA", "IBKR:MESH7", "000660", "BINANCE:BTCUSDT", "BRK.B"] {
            let mut screen = Clicker::new(vec2(960.0, 720.0));
            let mut state = EmptyStateState {
                query: text.into(),
            };
            let mut actions = Vec::new();
            let mut draw = |ui: &mut Ui| {
                actions.extend(show(ui, &input, &mut state).actions);
            };
            for _ in 0..3 {
                screen.frame(vec![], &mut draw);
            }
            screen.click("Search", &mut draw);
            assert_eq!(
                actions,
                vec![EmptyStateAction::SubmitSearch(text.to_owned())],
                "query {text}"
            );
        }

        assert_eq!(parse_query("   "), Ok(None));
        assert_eq!(parse_query("IBKR:MESH7"), Ok(Some("IBKR:MESH7")));
        assert_eq!(parse_query("Apple Inc"), Ok(Some("Apple Inc")));
        assert!(parse_query("https://example.com").is_err());
        assert!(parse_query(":MESH7").is_err());
    }

    #[test]
    fn saved_layouts_every_tool_and_setup_actions_all_emit_real_actions() {
        let layouts = [
            layout(7, "US Equities", 3, Timeframe::MINUTE_15, &[("NVDA", DataSource::Yahoo)]),
            layout(9, "Macro Desk", 2, Timeframe::DAY_1, &[("SPY", DataSource::Ibkr)]),
        ];
        let recents = [recent("NVDA", DataSource::Yahoo)];
        let input = EmptyStateInput {
            recents: &recents,
            layouts: &layouts,
            open_tools: OpenTools::default(),
            single_pane: false,
        };
        let mut screen = Clicker::new(vec2(1040.0, 760.0));
        let mut state = EmptyStateState::default();
        let actions = std::cell::RefCell::new(Vec::new());
        let mut draw = |ui: &mut Ui| {
            actions.borrow_mut().extend(show(ui, &input, &mut state).actions);
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }

        // Saved layout click
        screen.click_text("US Equities", &mut draw);
        assert_eq!(actions.borrow_mut().pop(), Some(EmptyStateAction::OpenLayout(7)));

        // Every visible tool emits its own real action
        for tool in LauncherTool::ALL {
            screen.click(tool.title(), &mut draw);
            assert_eq!(
                actions.borrow_mut().pop(),
                Some(EmptyStateAction::OpenTool(tool)),
                "tool {tool:?}"
            );
        }

        // Secondary setup / settings actions
        screen.click("Settings", &mut draw);
        assert_eq!(actions.borrow_mut().pop(), Some(EmptyStateAction::OpenSettings));
        screen.click("Market Data", &mut draw);
        assert_eq!(actions.borrow_mut().pop(), Some(EmptyStateAction::OpenMarketData));
        screen.click("Setup Assistant", &mut draw);
        assert_eq!(actions.borrow_mut().pop(), Some(EmptyStateAction::OpenSetupAssistant));
        screen.click("Import from TradingView\u{2026}", &mut draw);
        assert_eq!(actions.borrow_mut().pop(), Some(EmptyStateAction::ImportTradingView));
        screen.click("Help & FAQ", &mut draw);
        assert_eq!(actions.borrow_mut().pop(), Some(EmptyStateAction::OpenHelp));

        // Desk toggle 1D
        screen.click_text("1D", &mut draw);
        assert_eq!(actions.borrow_mut().pop(), Some(EmptyStateAction::SetSinglePane(true)));
    }

    #[test]
    fn pseudo_locale_has_no_truncated_labels_at_wide_or_narrow_widths() {
        let layouts = [layout(
            1,
            "Equity Desk",
            3,
            Timeframe::MINUTE_15,
            &[("AAPL", DataSource::Yahoo)],
        )];
        let input = EmptyStateInput {
            recents: &[],
            layouts: &layouts,
            open_tools: OpenTools::default(),
            single_pane: true,
        };
        crate::i18n::with_locale(crate::i18n::Locale::PSEUDO, || {
            for width in [680.0, 1200.0] {
                let mut screen = Screen::new(vec2(width, 760.0));
                let mut state = EmptyStateState::default();
                let mut last = None;
                for _ in 0..3 {
                    last = Some(screen.run(Vec::new(), |ui| {
                        show(ui, &input, &mut state);
                    }));
                }
                let cut = Screen::truncated_text(last.as_ref().unwrap());
                assert!(
                    cut.is_empty(),
                    "pseudo-locale truncated at width {width}: {cut:?}"
                );
            }
        });
    }

    /// Offscreen PNG gallery for visual inspection:
    /// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib empty_state::tests::gallery_of_the_page -- --ignored`
    #[test]
    #[ignore = "writes images for a person to look at"]
    fn gallery_of_the_page() {
        if gallery_dir().is_none() {
            return;
        }
        let _theme = crate::ui::theme::RestoreDefaultTheme;
        let recents = [
            recent("AAPL", DataSource::Yahoo),
            recent("NVDA", DataSource::Ibkr),
            recent("BTCUSDT", DataSource::Binance),
            recent("SPY", DataSource::Alpaca),
        ];
        let layouts = [
            layout(
                1,
                "US Equities",
                3,
                Timeframe::MINUTE_15,
                &[
                    ("NVDA", DataSource::Ibkr),
                    ("AAPL", DataSource::Yahoo),
                    ("MSFT", DataSource::Yahoo),
                ],
            ),
            layout(
                2,
                "Macro & Futures",
                2,
                Timeframe::DAY_1,
                &[("SPY", DataSource::Yahoo), ("ES", DataSource::Ibkr)],
            ),
            layout(
                3,
                "Crypto Majors",
                4,
                Timeframe::HOUR_4,
                &[
                    ("BTCUSDT", DataSource::Binance),
                    ("ETHUSDT", DataSource::Binance),
                ],
            ),
        ];
        for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            for (size_name, dims) in [
                ("normal", vec2(1200.0, 760.0)),
                ("narrow", vec2(680.0, 640.0)),
            ] {
                for populated in [false, true] {
                    let mut screen = Screen::new(dims);
                    crate::ui::theme::apply(&screen.ctx, app_theme);
                    let input = EmptyStateInput {
                        recents: if populated { &recents } else { &[] },
                        layouts: if populated { &layouts } else { &[] },
                        open_tools: if populated {
                            OpenTools {
                                watchlist: true,
                                ..Default::default()
                            }
                        } else {
                            OpenTools::default()
                        },
                        single_pane: !populated,
                    };
                    let mut state = EmptyStateState::default();
                    let mut last = None;
                    for _ in 0..4 {
                        last = Some(screen.run(Vec::new(), |ui| {
                            show(ui, &input, &mut state);
                        }));
                    }
                    let state_name = if populated { "populated" } else { "empty" };
                    screen.save(
                        &format!("newtab-{state_name}-{size_name}-{theme_name}"),
                        last.expect("a frame"),
                    );
                }
            }
        }
    }
}
