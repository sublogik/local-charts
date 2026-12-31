//! The chart's right-click menu, from the click to the effect.
//!
//! A chart card reports a right-click (`ChartPointer::context`); this module turns it into a
//! [`ChartContext`] snapshot, builds the menu from the chart's current state
//! (`model::chart::context`), draws it (`ui::chart::context_menu`), and runs the chosen command.
//! Every effect goes through the owners that already exist: the drawing undo stack, the paper
//! panel's ticket, the alert editor, the settings sheet, the template dialogs. Opening the menu
//! and choosing an entry never place an order or save an alert. Layout actions ask for
//! their destinations before editing the other charts. The
//! snapshot is checked against the live workspace first, and a stale one is refused with a
//! message.

mod currency;
mod sessions;
use crate::i18n::{tr, tr_n};
use crate::model::Anchor;
use crate::model::Tool;
use crate::model::alert::{AlertCondition, Way};
use crate::model::chart;
use crate::model::chart::canvas::{MenuPreference, axis::AxisOption};
use crate::model::chart::clipboard::{DrawingClip, Origin};
use crate::model::chart::context::{
    ChartContext, Command, Entry, Facts, Hint, Live, OrderFacts, PaneFacts, PaperAccess,
    TemplateRow,
};
use crate::model::chart::context::{IndicatorFacts, OtherCharts};
use crate::model::chart::legend::inputs_text;
use crate::model::chart::object_tree::Key as TreeKey;
use crate::model::chart::price_scale::PriceScaleMode;
use crate::model::chart::template::ApplyScope;
use crate::model::drawings::filing::{MAX_GROUP_DEPTH, new_group_id};
use crate::model::drawings::groups;
use crate::model::drawings::template::style_for;
use crate::model::indicators::catalog::EntryKey;
use crate::model::overlay::{Move, OverlayCommand};
use crate::model::paper::{PaperOrderSide, PaperOrderType};
use crate::model::pine::command::ScriptCommand;
use crate::model::session_stats;
use crate::model::{BuiltIn, IndicatorConfig, IndicatorKey};
use crate::ui::ContextRequest;
use crate::ui::PlotMap;
use crate::ui::chart::context_menu::{self, MenuState, Outcome};
use crate::ui::chart::indicator_action::Action;
use crate::ui::chart::object_tree::{self as tree_view, TreeAction, TreeState};
use crate::ui::chart::scope::Selection;
use crate::ui::chart::session_stats_view::{self, StatsViewState};
use crate::ui::chart::settings::templates::{self, TemplateState};
use crate::ui::chart::table_view::{self, TableAction, TableViewState};
use crate::ui::pine::script_catalog;
use crate::ui::{PlusButton, PlusSpot, shortcut};
use crate::workspace::alerts::AlertRequest;
use crate::workspace::overlay::actions::reverts_to_regular;
use crate::workspace::undo::Snapshot;
use crate::workspace::*;
use eframe::egui::{Context, Id, Pos2, Rect, Vec2};
use local_charts_market_core::lock::lock;

mod legends;
mod paste;
mod profile;
mod selection;

/// How long a message stays up.
const NOTICE_LIFETIME: Duration = Duration::from_secs(4);

pub(in crate::workspace) struct OpenMenu {
    context: ChartContext,
    at: Pos2,
    /// The plus button that opened it, whose level stays marked and which closes it.
    button: Option<PlusButton>,
    state: MenuState,
    serial: u64,
    /// The templates the submenu lists, read once when the menu opened.
    templates: Vec<TemplateRow>,
}

pub(in crate::workspace) struct Notice {
    pub(in crate::workspace) text: String,
    pub(in crate::workspace) error: bool,
    at: Instant,
}

/// Everything the chart menus keep between frames.
#[derive(Default)]
pub(in crate::workspace) struct ContextState {
    menu: Option<OpenMenu>,
    serial: u64,
    pub(in crate::workspace) notice: Option<Notice>,
    /// The chart a Table view or Object Tree shows, when open.
    pub(in crate::workspace) table_chart: Option<u64>,
    pub(in crate::workspace) tree_chart: Option<u64>,
    /// The chart the Session statistics panel reads, when open.
    pub(in crate::workspace) stats_chart: Option<u64>,
    /// The Pine logs pane: the chart it shows and what it keeps between frames.
    pub(in crate::workspace) logs: crate::workspace::pine::logs::PineLogsPane,
    /// A bulk indicator removal waiting for its confirmation.
    confirm_remove_indicators: Option<u64>,
    legend_action: Option<legends::Pending>,
    apply_currency: Option<currency::Pending>,
    apply_sessions: Option<sessions::Pending>,
    /// A snapshot of the originating chart's settings, and the chosen destinations.
    apply_targets: Option<(u64, MenuPreference, Selection)>,
    profile_editor: Option<profile::Editor>,
    /// The indicator whose settings asked to take the place of others with changes in them.
    settings_wanted: Option<profile::Wanted>,
    /// The indicator to add to other charts, its chart, and the ones chosen.
    add_to_charts: Option<(u64, IndicatorKey, Selection)>,
    pub(in crate::workspace) symbol_info_chart: Option<u64>,
    /// The template dialogs opened from the menu, and the chart they act on.
    templates: TemplateState,
    templates_chart: Option<u64>,
    /// The price alerts the app holds, for the chart's alert lines and their menu.
    pub(in crate::workspace) alerts: std::sync::Arc<[PriceAlert]>,
    /// The alerts' colour picker is up, beside this.
    alerts_color: Option<Rect>,
    /// How charts show alerts was changed and is not saved yet.
    alert_look_unsaved: bool,
    /// The last time and price the pointer was over a chart's plot, where a pasted copy lands.
    hover: Option<(u64, crate::model::Anchor)>,
    table: TableViewState,
    tree: TreeState,
    stats: StatsViewState,
    /// Resolve the chart and price *after* processing this frame's pointer movement.
    plus_key: Option<Hint>,
    pub(in crate::workspace) price_action: Option<(u64, Anchor)>,
    /// A one-point drawing requested before this frame's chart geometry is available.
    pub(in crate::workspace) line_key: Option<Tool>,
}

impl ContextState {
    /// Drops what refers to the charts being replaced: the menu, the questions and dialogs opened
    /// from it, and the Object tree's rows. The panels themselves stay open.
    pub(in crate::workspace) fn forget_charts(&mut self) {
        self.menu = None;
        self.confirm_remove_indicators = None;
        self.legend_action = None;
        self.apply_targets = None;
        self.profile_editor = None;
        self.settings_wanted = None;
        self.add_to_charts = None;
        self.symbol_info_chart = None;
        self.apply_currency = None;
        self.apply_sessions = None;
        self.templates_chart = None;
        self.alerts_color = None;
        self.hover = None;
        self.plus_key = None;
        self.price_action = None;
        self.line_key = None;
        self.tree.forget_chart();
    }
}

/// Where the copied drawings wait: shared by every tab and window of the app.
fn clip_id() -> Id {
    Id::unique("degenview-drawing-clip")
}

/// How far above its place a paste lands where it is placed by the screen, in points, so it does
/// not cover what it was copied from (TradingView's offset).
const PASTE_LIFT: f32 = 40.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    Auto,
    Original,
    Screen,
    Offset,
}

/// An indicator as its legend row writes it: the name, then what it is computed with.
fn named(name: &str, inputs: &str) -> String {
    format!("{name} {inputs}").trim_end().to_owned()
}

/// Where a window asked for from a menu row stands: beside the row.
fn pointer_anchor(ctx: &Context) -> Rect {
    Rect::from_min_size(ctx.pointer_latest_pos().unwrap_or_default(), Vec2::ZERO)
}

fn stored_clip(ctx: &Context) -> Option<DrawingClip> {
    ctx.data(|data| data.get_temp::<DrawingClip>(clip_id()))
}

impl ChartWorkspace {
    // MARK: Opening

    /// Opens the menu for a right-click a chart reported.
    pub(in crate::workspace) fn open_context_menu(
        &mut self,
        chart_id: u64,
        request: ContextRequest,
    ) {
        let Some(chart) = self.charts.iter().find(|chart| chart.id == chart_id) else {
            return;
        };
        if !chart.is_market() {
            return;
        }
        // A second click on the plus button shuts its menu.
        if request.button.is_some()
            && self
                .context
                .menu
                .as_ref()
                .is_some_and(|open| open.button.is_some() && open.context.chart_id == chart_id)
        {
            self.context.menu = None;
            return;
        }
        let current = Some(chart.chart.appearance());
        let context = ChartContext {
            chart_id,
            symbol: chart.symbol.clone(),
            title: chart.display_title(),
            source: chart.source,
            time_ms: request.time_ms,
            price: if matches!(
                request.target,
                chart::context::Target::StatusLine | chart::context::Target::SymbolActions
            ) {
                let cut = self.replay.cut_for(chart, self.shared_timeframe);
                displayed_candles(&chart.candles, cut)
                    .last()
                    .map(|candle| candle.close)
            } else {
                request.price
            },
            target: request.target,
        };
        self.focus_chart(chart_id);
        self.context.serial += 1;
        let templates = if matches!(context.target, chart::context::Target::Background) {
            self.context
                .templates
                .entries(&self.store)
                .into_iter()
                .map(|entry| TemplateRow {
                    id: entry.id,
                    name: entry.name,
                    built_in: entry.built_in,
                    // Applying it would leave the chart as it is: it is the current look.
                    current: current.as_ref().is_some_and(|look| {
                        ApplyScope::AppearanceAndCanvas.merge(look, &entry.appearance) == *look
                    }),
                })
                .collect()
        } else {
            Vec::new()
        };
        self.context.menu = Some(OpenMenu {
            context,
            at: request.at,
            button: request.button,
            state: MenuState::default(),
            serial: self.context.serial,
            templates,
        });
    }

    /// The chart and level of the plus button whose menu is up.
    pub(in crate::workspace) fn open_plus_level(&self) -> Option<(u64, PlusSpot)> {
        let open = self.context.menu.as_ref()?;
        let button = open.button.as_ref()?;
        Some((open.context.chart_id, button.spot.clone()))
    }

    /// The plus button's shortcuts, at the level it stands on under the pointer. Each runs what
    /// the button's own menu offers, so a key does nothing where the row would be greyed out or
    /// missing, and none of them places an order by itself.
    pub(in crate::workspace) fn handle_plus_keys(&mut self, ui: &egui::Ui) {
        if ui.input_mut(|i| shortcut::ADD_ORDER.consume_once(i)) {
            self.trade.toggle_sheet();
            return;
        }
        self.context.plus_key = [
            (Hint::AddAlert, shortcut::ADD_ALERT),
            (Hint::BuyLimit, shortcut::BUY_LIMIT),
            (Hint::SellLimit, shortcut::SELL_LIMIT),
        ]
        .into_iter()
        .find_map(|(hint, key)| {
            ui.input_mut(|input| key.consume_once(input))
                .then_some(hint)
        });
    }

    /// The grid has now refreshed the crosshair and its price. Using the previous
    /// frame can start a ticket for the wrong instrument after a fast pointer move.
    fn run_plus_key(&mut self, ctx: &Context, host: &mut PaperHost) -> Vec<WorkspaceAction> {
        let Some(hint) = self.context.plus_key.take() else {
            return Vec::new();
        };
        if hint != Hint::AddAlert && self.trade.sheet().is_sending() {
            return Vec::new();
        }
        let Some((chart, anchor)) = self.context.price_action.take().and_then(|(id, anchor)| {
            self.charts
                .iter()
                .find(|chart| chart.id == id && chart.is_market())
                .map(|chart| (chart, anchor))
        }) else {
            if hint == Hint::AddAlert {
                if let Some(chart) = self.focused_market_chart() {
                    self.start_alert_at(chart.id, chart.market_close());
                }
            } else {
                self.say(
                    tr!("Move the pointer to a price on the chart first."),
                    false,
                );
            }
            return Vec::new();
        };
        let chart_id = chart.id;
        let context = ChartContext {
            chart_id,
            symbol: chart.symbol.clone(),
            title: chart.display_title(),
            source: chart.source,
            time_ms: Some(anchor.time_ms),
            price: Some(anchor.price),
            target: chart::context::Target::PriceAdd { pane: None },
        };
        let Some(facts) = self.context_facts(ctx, &context, &[]) else {
            return Vec::new();
        };
        let command = chart::context::menu(&context, &facts)
            .into_iter()
            .find_map(|entry| match entry {
                Entry::Item(item) if item.hint == Some(hint) && item.is_enabled() => item.command,
                _ => None,
            });
        match command {
            Some(command) => self.run_context_command(ctx, host, context, command),
            None => {
                self.say(
                    if hint == Hint::AddAlert {
                        tr!("Alerts are not available for this chart.")
                    } else {
                        tr!("This order type is unavailable at this price.")
                    },
                    false,
                );
                Vec::new()
            }
        }
    }

    /// A horizontal line at the level `context` was opened on, selected, as one undo step.
    fn draw_horizontal_line(&mut self, context: &ChartContext) {
        let Some(price) = context.price() else {
            return;
        };
        let pane = match &context.target {
            chart::context::Target::PriceAdd { pane } => pane.as_ref().map(|pane| pane.instance),
            _ => None,
        };
        let anchor = Anchor {
            time_ms: context.time_ms.unwrap_or_default(),
            price,
        };
        self.draw_at(Tool::HorizontalLine, context.chart_id, anchor, pane);
    }

    pub(in crate::workspace) fn finish_line_shortcut(
        &mut self,
        target: Option<(u64, Anchor, Option<u64>)>,
    ) {
        let Some(tool) = self.context.line_key.take() else {
            return;
        };
        let Some((chart_id, anchor, pane)) = target else {
            // Off the plot, keep the usual tool shortcut for later placement by click.
            self.toggle_tool(tool);
            self.sync_drawing_prefs();
            return;
        };
        if !anchor.price.is_finite()
            || !self
                .charts
                .iter()
                .any(|chart| chart.id == chart_id && chart.is_market() && !chart.candles.is_empty())
        {
            return;
        }
        self.focus_chart(chart_id);
        self.put_down_tool();
        self.draw_at(tool, chart_id, anchor, pane);
    }

    fn draw_at(&mut self, tool: Tool, chart_id: u64, anchor: Anchor, pane: Option<u64>) {
        let style = style_for(tool, self.drawing_templates().defaults());
        let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == chart_id) else {
            return;
        };
        // A pane's drawings are the chart's own, never shared.
        let id = if pane.is_some() {
            chart.drawings.own_next_id()
        } else {
            chart.drawings.next_id()
        };
        let Some(mut drawing) = Drawing::build(tool, id, &[anchor], style) else {
            return;
        };
        drawing.set_pane(pane);
        chart.drawings.reserve_ids(id + 1);
        self.tools.reveal_all();
        self.apply_drawing_commands(chart_id, vec![DrawingCommand::Add(drawing)]);
        self.tools.select(chart_id, vec![id]);
    }

    /// Whether a chart menu is up, so Escape closes it before it disarms a tool.
    pub(in crate::workspace) fn context_menu_open(&self) -> bool {
        self.context.menu.is_some()
            || self.context.apply_targets.is_some()
            || self.context.settings_wanted.is_some()
            || self.context.add_to_charts.is_some()
            || self.context.symbol_info_chart.is_some()
            || self.context.apply_currency.is_some()
            || self.context.apply_sessions.is_some()
    }

    /// Remembers where the pointer is on a chart, for a keyboard paste.
    pub(in crate::workspace) fn note_hover(
        &mut self,
        chart_id: u64,
        anchor: Option<crate::model::Anchor>,
    ) {
        if let Some(anchor) = anchor {
            self.context.hover = Some((chart_id, anchor));
        }
    }

    /// Hands the workspace the price alerts the app holds.
    #[cfg(test)]
    pub fn set_price_alerts(&mut self, alerts: &[PriceAlert]) {
        self.share_price_alerts(alerts.into());
    }

    pub(crate) fn share_price_alerts(&mut self, alerts: std::sync::Arc<[PriceAlert]>) {
        self.context.alerts = alerts;
    }

    // MARK: Messages

    /// Shows a short message at the foot of the tab (a live order filled, say).
    pub fn announce(&mut self, text: impl Into<String>, error: bool) {
        self.say(text, error);
    }

    pub(in crate::workspace) fn say(&mut self, text: impl Into<String>, error: bool) {
        self.context.notice = Some(Notice {
            text: text.into(),
            error,
            at: Instant::now(),
        });
    }

    fn show_notice(&mut self, ctx: &Context) {
        if let Some((text, error)) = self.context.templates.take_notice() {
            self.say(text, error);
        }
        let Some(notice) = &self.context.notice else {
            return;
        };
        if notice.at.elapsed() > NOTICE_LIFETIME {
            self.context.notice = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        ui::chart::notice::show(
            ctx,
            Id::unique(("chart-notice", self.id)),
            &notice.text,
            notice.error,
        );
    }

    // MARK: Facts

    pub(in crate::workspace) fn chart_index(&self, chart_id: u64) -> Option<usize> {
        self.charts.iter().position(|chart| chart.id == chart_id)
    }

    /// Whether the chart can trade on paper at all. Having no account yet does not count against
    /// it: choosing an order entry creates the default account, as opening the paper panel does.
    fn paper_access(chart: &Chart) -> PaperAccess {
        if !chart.is_market() || !chart.source.has_tradable_price_of(&chart.symbol) {
            PaperAccess::Unsupported
        } else {
            PaperAccess::Available
        }
    }

    fn context_facts(
        &self,
        ctx: &Context,
        context: &ChartContext,
        templates: &[TemplateRow],
    ) -> Option<Facts> {
        let index = self.chart_index(context.chart_id)?;
        let chart = &self.charts[index];
        let replay_ms = self.replay.cut_for(chart, self.shared_timeframe);
        let last_price = displayed_candles(&chart.candles, replay_ms)
            .last()
            .map(|candle| candle.close);
        let instrument = Self::paper_instrument(chart);
        let live = self.live_facts(chart);
        // On a live venue the menu offers live orders, not paper ones.
        let paper = if live.is_some() {
            PaperAccess::Unsupported
        } else {
            Self::paper_access(chart)
        };
        let quantity = if paper == PaperAccess::Unsupported {
            String::new()
        } else {
            crate::model::paper::ticket::TicketDraft::opening(
                instrument.clone(),
                last_price,
                PaperOrderSide::Buy,
            )
            .quantity_text
        };
        let appearance = chart.chart.appearance();
        let has_financials = self.fundamentals.is_some()
            && crate::host::fundamentals::security(&InstrumentId::new(chart.source, &chart.symbol))
                .is_some();
        let mut facts = Facts {
            snapshot_busy: self.snapshot_busy(),
            financials: has_financials,
            lists: if matches!(
                context.target,
                chart::context::Target::StatusLine | chart::context::Target::SymbolActions
            ) {
                let key = Self::chart_instrument(chart).key();
                local_charts_market_core::lock::lock(&self.watchlist)
                    .lists()
                    .iter()
                    .map(|l| {
                        (
                            l.id,
                            l.name.clone(),
                            l.instruments().any(|item| item.instrument.key() == key),
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            },
            price_format: chart.chart.price_format(),
            last_price,
            tick: instrument.tick_size,
            replay: self.replay.is_engaged(),
            alerts_supported: chart.is_market() && ui::supports_alerts(chart.source),
            paper,
            live,
            quantity,
            drawings: chart.drawings.iter().filter(|d| is_lockable(d)).count(),
            // The compared markets count as indicators here, and go with them.
            indicators: chart.indicators.study_count()
                + chart.chart.pine_instances().len()
                + chart.overlays.len(),
            legends: match context.target {
                chart::context::Target::Background | chart::context::Target::Legends => {
                    self.legend_facts(chart)
                }
                _ => Default::default(),
            },
            clipboard: stored_clip(ctx).is_some(),
            clipboard_screen: stored_clip(ctx).is_some_and(|clip| clip.screen(0).is_some())
                && self.plot_map(chart).is_some(),
            drawings_selected: self
                .tools
                .selection()
                .is_some_and(|(id, ids)| *id == chart.id && !ids.is_empty()),
            time_locked: chart.chart.time_lock().is_some(),
            table_open: self.context.table_chart == Some(chart.id),
            tree_open: self.context.tree_chart == Some(chart.id),
            stats_open: self.context.stats_chart == Some(chart.id),
            name_mark: chart::name_mark::shown(),
            scale_mode: chart.scale_mode,
            scale_inverted: chart.scale_inverted,
            scale_auto: chart.chart.prices_fit_screen(),
            ratio_locked: chart.chart.price_bar_ratio_locked(),
            price_bar_ratio: chart.chart.price_bar_ratio(chart.scale_mode),
            has_other_charts: self
                .charts
                .iter()
                .any(|c| c.id != chart.id && c.is_market()),
            multiple_sessions: self
                .has_multiple_session_charts(chart.timeframe_in(self.shared_timeframe)),
            session: chart.chart.session(),
            sessions: chart.sessions_offered(self.shared_timeframe),
            own_sessions: chart.own_sessions(self.shared_timeframe),
            dividends_requested: chart.adjustment.requested,
            continuous_adjustment: chart.continuous_adjustment_offered(),
            close_basis: chart.close_basis_offered(chart.timeframe_in(self.shared_timeframe)),
            canvas: appearance.canvas,
            effective_position_display: chart.chart.effective_position_mode(),
            bar_countdown_eligible: chart::countdown::eligible(
                chart.chart.effective_chart_type(chart.source),
                chart.source,
                &chart.symbol,
            ),
            can_remove: self.charts.len() > 1,
            can_duplicate: chart.can_copy(),
            ..Facts::default()
        };
        match &context.target {
            chart::context::Target::Pane { instance } => {
                facts.pane = chart
                    .chart
                    .pine_instances()
                    .iter()
                    .find(|candidate| candidate.id == *instance)
                    .map(|instance| PaneFacts {
                        name: instance.name.clone(),
                        has_points: self.charts[index].chart.has_point_inputs(instance.id),
                        tables_below: self.table_destination(chart, instance),
                        visible: instance.visible,
                        order: instance.visual_order,
                    });
            }
            chart::context::Target::Indicator { key } => {
                facts.indicator = self.indicator_facts(ctx, context.chart_id, *key);
            }
            chart::context::Target::Alert { id } => {
                facts.alert = self
                    .context
                    .alerts
                    .iter()
                    .find(|alert| alert.id == *id)
                    .map(|alert| alert.state);
            }
            chart::context::Target::Order { id } => {
                facts.order = chart
                    .chart
                    .paper
                    .orders
                    .iter()
                    .find(|order| order.id == *id)
                    .map(|order| OrderFacts {
                        cancelable: order.status.is_working(),
                    });
            }
            _ => {}
        }
        facts.templates = templates.to_vec();
        Some(facts)
    }

    fn live_state(&self, context: &ChartContext) -> Live {
        let chart = self
            .charts
            .iter()
            .find(|chart| chart.id == context.chart_id);
        Live {
            chart: chart.map(|chart| (chart.symbol.clone(), chart.source)),
            instances: chart
                .map(|chart| chart.chart.pine_instances().iter().map(|i| i.id).collect())
                .unwrap_or_default(),
            built_ins: chart
                .map(|chart| {
                    BuiltIn::ALL
                        .into_iter()
                        .filter(|kind| kind.applied(&chart.indicators))
                        .collect()
                })
                .unwrap_or_default(),
            alerts: self.context.alerts.iter().map(|alert| alert.id).collect(),
            orders: chart
                .map(|chart| chart.chart.paper.orders.iter().map(|o| o.id).collect())
                .unwrap_or_default(),
            positions: chart
                .map(|chart| {
                    chart
                        .chart
                        .paper
                        .positions
                        .iter()
                        .map(|(position, _)| position.instrument.key.clone())
                        .collect()
                })
                .unwrap_or_default(),
            read_only_positions: chart
                .map(|chart| {
                    chart
                        .chart
                        .broker_positions()
                        .iter()
                        .map(|position| position.id.clone())
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    // MARK: Drawing the menu

    /// Draws the open menu and the dialogs it leads to, and runs what was chosen.
    pub(in crate::workspace) fn show_context_ui(
        &mut self,
        ctx: &Context,
        host: &mut PaperHost,
    ) -> Vec<WorkspaceAction> {
        let mut actions = self.apply_alert_moves();
        actions.extend(self.run_plus_key(ctx, host));
        actions.extend(self.apply_session_requests(ctx));
        if let Some(mut open) = self.context.menu.take() {
            match self.context_facts(ctx, &open.context, &open.templates) {
                // The chart closed while the menu was up: it goes with it.
                None => {}
                Some(facts) => {
                    let entries = chart::context::menu(&open.context, &facts);
                    let id = Id::unique(("chart-context-menu", self.id, open.serial));
                    let outcome = context_menu::show(
                        ctx,
                        id,
                        open.at,
                        &entries,
                        &mut open.state,
                        ctx.content_rect(),
                        open.button.as_ref().map(|button| button.rect),
                    );
                    match outcome {
                        Outcome::Open => self.context.menu = Some(open),
                        Outcome::Close => {}
                        Outcome::Run(command) => {
                            actions.extend(self.run_context_command(
                                ctx,
                                host,
                                open.context,
                                command,
                            ));
                        }
                    }
                }
            }
        }
        self.show_alerts_color(ctx);
        self.confirm_indicators_removal(ctx);
        self.show_legend_action(ctx);
        self.show_adding_to_charts(ctx);
        self.confirm_preference_targets(ctx);
        self.show_profile_settings(ctx);
        if let Some(id) = self.context.symbol_info_chart
            && !self.show_symbol_info(ctx, id)
        {
            self.context.symbol_info_chart = None;
        }
        self.confirm_currency_targets(ctx);
        self.confirm_session_targets(ctx);
        self.show_template_dialogs(ctx);
        self.poll_snapshot(ctx);
        self.show_snapshot_sheets(ctx);
        self.show_notice(ctx);
        actions
    }

    /// What the menu of the legend row `key` on `chart_id` offers.
    fn indicator_facts(
        &self,
        ctx: &Context,
        chart_id: u64,
        key: IndicatorKey,
    ) -> Option<IndicatorFacts> {
        let others = self.other_charts(chart_id, key);
        let favorite = self
            .library_entry(chart_id, key)
            .and_then(|entry| self.is_favorite(ctx, &entry));
        let chart = self.charts.iter().find(|chart| chart.id == chart_id)?;
        match key {
            IndicatorKey::BuiltIn(kind) => Some(IndicatorFacts {
                title: named(kind.legend_title(), &kind.legend_inputs(&chart.indicators)),
                visible: !kind.hidden(&chart.indicators),
                pending: false,
                has_settings: kind.has_settings(),
                ema_period: (kind == BuiltIn::Ema).then_some(chart.indicators.ema_period),
                order: None,
                has_points: false,
                tables_below: None,
                has_source: false,
                others,
                favorite,
            }),
            IndicatorKey::Script(id) => {
                let Some(instance) = chart
                    .chart
                    .pine_instances()
                    .iter()
                    .find(|instance| instance.id == id)
                else {
                    return Some(IndicatorFacts {
                        title: String::new(),
                        visible: true,
                        pending: true,
                        has_settings: false,
                        ema_period: None,
                        order: None,
                        has_points: false,
                        tables_below: None,
                        has_source: false,
                        others: OtherCharts::None,
                        favorite: None,
                    });
                };
                let declared = chart.chart.declaration(instance);
                let overlay = declared.overlay;
                let title = declared
                    .short_title
                    .as_deref()
                    .or(declared.title.as_deref());
                Some(IndicatorFacts {
                    title: named(
                        title.unwrap_or(&instance.name),
                        &inputs_text(&declared.schema, &instance.input_values()),
                    ),
                    visible: instance.visible,
                    pending: false,
                    has_settings: true,
                    ema_period: None,
                    order: overlay.then_some(instance.visual_order),
                    has_points: chart.chart.has_point_inputs(id),
                    tables_below: self.table_destination(chart, instance),
                    has_source: instance.saved_script_id().is_some(),
                    others,
                    favorite,
                })
            }
        }
    }

    /// Whether the other charts of the layout have the indicator too.
    fn other_charts(&self, chart_id: u64, key: IndicatorKey) -> OtherCharts {
        let lacking = match key {
            IndicatorKey::BuiltIn(kind) => self.charts_without_native(kind),
            IndicatorKey::Script(id) => self.charts_without_script(chart_id, id),
        };
        let others = self
            .charts
            .iter()
            .any(|chart| chart.id != chart_id && chart.takes_indicators());
        match (others, lacking.is_empty()) {
            (false, _) => OtherCharts::None,
            (true, true) => OtherCharts::HaveIt,
            (true, false) => OtherCharts::SomeLackIt,
        }
    }

    /// The indicator picker's entry an applied indicator came from.
    fn library_entry(&self, chart_id: u64, key: IndicatorKey) -> Option<EntryKey> {
        match key {
            IndicatorKey::BuiltIn(kind) => Some(EntryKey::Native(kind)),
            IndicatorKey::Script(id) => {
                let chart = self.charts.iter().find(|chart| chart.id == chart_id)?;
                let mut scripts = chart.chart.pine_instances().iter();
                let script = scripts.find(|script| script.id == id)?;
                script.script_id.as_deref().map(EntryKey::of_script_id)
            }
        }
    }

    /// Whether the picker's entry is starred; `None` for a script that is no longer saved.
    fn is_favorite(&self, ctx: &Context, entry: &EntryKey) -> Option<bool> {
        match entry {
            EntryKey::Script(id) => script_catalog::scripts(ctx)
                .iter()
                .find(|script| script.id == *id)
                .map(|script| script.is_favorite),
            _ => Some(lock(&self.store).indicator_favorites().contains(entry)),
        }
    }

    fn set_favorite(&mut self, ctx: &Context, entry: &EntryKey, on: bool) {
        if self.is_favorite(ctx, entry) != Some(!on) {
            return;
        }
        match entry {
            EntryKey::Script(id) => script_catalog::set_favorite(ctx, id, on),
            _ => {
                let _ = lock(&self.store).toggle_indicator_favorite(entry);
            }
        }
    }

    fn show_template_dialogs(&mut self, ctx: &Context) {
        if !self.context.templates.has_dialog() {
            return;
        }
        let Some(chart_id) = self.context.templates_chart else {
            return;
        };
        let store = self.store.clone();
        let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == chart_id) else {
            self.context.templates_chart = None;
            return;
        };
        let preview = templates::Preview::new(
            &chart.symbol,
            chart.timeframe_in(self.shared_timeframe),
            chart.adjustment.display(
                &chart.candles,
                self.replay.cut_for(chart, self.shared_timeframe),
            ),
        );
        let _ = templates::dialogs(
            ctx,
            &mut self.context.templates,
            &store,
            &mut chart.chart,
            preview,
        );
    }

    // MARK: Running a command

    fn run_context_command(
        &mut self,
        ctx: &Context,
        host: &mut PaperHost,
        context: ChartContext,
        command: Command,
    ) -> Vec<WorkspaceAction> {
        let mut actions = Vec::new();
        // The menu may have been open while the chart or its target changed.
        if let Err(stale) = chart::context::check(&context, &self.live_state(&context)) {
            self.say(stale.message(), true);
            return actions;
        }
        let chart_id = context.chart_id;
        let Some(index) = self.chart_index(chart_id) else {
            return actions;
        };
        match command {
            Command::CopyPrice => {
                let format = self.charts[index].chart.price_format();
                match context.price() {
                    Some(price) => {
                        let text = format.plain(price);
                        ctx.copy_text(text.clone());
                        self.say(tr!("Copied {text}", text = text), false);
                    }
                    None => self.say(tr!("There is no price at that point."), true),
                }
            }
            Command::SymbolNote => self.open_symbol_note(chart_id),
            Command::CopyChartImage => self.begin_snapshot(
                ctx,
                chart_id,
                crate::model::chart::snapshot::SnapshotAction::CopyImage,
            ),
            Command::Paste => self.paste(ctx, &context, Placement::Auto),
            Command::PasteOriginal => self.paste(ctx, &context, Placement::Original),
            Command::PasteScreen => self.paste(ctx, &context, Placement::Screen),
            Command::SelectDrawings => self.select_all_drawings(context.chart_id),
            Command::ClearSelection => self.clear_drawing_selection(context.chart_id),
            Command::DuplicateChart => self.duplicate_chart(chart_id, ctx),
            Command::RemoveChart => self.removing_chart = Some(chart_id),
            Command::AddAlert => self.start_alert(&context, host),
            Command::DrawHorizontalLine => self.draw_horizontal_line(&context),
            Command::QuickOrder(order) => {
                if let Some(price) = context.price() {
                    self.open_ticket(host, index, Some((order.side, order.kind)), price);
                }
            }
            Command::AddOrder => {
                if let Some(price) = context.price() {
                    let cut = self
                        .replay
                        .cut_for(&self.charts[index], self.shared_timeframe);
                    let last = displayed_candles(&self.charts[index].candles, cut)
                        .last()
                        .map(|candle| candle.close);
                    let tick = Self::paper_instrument(&self.charts[index]).tick_size;
                    let suggestion = last
                        .and_then(|last| chart::context::suggest_orders(price, last, tick))
                        .map(|[first, _]| (first.side, first.kind));
                    self.open_ticket(host, index, suggestion, price);
                }
            }
            Command::ToggleTimeLock => {
                let card = &mut self.charts[index].chart;
                if card.time_lock().is_some() {
                    card.set_time_lock(None);
                } else {
                    card.set_time_lock(context.time_ms);
                }
            }
            Command::ToggleTable => {
                self.context.table_chart = toggled(self.context.table_chart, chart_id);
            }
            Command::ToggleObjectTree => {
                self.context.tree_chart = toggled(self.context.tree_chart, chart_id);
                if self.context.tree_chart.is_some() {
                    self.reclaim_panels
                        .push(crate::workspace::ReclaimPanel::ObjectTree);
                }
            }
            Command::ToggleSessionStats => {
                self.context.stats_chart = toggled(self.context.stats_chart, chart_id);
            }
            Command::HideNameMark => {
                crate::host::settings::apply_name_mark(
                    &local_charts_market_core::lock::lock(&self.store),
                    ctx,
                    false,
                );
                self.say(
                    tr!(
                        "The {app} name is hidden on every chart. Settings ▸ Appearance shows it again.",
                        app = crate::build_info::PICTURE_NAME
                    ),
                    false,
                );
            }
            Command::ApplyTemplate(id) => {
                let store = self.store.clone();
                let card = &mut self.charts[index].chart;
                match self.context.templates.apply(&store, id, card) {
                    Ok(name) => self.say(tr!("Applied the template “{name}”.", name = name), false),
                    Err(message) => self.say(message, true),
                }
            }
            Command::SaveTemplate => {
                self.context.templates_chart = Some(chart_id);
                self.context.templates.open_save();
            }
            Command::ManageTemplates => {
                self.context.templates_chart = Some(chart_id);
                self.context.templates.open_manage();
            }
            Command::ResetTemplate => {
                self.context.templates_chart = Some(chart_id);
                self.context.templates.open_reset();
            }
            Command::RemoveDrawings => self.tools.ask_to_remove_all(chart_id),
            Command::RemoveIndicators => self.context.confirm_remove_indicators = Some(chart_id),
            Command::Legends(action) => self.start_legend_action(chart_id, action),
            Command::OpenSettings | Command::OpenAxisSettings | Command::OpenStatusSettings => {
                self.settings_state = ChartSettingsState::default();
                self.settings_state.tab = match command {
                    Command::OpenAxisSettings => chart_settings::Tab::Scales,
                    Command::OpenStatusSettings => chart_settings::Tab::StatusLine,
                    _ => chart_settings::Tab::Appearance,
                };
                self.settings_chart = Some(chart_id);
            }
            Command::ToggleAutoScale => self.charts[index].chart.toggle_price_autoscale(),
            Command::ToggleAxis(option) => {
                let on = !option.value(&self.charts[index].chart.appearance().canvas);
                self.apply_preference(chart_id, MenuPreference::Axis(option, on), &[chart_id]);
            }
            Command::SetPositionDisplay(mode) => {
                self.apply_preference(
                    chart_id,
                    MenuPreference::PositionDisplay(Some(mode)),
                    &[chart_id],
                );
            }
            Command::ToggleRatio => {
                let chart = &mut self.charts[index];
                chart.chart.toggle_price_bar_ratio(chart.scale_mode);
            }
            Command::SetFreePan(free) => {
                self.apply_preference(
                    chart_id,
                    MenuPreference::Axis(AxisOption::FreePan, free),
                    &[chart_id],
                );
            }
            Command::ToggleScaleChartOnly => {
                let canvas = &mut self.charts[index].chart.appearance_mut().canvas;
                canvas.scale_chart_only = !canvas.scale_chart_only;
            }
            Command::SetScaleMode(mode) => self.set_scale_mode(chart_id, mode),
            Command::ToggleInvertedScale => {
                let inverted = self.charts[index].scale_inverted;
                self.set_scale_inverted(chart_id, !inverted);
            }
            Command::ChooseSessionCharts => self.open_session_targets(chart_id),
            Command::SetSession(session) => {
                actions.extend(self.set_session(chart_id, session, ctx));
            }
            Command::SetContinuousAdjustment(adjustment) => {
                self.set_continuous_adjustment(chart_id, adjustment, ctx);
            }
            Command::SetCloseBasis(basis) => {
                self.set_close_basis(chart_id, basis, ctx);
            }
            Command::ToggleBarCountdown => {
                let canvas = &mut self.charts[index].chart.appearance_mut().canvas;
                canvas.bar_countdown = !canvas.bar_countdown;
            }
            Command::ToggleLastPriceLabel => {
                let canvas = &mut self.charts[index].chart.appearance_mut().canvas;
                canvas.last_price_label = !canvas.last_price_label;
            }
            Command::ToggleLastPriceLine => {
                let canvas = &mut self.charts[index].chart.appearance_mut().canvas;
                canvas.last_price_line = !canvas.last_price_line;
            }
            Command::OpenFinancials => {
                let chart = &self.charts[index];
                let instrument = InstrumentId::new(chart.source, &chart.symbol);
                return vec![WorkspaceAction::OpenFinancials(instrument, None)];
            }
            Command::ResetChartView => self.charts[index].chart.reset_view_for_user(),
            Command::PaneSettings(_) => {
                self.settings_state = ChartSettingsState::default();
                self.settings_state.tab = chart_settings::Tab::Scripts;
                self.settings_chart = Some(chart_id);
            }
            Command::PaneToggle(instance) => self.toggle_script(chart_id, instance),
            Command::PaneResetPoints(instance) => self.reset_points(chart_id, instance),
            Command::PaneRemove(instance) => {
                self.edit_script(chart_id, &ScriptCommand::Remove(instance));
            }
            Command::SetTablesBelow(instance, below) => {
                self.set_tables_below(ctx, chart_id, instance, below);
            }
            Command::PaneOrder(instance, order) => {
                self.edit_script(chart_id, &ScriptCommand::order(instance, order));
            }
            Command::ToggleStatus(item) => {
                let mut canvas = self.charts[index].chart.appearance().canvas;
                if canvas.applies(item) {
                    canvas.toggle(item);
                    self.apply_preference(chart_id, MenuPreference::status(&canvas), &[chart_id]);
                }
            }
            Command::SetTitleFormat(format) => {
                let mut canvas = self.charts[index].chart.appearance().canvas;
                canvas.status_line.title_format = format;
                canvas.status_line.symbol_title = true;
                self.apply_preference(chart_id, MenuPreference::status(&canvas), &[chart_id]);
            }
            Command::ApplyStatusLine | Command::ApplyAxis(_) => {
                let canvas = self.charts[index].chart.appearance().canvas;
                let mut targets = self.chart_selection(chart_id, |chart| chart.is_market());
                let preference = if let Command::ApplyAxis(option) = command {
                    targets.select_all();
                    MenuPreference::Axis(option, option.value(&canvas))
                } else {
                    MenuPreference::status(&canvas)
                };
                self.context.apply_targets = Some((chart_id, preference, targets));
            }
            Command::SymbolInfo => self.context.symbol_info_chart = Some(chart_id),
            Command::ChooseIndicator => {
                self.focus_chart(chart_id);
                self.indicator_picker.open();
            }
            Command::SetWatchlist(list, on) => {
                use crate::ui::watchlist::sidebar::WatchlistAction;
                let chart = &self.charts[index];
                let action = if on {
                    WatchlistAction::AddToList {
                        list,
                        item: self.favorite_item(chart),
                    }
                } else {
                    WatchlistAction::RemoveFromList {
                        list,
                        instrument: Self::chart_instrument(chart),
                    }
                };
                self.apply_watchlist_actions(vec![action], ctx);
            }
            Command::ToggleIndicator(key) => {
                self.apply_indicator_action(chart_id, &Action::ToggleVisible(key));
            }
            Command::RemoveIndicator(key) => {
                let action = match key {
                    IndicatorKey::BuiltIn(kind) => Action::Remove(kind),
                    IndicatorKey::Script(instance) => Action::RemoveScript(instance),
                };
                self.apply_indicator_action(chart_id, &action);
            }
            Command::IndicatorSettings(IndicatorKey::Script(instance)) => {
                // The popover stands beside the menu row that asked for it.
                let anchor = pointer_anchor(ctx);
                self.open_script_popover(chart_id, instance, anchor);
            }
            Command::IndicatorSettings(IndicatorKey::BuiltIn(kind)) => {
                self.open_native_settings(chart_id, kind, Some(pointer_anchor(ctx)));
            }
            Command::IndicatorIntervals(key) => {
                self.open_visibility(chart_id, key, Some(pointer_anchor(ctx)));
            }
            Command::AddToCharts(key) => self.start_adding_to_charts(chart_id, key),
            Command::SetFavorite(key, on) => {
                if let Some(entry) = self.library_entry(chart_id, key) {
                    self.set_favorite(ctx, &entry, on);
                }
            }
            Command::IndicatorSource(instance) => {
                self.apply_indicator_action(chart_id, &Action::OpenSource(instance));
            }
            Command::EmaPeriod(period) => {
                self.apply_indicator_action(chart_id, &Action::EmaPeriod(period));
            }
            Command::OpenPineStudio => actions.push(WorkspaceAction::OpenPineScripts),
            Command::PineLogs(instance) => self.open_pine_logs(chart_id, Some(instance)),
            Command::AddPineAlert(instance) => self.open_pine_alert(chart_id, instance),
            Command::EditAlert(id) => self.edit_alert(id),
            Command::AlertsColor => self.context.alerts_color = Some(pointer_anchor(ctx)),
            Command::ToggleAlert(id) => {
                let next =
                    self.context.alerts.iter().find(|alert| alert.id == id).map(
                        |alert| match alert.state {
                            crate::model::alert::AlertState::Active => {
                                crate::model::alert::AlertState::Paused
                            }
                            _ => crate::model::alert::AlertState::Active,
                        },
                    );
                if let Some(state) = next {
                    actions.push(WorkspaceAction::SetAlertState { id, state });
                }
            }
            Command::DeleteAlert(id) => actions.extend(self.delete_alert_action(id)),
            Command::LiveOrder(request) => self.open_live_ticket(index, request),
            Command::CancelOrder(id) => {
                let failures = Self::apply_paper_overlay_actions(
                    host,
                    vec![PaperOverlayAction::CancelOrder(id)],
                );
                self.trade.report_paper_messages(&failures);
            }
            Command::ClosePosition(key) => {
                let account = self.charts[index]
                    .chart
                    .paper
                    .positions
                    .iter()
                    .find(|(position, _)| position.instrument.key == key)
                    .map(|(position, _)| position.account_id);
                if let Some(account_id) = account {
                    let failures = Self::apply_paper_overlay_actions(
                        host,
                        vec![PaperOverlayAction::ClosePosition {
                            account_id,
                            instrument_key: key,
                        }],
                    );
                    self.trade.report_paper_messages(&failures);
                }
            }
            Command::ShowPaperPanel => self.trade.open_panel(),
        }
        actions
    }

    /// Starts a price alert at the clicked price. The editor opens for the user to review; it
    /// saves nothing by itself.
    fn start_alert(&mut self, context: &ChartContext, _host: &PaperHost) {
        self.start_alert_at(context.chart_id, context.price());
    }

    /// Starts a price alert on `chart_id` at `price`: the click's price, or a horizontal line's.
    /// The editor opens for the user to review; it saves nothing by itself.
    pub(crate) fn start_alert_at(&mut self, chart_id: u64, price: Option<f64>) {
        if let Some(request) = self.chart_alert_request(chart_id, price) {
            self.alerts.request(request);
        }
    }

    pub(in crate::workspace) fn chart_alert_request(
        &mut self,
        chart_id: u64,
        price: Option<f64>,
    ) -> Option<AlertRequest> {
        let index = self.chart_index(chart_id)?;
        let chart = &self.charts[index];
        if !chart.is_market() || !ui::supports_alerts(chart.source) {
            self.say(tr!("Alerts are not available for this chart."), true);
            return None;
        }
        if self.replay.is_active() {
            self.say(tr!("Alerts are not available during replay."), true);
            return None;
        }
        let Some(price) = price.filter(|price| price.is_finite()) else {
            self.say(tr!("There is no price at that point."), true);
            return None;
        };
        let last = chart.market_close();
        Some(AlertRequest {
            asset: Self::alert_asset(chart),
            price: Some(price),
            last,
        })
    }

    /// Starts an order in the sheet at a price on the chart, for the user to review. `pending` is the
    /// side and type the price suggests; without it the order starts as a market order.
    fn open_ticket(
        &mut self,
        _host: &mut PaperHost,
        index: usize,
        pending: Option<(PaperOrderSide, PaperOrderType)>,
        price: f64,
    ) {
        if self.replay.is_active() {
            self.say(tr!("Paper orders are not available during replay."), true);
            return;
        }
        let chart = &self.charts[index];
        if Self::paper_access(chart) == PaperAccess::Unsupported {
            self.say(tr!("Paper trading is not available for this chart."), true);
            return;
        }
        self.focus_chart(chart.id);
        let price = price
            .is_finite()
            .then(|| price.to_string().parse::<degenview_brokers::Decimal>().ok())
            .flatten();
        let side = |side: PaperOrderSide| match side {
            PaperOrderSide::Buy => degenview_brokers::Side::Buy,
            PaperOrderSide::Sell => degenview_brokers::Side::Sell,
        };
        match pending {
            Some((order_side, kind)) => {
                let class = match kind {
                    PaperOrderType::Market => crate::trading::model::OrderClass::Market,
                    PaperOrderType::Limit => crate::trading::model::OrderClass::Limit,
                    PaperOrderType::Stop => crate::trading::model::OrderClass::Stop,
                    PaperOrderType::StopLimit => crate::trading::model::OrderClass::StopLimit,
                };
                self.start_order(side(order_side), Some(class), price);
            }
            None => self.start_order(
                degenview_brokers::Side::Buy,
                Some(crate::trading::model::OrderClass::Market),
                None,
            ),
        }
    }

    // MARK: Clipboard

    /// Copy and Paste from the keyboard: the platform reports them as events, not keys.
    pub(in crate::workspace) fn handle_clipboard(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        // A selected table cell takes the clipboard keys for itself; the chart's draw this frame
        // handles them.
        let cell_selected = crate::ui::take_table_cell_selected(ctx);
        if crate::ui::take_rejected_range(ctx) {
            self.say(paste::range_error(), true);
        }
        if self.indicator_picker.is_open()
            || self.symbol_picker.is_open()
            || self.interval_jump.is_some()
            || self.covered_for_keys(ctx)
            || self.sheet_over_charts()
            || self.tools.has_dialog()
            || self.content.sheet_open()
            || !crate::ui::kit::focus::chords_reach(ui)
            || cell_selected
        {
            return;
        }
        if let Some(id) = self.object_tree_target()
            && ui.input_mut(|input| shortcut::SELECT_ALL.consume_once(input))
        {
            self.select_listed_drawings(id);
        }
        let (copy, paste) = ui.input(|input| {
            let mut copy = false;
            let mut paste = None;
            for event in &input.events {
                match event {
                    egui::Event::Copy => copy = true,
                    egui::Event::Paste(_) | egui::Event::PasteImage(_) => {
                        paste = Some(event.clone())
                    }
                    _ => {}
                }
            }
            (copy, paste)
        });
        if copy {
            self.copy_selection(ctx);
        }
        match paste {
            Some(egui::Event::Paste(text)) => self.paste_text(ctx, &text),
            Some(egui::Event::PasteImage(pixels)) => {
                use crate::workspace::drawing::content::{Source, Target};
                self.start_picture(ctx, Source::Pixels(pixels), Target::Place { at_once: true });
            }
            _ => {}
        }
    }

    pub(in crate::workspace) fn copy_selection(&mut self, ctx: &Context) {
        let Some((chart_id, ids)) = self.tools.selection().cloned() else {
            return;
        };
        let Some(chart) = self.charts.iter().find(|chart| chart.id == chart_id) else {
            return;
        };
        // A group picked as a group in the Object tree is pasted as one; drawings picked as
        // drawings are pasted loose.
        let complete;
        let picked: &[groups::Item] = if self.tools.is_bulk_selection() {
            complete = groups::items_of(&chart.drawings, &ids);
            &complete
        } else if self.context.tree_chart == Some(chart_id) {
            &self.context.tree.picked
        } else {
            &[]
        };
        let selected = groups::carried(&chart.drawings, &ids, picked);
        let Some(clip) = DrawingClip::copy(&chart.symbol, &selected) else {
            return;
        };
        let from = Origin {
            market: chart.drawing_market(),
            tab: self.id,
            chart: chart_id,
        };
        let screen = self.plot_map(chart).map_or_else(Vec::new, |map| {
            clip.anchors().map(|anchor| map.fraction(anchor)).collect()
        });
        let clip = clip
            .taken_from(from, screen)
            .with_panes(chart.chart.pine_instances());
        let count = clip.count();
        // What Paste would refuse is not put on either clipboard.
        let text = match clip.encode() {
            Ok(text) => text,
            Err(error) => {
                self.say(error.to_string(), true);
                return;
            }
        };
        ctx.copy_text(text);
        ctx.data_mut(|data| data.insert_temp(clip_id(), clip));
        self.say(
            tr_n!(count, "Copied {count} drawing.", "Copied {count} drawings."),
            false,
        );
    }

    /// An internal drawing, a spreadsheet, an X link, or an inert, editable text note.
    fn paste_text(&mut self, ctx: &Context, text: &str) {
        use crate::model::chart::clipboard::ClipError;
        let clip = match DrawingClip::decode(text) {
            Ok(clip) => clip,
            Err(ClipError::NotDrawings) => {
                if text.contains('\t') || crate::native_bridge::spreadsheet_format_available() {
                    self.paste_annotation(text, true);
                } else if let Ok(link) = crate::model::annotation::link_card::Link::parse(text) {
                    self.place_pasted_link(link);
                } else {
                    self.paste_annotation(text, false);
                }
                return;
            }
            Err(error) => {
                self.say(error.to_string(), true);
                return;
            }
        };
        ctx.data_mut(|data| data.insert_temp(clip_id(), clip.clone()));
        let Some(chart_id) = self
            .context
            .hover
            .map(|(chart, _)| chart)
            .filter(|id| self.chart_index(*id).is_some())
            .or_else(|| self.resolved_focused_id())
        else {
            return;
        };
        self.place_clip(&clip, chart_id, Placement::Auto);
    }

    /// Paste from the menu: the copy waiting in the app clipboard, on the clicked chart.
    fn paste(&mut self, ctx: &Context, context: &ChartContext, placement: Placement) {
        let Some(clip) = stored_clip(ctx) else {
            self.say(tr!("There are no copied drawings to paste."), true);
            return;
        };
        self.place_clip(&clip, context.chart_id, placement);
    }

    /// What a chart's plot showed when it was last drawn.
    fn plot_map(&self, chart: &Chart) -> Option<PlotMap> {
        let cut = self.replay.cut_for(chart, self.shared_timeframe);
        chart.chart.plot_map(
            chart.adjustment.display(&chart.candles, cut),
            (&chart.symbol, chart.source),
        )
    }

    /// Paste on the same listing keeps exact timestamps and prices, even
    /// across providers. Duplicates on the original card are still separated.
    fn place_clip(&mut self, clip: &DrawingClip, chart_id: u64, placement: Placement) {
        let Some(index) = self.chart_index(chart_id) else {
            return;
        };
        let chart = &self.charts[index];
        if !chart.is_market() {
            return;
        }
        let target = InstrumentId::new(chart.source, &chart.symbol);
        let same_card = clip
            .origin()
            .is_some_and(|o| (o.tab, o.chart) == (self.id, chart_id));
        let same_feed = clip.origin().is_none_or(|o| o.market == target.key());
        let same_listing = same_feed
            || clip
                .origin()
                .and_then(|o| o.market.split_once(':'))
                .and_then(|(slug, symbol)| {
                    local_charts_market_core::DataSource::from_watchlist_slug(slug)
                        .map(|s| InstrumentId::new(s, symbol))
                })
                .is_some_and(|from| self.same_drawing_listing(&from, &target));
        let placement = match placement {
            Placement::Auto if same_card && same_feed => Placement::Offset,
            Placement::Auto if same_listing => Placement::Original,
            Placement::Auto => Placement::Screen,
            value => value,
        };
        let scripts = chart.chart.pine_instances();
        let (clip, skipped) = match clip.match_panes(scripts, same_card) {
            Ok(matched) => matched,
            Err(error) => {
                self.say(error.to_string(), true);
                return;
            }
        };
        let map = (placement != Placement::Original)
            .then(|| self.plot_map(chart))
            .flatten();
        let position = |index: usize, anchor: Anchor| {
            let Some((map, [x, y])) = map.as_ref().zip(clip.screen(index)) else {
                return anchor;
            };
            Anchor {
                time_ms: map.time_at(x),
                price: if placement == Placement::Offset {
                    map.lifted(anchor.price, PASTE_LIFT)
                } else {
                    map.price_at(y, 0.)
                },
            }
        };
        let log = chart.scale_mode.is_logarithmic();
        let first_own_id = chart.drawings.own_next_id();
        let panes: Vec<_> = scripts.iter().map(|s| s.id).collect();
        let drawings = match clip.placed(log, first_own_id, &panes, position) {
            Ok(drawings) => drawings,
            Err(error) => {
                self.say(error.to_string(), true);
                return;
            }
        };
        let ids: Vec<u64> = drawings.iter().map(Drawing::id).collect();
        let count = ids.len();
        let chart = &mut self.charts[index];
        chart.drawings.reserve_ids(first_own_id + count as u64);
        let commands = drawings.into_iter().map(DrawingCommand::Add).collect();
        self.apply_drawing_commands(chart_id, commands);
        // A paste while drawings are hidden would vanish; show them again.
        self.tools.reveal_all();
        self.select_drawings(chart_id, ids);
        // Preserve complete folders when the pasted set is copied again.
        self.tools.mark_bulk_selection();
        self.say(
            if skipped == 0 {
                tr_n!(count, "Pasted {count} drawing.", "Pasted {count} drawings.")
            } else {
                tr!(
                    "Pasted {count}. Skipped {skipped} without a matching indicator pane.",
                    count = count,
                    skipped = skipped
                )
            },
            false,
        );
    }

    // MARK: Panels

    /// The chart the Object tree would list: the focused one, when it shows a market.
    pub(in crate::workspace) fn object_tree_target(&self) -> Option<u64> {
        let id = self.resolved_focused_id()?;
        self.charts
            .iter()
            .any(|chart| chart.id == id && chart.is_market())
            .then_some(id)
    }

    pub(crate) fn dock_object_tree(&mut self, chart_id: u64) {
        if self.charts.iter().any(|c| c.id == chart_id && c.is_market()) {
            self.context.tree_chart = Some(chart_id);
        } else {
            self.context.tree_chart = self.object_tree_target();
        }
        self.context.tree.forget_chart();
    }

    pub(crate) fn object_tree_open(&self) -> bool {
        self.context.tree_chart.is_some()
    }

    /// The toolbar's button and the shortcut: closes the Object tree, or opens it on the focused
    /// chart.
    pub(in crate::workspace) fn toggle_object_tree(&mut self) {
        self.context.tree_chart = match self.context.tree_chart {
            Some(_) => None,
            None => self.object_tree_target(),
        };
        if self.context.tree_chart.is_some() {
            self.reclaim_panels.push(crate::workspace::ReclaimPanel::ObjectTree);
        }
        self.context.tree.forget_chart();
    }

    /// Keeps the open panels honest: each follows its chart, and only that chart builds a feed.
    pub(in crate::workspace) fn sync_context_panels(&mut self) {
        // The Object tree is of the chart being worked on, as TradingView's is.
        if let Some(shown) = self.context.tree_chart
            && let Some(focused) = self.focused
            && shown != focused
            && self
                .charts
                .iter()
                .any(|chart| chart.id == focused && chart.is_market())
        {
            self.context.tree_chart = Some(focused);
            self.context.tree.forget_chart();
        }
        for panel in [
            &mut self.context.table_chart,
            &mut self.context.tree_chart,
            &mut self.context.stats_chart,
        ] {
            if panel.is_some_and(|id| !self.charts.iter().any(|chart| chart.id == id)) {
                *panel = None;
            }
        }
        if self
            .context
            .logs
            .chart
            .is_some_and(|id| !self.charts.iter().any(|chart| chart.id == id))
        {
            self.context.logs.chart = None;
        }
        let table = self.context.table_chart;
        let inspecting = (self.data_window || self.data_window_detached)
            .then(|| self.resolved_focused_id())
            .flatten();
        let replaying = self.replay.is_engaged();
        for chart in &mut self.charts {
            chart
                .chart
                .set_table_wanted(table == Some(chart.id) || inspecting == Some(chart.id));
            let mut lines = if chart.is_market() {
                crate::model::alert::line::lines_for(
                    &self.context.alerts,
                    &InstrumentId::new(chart.source, &chart.symbol),
                    self.alerts.fx_rates(),
                )
            } else {
                Vec::new()
            };
            if !lines.is_empty() {
                // A level moved while the replay rewinds the market would be judged against a
                // price that is not the market's.
                for line in &mut lines {
                    line.editable &= !replaying;
                }
                let cut = self.replay.cut_for(chart, self.shared_timeframe);
                let last = displayed_candles(&chart.candles, cut)
                    .last()
                    .map(|candle| candle.close);
                // A series of the user's own has the step it says it has.
                let tick = chart
                    .source
                    .min_tick(&chart.symbol)
                    .unwrap_or_else(|| Self::paper_instrument(chart).tick_size);
                chart.chart.set_alert_market(
                    last,
                    tick,
                    chart.source.takes_alert_levels_below_zero(),
                );
            }
            chart.chart.set_alert_lines(lines);
        }
    }

    fn delete_alert_action(&self, id: crate::model::alert::AlertId) -> Option<WorkspaceAction> {
        let original = self.context.alerts.iter().find(|alert| alert.id == id)?;
        Some(WorkspaceAction::DeleteAlert(Box::new(original.clone())))
    }

    /// Opens the editor on alert `id`, unless it is gone.
    fn edit_alert(&mut self, id: crate::model::alert::AlertId) {
        if let Some(alert) = self.context.alerts.iter().find(|alert| alert.id == id) {
            self.alerts.edit(alert);
        }
    }

    /// Shows every chart's alerts as `look` says, in all windows, and saves it once no button is
    /// held: a colour dragged through the picker is one choice. Applied even when the save fails.
    pub(in crate::workspace) fn change_alert_look(
        &mut self,
        ctx: &Context,
        look: chart::alert_look::AlertLook,
    ) {
        if chart::alert_look::active() == look {
            return;
        }
        chart::alert_look::set_active(look);
        self.context.alert_look_unsaved = true;
        self.save_alert_look(ctx);
        // The root window asks the others to repaint.
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    fn save_alert_look(&mut self, ctx: &Context) {
        if self.context.alert_look_unsaved && !ctx.input(|input| input.pointer.any_down()) {
            self.context.alert_look_unsaved = false;
            let look = chart::alert_look::active();
            let _ = local_charts_market_core::lock::lock(&self.store).set_alert_look(look);
        }
    }

    /// The picker behind "Change alerts color…".
    fn show_alerts_color(&mut self, ctx: &Context) {
        self.save_alert_look(ctx);
        let Some(anchor) = self.context.alerts_color else {
            return;
        };
        let mut look = chart::alert_look::active();
        if ui::alerts_color_popover(ctx, anchor, &mut look) {
            self.context.alerts_color = None;
        }
        self.change_alert_look(ctx, look);
    }

    /// Turns the alert tags dropped on a new level since the last frame into saves, and the bins
    /// clicked into deletes. A pill clicked opens the editor.
    fn apply_alert_moves(&mut self) -> Vec<WorkspaceAction> {
        let mut actions = Vec::new();
        for index in 0..self.charts.len() {
            actions.extend(
                self.charts[index]
                    .chart
                    .take_alert_deletes()
                    .into_iter()
                    .filter_map(|id| self.delete_alert_action(id)),
            );
            if let Some(id) = self.charts[index].chart.take_alert_edit() {
                self.edit_alert(id);
            }
            for moved in self.charts[index].chart.take_alert_moves() {
                actions.extend(self.move_alert(index, moved));
            }
            let chart_id = self.charts[index].id;
            for command in self.charts[index].chart.take_script_commands() {
                self.edit_script(chart_id, &command);
            }
        }
        actions
    }

    /// The save for alert `moved.id` dragged to `moved.price` on chart `index`. The level is the
    /// drop's, in the alert's unit; the side is the one the level is on from the market's
    /// last price, as for "Add alert at this price". State, frequency, note and webhooks stay.
    fn move_alert(&mut self, index: usize, moved: ui::AlertMove) -> Option<WorkspaceAction> {
        if self.replay.is_engaged() {
            self.say(tr!("Alerts are not available during replay."), true);
            return None;
        }
        let chart = &self.charts[index];
        let market = InstrumentId::new(chart.source, &chart.symbol);
        let cut = self.replay.cut_for(chart, self.shared_timeframe);
        let last = displayed_candles(&chart.candles, cut)
            .last()
            .map(|candle| candle.close);
        let alert = self
            .context
            .alerts
            .iter()
            .find(|alert| alert.id == moved.id && alert.asset.instrument == market)?;
        let Some(rate) = alert.unit.rate(&alert.asset, self.alerts.fx_rates()) else {
            self.say(
                tr!("The exchange rate for this alert is not available yet."),
                true,
            );
            return None;
        };
        let way = alert
            .condition
            .way()
            .map(|way| crate::model::alert::line::way_after_drag(way, moved.price, last))?;
        // The rate leaves float noise (`90.00000000000001`) the alert would show.
        let target: f64 = format!("{:.9e}", moved.price * rate)
            .parse()
            .unwrap_or(moved.price * rate);
        let condition = match (&alert.condition, way) {
            // An alert that watches both ways keeps doing so wherever it is dropped.
            (AlertCondition::Crosses { .. }, _) => AlertCondition::Crosses { target },
            (
                AlertCondition::CrossesAbove { .. } | AlertCondition::CrossesBelow { .. },
                Way::Up,
            ) => AlertCondition::CrossesAbove { target },
            (
                AlertCondition::CrossesAbove { .. } | AlertCondition::CrossesBelow { .. },
                Way::Down,
            ) => AlertCondition::CrossesBelow { target },
            // A percentage alert has no level of its own to move.
            _ => return None,
        };
        if condition == alert.condition {
            return None;
        }
        let mut alert = alert.clone();
        alert.condition = condition;
        Some(WorkspaceAction::MoveAlert {
            alert: Box::new(alert),
            baseline: last.map(|last| last * rate),
        })
    }

    pub(in crate::workspace) fn show_data_window(&mut self, ui: &mut egui::Ui) {
        if self.show_data_window_body(ui) {
            self.data_window = false;
        }
    }

    /// Renders the Data window inside its detached native window. Returns `true` when closed or
    /// when the workspace no longer has a focused market chart.
    pub(crate) fn show_detached_data_window(&mut self, ui: &mut egui::Ui) -> bool {
        self.show_data_window_body(ui)
    }

    fn show_data_window_body(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(chart) = self
            .charts
            .iter()
            .find(|c| Some(c.id) == self.resolved_focused_id() && c.is_market())
        else {
            return true;
        };
        let title = format!(
            "{} · {}",
            chart.display_title(),
            chart.timeframe_in(self.shared_timeframe).label()
        );
        let time = self
            .crosshair
            .as_ref()
            .filter(|c| c.owner_id == chart.id || self.sync.crosshair)
            .and_then(|c| c.time)
            .map(|period| period.from);
        let feed = chart.chart.table_feed();
        table_view::data_window(
            ui,
            &title,
            feed.as_deref(),
            chart.chart.price_format(),
            time,
        )
    }

    pub(in crate::workspace) fn show_table_panel(&mut self, ui: &mut egui::Ui) {
        let Some(chart_id) = self.context.table_chart else {
            return;
        };
        let Some(index) = self.chart_index(chart_id) else {
            return;
        };
        let chart = &self.charts[index];
        let timeframe = chart.timeframe_in(self.shared_timeframe);
        let title = format!("{} {}", chart.display_title(), timeframe.label());
        let price = chart.chart.price_format();
        let feed = chart.chart.table_feed();
        let action = table_view::show(ui, &mut self.context.table, &title, feed.as_deref(), price);
        if action == Some(TableAction::Close) {
            self.context.table_chart = None;
        }
    }

    /// The Session statistics panel: the bars the chart draws (its market's own candles, cut at the
    /// replay position, never a constructed type's bars) put to the panel's question.
    pub(in crate::workspace) fn show_stats_panel(&mut self, ui: &mut egui::Ui) {
        let Some(chart_id) = self.context.stats_chart else {
            return;
        };
        let Some(index) = self.chart_index(chart_id) else {
            return;
        };
        let timeframe = self.charts[index].timeframe_in(self.shared_timeframe);
        let title = format!(
            "{} {}",
            self.charts[index].display_title(),
            timeframe.label()
        );
        let hours = session_stats::MarketHours::for_market(
            self.charts[index].source,
            &self.charts[index].symbol,
        );
        let bar_ms = timeframe.nominal_ms();
        // The chart data borrows the workspace, so the panel's state is lent out for the frame.
        let mut state = std::mem::take(&mut self.context.stats);
        let action = {
            let data = self.chart_data(chart_id);
            let revision = data
                .as_ref()
                .map(|data| self.charts[index].displayed_revision(data.replay_ms));
            let input = data.as_ref().map(|data| session_stats_view::Input {
                chart_id,
                bars: data.candles,
                bar_ms,
                hours,
                session: data.session,
                replay: data.replay_ms.is_some(),
            });
            session_stats_view::show_with_revision(ui, &mut state, &title, input, revision)
        };
        self.context.stats = state;
        if action == Some(session_stats_view::Action::Close) {
            self.context.stats_chart = None;
        }
    }

    pub(in crate::workspace) fn show_tree_panel(&mut self, ui: &mut egui::Ui) {
        let Some(chart_id) = self.context.tree_chart else {
            return;
        };
        if self.show_tree_for_chart(ui, chart_id).0 {
            self.context.tree_chart = None;
        }
    }

    /// Renders the Object tree inside its detached native window. Follows the focused market chart
    /// if it changed, and returns `(closed, interacted)`.
    pub(crate) fn show_detached_tree_panel(
        &mut self,
        ui: &mut egui::Ui,
        chart_id: &mut u64,
    ) -> (bool, bool) {
        if let Some(focused) = self.focused
            && *chart_id != focused
            && self
                .charts
                .iter()
                .any(|chart| chart.id == focused && chart.is_market())
        {
            *chart_id = focused;
            self.context.tree.forget_chart();
        }
        self.show_tree_for_chart(ui, *chart_id)
    }

    fn show_tree_for_chart(&mut self, ui: &mut egui::Ui, chart_id: u64) -> (bool, bool) {
        let Some(index) = self.chart_index(chart_id) else {
            return (true, false);
        };
        let chart = &self.charts[index];
        if ui.rect_contains_pointer(ui.max_rect()) {
            // The tree is acting on its own chart. An earlier visit to a
            // different plot must not redirect the next keyboard paste.
            self.context.hover = self.context.hover.filter(|(id, _)| *id == chart_id);
        }
        let (title, every) = selection::tree_rows(chart);
        let rows = chart::object_tree::matching(&every, &self.context.tree.filter);
        let selected = self.tools.selected_on(chart_id);
        if self.tools.is_bulk_selection()
            && !selected.is_empty()
            && self.context.tree.picked.is_empty()
        {
            self.context.tree.picked = groups::items_of(&chart.drawings, &selected);
        }
        if self.context.tree.order.uses_edits() {
            self.history
                .drawing_recency(chart_id, &mut self.context.tree.recent_edits);
        }
        let actions = tree_view::show(ui, &mut self.context.tree, &title, &rows, &every, &selected);
        let interacted = !actions.is_empty();
        let mut closed = false;
        for action in actions {
            if matches!(action, TreeAction::Close) {
                closed = true;
            }
            self.apply_tree_action(ui.ctx(), chart_id, action);
        }
        (closed, interacted)
    }

    /// What the user did in the Object Tree, through the paths the chart's own controls use.
    fn apply_tree_action(&mut self, ctx: &Context, chart_id: u64, action: TreeAction) {
        let Some(index) = self.chart_index(chart_id) else {
            return;
        };
        let drawing = |workspace: &Self, id: u64| {
            workspace.charts[index]
                .drawings
                .iter()
                .find(|candidate| candidate.stored_id() == id)
                .cloned()
        };
        match action {
            TreeAction::Close => self.context.tree_chart = None,
            TreeAction::Select(_) => self.focus_chart(chart_id),
            TreeAction::SelectAll => self.select_listed_drawings(chart_id),
            TreeAction::ClearSelection => self.clear_drawing_selection(chart_id),
            TreeAction::Pick(ids) => {
                self.select_drawings(chart_id, ids);
                self.focus_chart(chart_id);
            }
            TreeAction::Settings(TreeKey::Drawing(id)) => {
                self.open_drawing_properties(chart_id, id);
            }
            TreeAction::Settings(TreeKey::Indicator(IndicatorKey::BuiltIn(kind))) => {
                self.open_native_settings(chart_id, kind, None);
            }
            TreeAction::Settings(TreeKey::Indicator(IndicatorKey::Script(id))) => {
                let at = ctx.content_rect().center();
                self.open_script_popover(chart_id, id, Rect::from_min_size(at, Vec2::ZERO));
            }
            TreeAction::Settings(TreeKey::Overlay(_)) => {
                // The Compare page, as from the legend's pill.
                self.settings_state = ChartSettingsState::default();
                self.settings_state.tab = chart_settings::Tab::Overlays;
                self.settings_chart = Some(chart_id);
            }
            TreeAction::Settings(_) => {}
            TreeAction::ToggleShown(TreeKey::Indicator(IndicatorKey::BuiltIn(indicator))) => {
                self.edit_built_ins(chart_id, |config| indicator.toggle_visible(config));
            }
            TreeAction::ToggleShown(TreeKey::Indicator(IndicatorKey::Script(id))) => {
                self.toggle_script(chart_id, id);
            }
            TreeAction::ToggleShown(TreeKey::Overlay(id)) => {
                // One undo step, from `apply_overlay_command` itself.
                if let Some(visible) = self.charts[index].overlays.get(id).map(|o| o.visible) {
                    self.apply_overlay_command(chart_id, OverlayCommand::SetVisible(id, !visible));
                }
            }
            TreeAction::ToggleShown(_) => {}
            TreeAction::SetShown(ids, shown) => {
                self.change_drawings(chart_id, &ids, |drawing| drawing.set_hidden(!shown));
            }
            TreeAction::SetLocked(ids, locked) => {
                self.change_drawings(chart_id, &ids, |drawing| drawing.set_locked(locked));
            }
            TreeAction::Delete(TreeKey::Drawing(id)) => {
                if drawing(self, id).is_some_and(|d| !d.locked()) {
                    self.apply_drawing_commands(chart_id, vec![DrawingCommand::Remove(id)]);
                    self.tools.deselect(id);
                }
            }
            TreeAction::Share(ids, reach) => self.share_drawings(chart_id, &ids, reach),
            TreeAction::DeleteDrawings(ids) => self.remove_drawings(chart_id, ids),
            // Nothing to group is not a refusal to explain.
            TreeAction::Group(items) if items.is_empty() => {}
            TreeAction::Group(items) => {
                let drawings = &self.charts[index].drawings;
                let name = groups::free_name(drawings, |n| tr!("Group {number}", number = n));
                let id = new_group_id();
                let command = DrawingCommand::Group { items, id, name };
                self.apply_drawing_commands(chart_id, vec![command]);
                let tree = groups::build(&self.charts[index].drawings);
                let Some(group) = groups::group(&tree, id) else {
                    let number = MAX_GROUP_DEPTH;
                    self.say(
                        tr!("Groups nest up to {number} deep.", number = number),
                        true,
                    );
                    return;
                };
                let members = group.members();
                // A group just made is shown with what it holds.
                self.context.tree.opened.insert(id);
                self.context.tree.picked = vec![groups::Item::Group(id)];
                self.select_drawings(chart_id, members);
            }
            TreeAction::Move { items, place } => {
                let command = DrawingCommand::Move { items, place };
                self.apply_drawing_commands(chart_id, vec![command]);
            }
            TreeAction::Rename(TreeKey::Group(id), name) => {
                let command = DrawingCommand::RenameGroup { id, name };
                self.apply_drawing_commands(chart_id, vec![command]);
            }
            TreeAction::Rename(TreeKey::Drawing(id), name) => {
                let command = DrawingCommand::RenameDrawing { id, name };
                self.apply_drawing_commands(chart_id, vec![command]);
            }
            TreeAction::Rename(..) => {}
            TreeAction::Clone(ids) => {
                self.focus_chart(chart_id);
                // A copy made while drawings are hidden would not be seen.
                self.tools.reveal_all();
                self.charts[index].chart.clone_drawings(ids);
            }
            TreeAction::Copy(ids) => {
                if self.tools.selected_on(chart_id) != ids {
                    self.select_drawings(chart_id, ids);
                }
                self.copy_selection(ctx);
            }
            TreeAction::Delete(TreeKey::Indicator(IndicatorKey::BuiltIn(indicator))) => {
                self.edit_built_ins(chart_id, |config| indicator.set_applied(config, false));
            }
            TreeAction::Delete(TreeKey::Indicator(IndicatorKey::Script(id))) => {
                self.edit_script(chart_id, &ScriptCommand::Remove(id));
            }
            TreeAction::Delete(TreeKey::Overlay(id)) => {
                self.apply_overlay_command(chart_id, OverlayCommand::Remove(id));
            }
            TreeAction::Delete(_) => {}
            TreeAction::Reorder(id, step) => {
                self.apply_drawing_commands(
                    chart_id,
                    vec![DrawingCommand::Reorder {
                        ids: vec![id],
                        step,
                    }],
                );
            }
            TreeAction::Drop {
                key: TreeKey::Overlay(id),
                over: TreeKey::Overlay(over),
            } => {
                if let Some(to) = self.charts[index].overlays.position(over) {
                    self.apply_overlay_command(chart_id, OverlayCommand::Move(id, Move::To(to)));
                }
            }
            TreeAction::Drop {
                key: TreeKey::Indicator(IndicatorKey::Script(id)),
                over: TreeKey::Indicator(IndicatorKey::Script(over)),
            } => {
                let scripts = self.charts[index].chart.pine_instances();
                let place = |id: u64| scripts.iter().position(|script| script.id == id);
                if let Some(to) = place(over) {
                    self.edit_script(chart_id, &ScriptCommand::MoveTo(id, to));
                }
            }
            TreeAction::Drop { .. } => {}
        }
    }

    /// Changes each of the drawings `ids` as one undo step.
    fn change_drawings(&mut self, chart_id: u64, ids: &[u64], change: impl Fn(&mut Drawing)) {
        let Some(index) = self.chart_index(chart_id) else {
            return;
        };
        let commands = self.charts[index]
            .drawings
            .iter()
            .filter(|drawing| ids.contains(&drawing.id()))
            .map(|drawing| {
                let mut changed = drawing.clone();
                change(&mut changed);
                DrawingCommand::Replace {
                    id: drawing.id(),
                    drawing: changed,
                }
            })
            .collect();
        self.apply_drawing_commands(chart_id, commands);
    }

    // MARK: Removing indicators

    /// Puts the chart's built-in indicators on the undo stack before they change.
    /// Changes a chart's built-in indicators; a change that makes a difference is one undo step.
    /// Returns whether there is such a chart.
    pub(in crate::workspace) fn edit_built_ins(
        &mut self,
        chart_id: u64,
        edit: impl FnOnce(&mut IndicatorConfig),
    ) -> bool {
        let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == chart_id) else {
            return false;
        };
        let before = Snapshot::built_ins_of(chart);
        let was = chart.indicators.clone();
        edit(&mut chart.indicators);
        if chart.indicators != was {
            let now = chart.indicators.clone();
            let mut parts = vec![(chart_id, before)];
            parts.extend(self.follow_native_edits(chart_id, &was, &now));
            self.history.record_change(chart_id, parts);
        }
        true
    }

    /// The original, explicitly labelled cleanup also takes off comparisons.
    fn remove_all_indicators(&mut self, chart_id: u64) {
        self.remove_studies(chart_id, &[chart_id], true);
    }

    fn confirm_preference_targets(&mut self, ctx: &Context) {
        let Some((origin, preference, mut targets)) = self.context.apply_targets.take() else {
            return;
        };
        let (title, description) = match preference {
            MenuPreference::Axis(AxisOption::AlertLines, on) => (
                tr!("Apply alert lines"),
                if on {
                    tr!("Show the alert lines on the selected charts.")
                } else {
                    tr!("Hide the alert lines on the selected charts.")
                },
            ),
            MenuPreference::Axis(_, free) => (
                tr!("Apply panning"),
                if free {
                    tr!("Allow free panning even in Auto on the selected charts.")
                } else {
                    tr!("Keep drags horizontal while Auto is on for the selected charts.")
                },
            ),
            MenuPreference::Status(..) => (
                tr!("Apply status line"),
                tr!("Choose charts in this layout to use these status line settings."),
            ),
            MenuPreference::PositionDisplay(_) => (
                tr!("Apply position display"),
                tr!("Choose charts in this layout to use this position display mode."),
            ),
        };
        match targets.dialog(
            ctx,
            Id::unique(("apply-chart-preference", self.id)),
            title,
            description,
            tr!("Apply"),
            false,
        ) {
            None => self.context.apply_targets = Some((origin, preference, targets)),
            Some(false) => {}
            Some(true) => {
                self.finish_preference_targets(origin, preference, &targets);
                ctx.request_repaint();
            }
        }
    }

    fn finish_preference_targets(
        &mut self,
        origin: u64,
        preference: MenuPreference,
        targets: &Selection,
    ) {
        if self.chart_index(origin).is_none()
            || self
                .chart_selection(origin, |chart| chart.is_market())
                .choices()
                != targets.choices()
        {
            self.say(
                tr!("The chart list changed. Choose the charts again."),
                true,
            );
            return;
        }
        self.apply_preference(origin, preference, &targets.selected());
    }

    fn apply_preference(&mut self, origin: u64, preference: MenuPreference, targets: &[u64]) {
        let mut changes = Vec::new();
        for chart in &mut self.charts {
            if chart.is_market() && targets.contains(&chart.id) {
                let old = preference.swap(&mut chart.chart.appearance_mut().canvas);
                if old != preference {
                    changes.push((chart.id, Snapshot::ChartPreference(old)));
                }
            }
        }
        if !changes.is_empty() {
            self.history.record_change(origin, changes);
        }
    }

    /// The confirmation behind "Remove indicators and comparisons". Saved scripts and their alert
    /// subscriptions are left alone: only the chart's instances go, and Undo brings them back.
    fn confirm_indicators_removal(&mut self, ctx: &Context) {
        let Some(chart_id) = self.context.confirm_remove_indicators else {
            return;
        };
        let Some(chart) = self.charts.iter().find(|chart| chart.id == chart_id) else {
            self.context.confirm_remove_indicators = None;
            return;
        };
        let compared = legends::comparisons(chart);
        let count = legends::studies(chart) + compared;
        if count == 0 {
            self.context.confirm_remove_indicators = None;
            return;
        }
        let message = match compared {
            0 => tr_n!(
                count,
                "{count} indicator will be removed from this chart. Saved scripts are kept, and you can undo it.",
                "{count} indicators will be removed from this chart. Saved scripts are kept, and you can undo it."
            ),
            1 => tr_n!(
                count,
                "{count} indicator, the compared symbol included, will be removed from this chart. Saved scripts are kept, and you can undo it.",
                "{count} indicators, the compared symbol included, will be removed from this chart. Saved scripts are kept, and you can undo it."
            ),
            n => tr_n!(
                count,
                "{count} indicator, the {compared} compared symbols included, will be removed from this chart. Saved scripts are kept, and you can undo it.",
                "{count} indicators, the {compared} compared symbols included, will be removed from this chart. Saved scripts are kept, and you can undo it.",
                compared = n
            ),
        };
        let result = ui::kit::confirm(
            ctx,
            Id::unique(("remove-indicators", self.id)),
            &ui::kit::Confirm {
                icon: ui::icons::Icon::Trash,
                title: tr!("Remove all indicators?"),
                message: &message,
                destructive: tr!("Remove All"),
            },
        );
        match result {
            Some(ui::kit::ConfirmOutcome::Confirmed) => {
                self.context.confirm_remove_indicators = None;
                self.remove_all_indicators(chart_id);
            }
            Some(ui::kit::ConfirmOutcome::Cancelled) => {
                self.context.confirm_remove_indicators = None;
            }
            None => {}
        }
    }
}

/// `current` with `id` toggled in or out.
fn toggled(current: Option<u64>, id: u64) -> Option<u64> {
    if current == Some(id) { None } else { Some(id) }
}

#[cfg(test)]
mod click_tests;
#[cfg(test)]
mod tests;
