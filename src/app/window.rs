use super::AppAction;
use super::LocalChartsApp;
use super::alert::SharedFxRates;
use super::mcp::McpQuestions;
use super::now_ms;
use super::session::{ExitQuestion, SessionSaveError};
use super::tabs::SharedTabs;
use super::tabs::TabContent;
use super::tabs::show_tab;
use crate::host::alert::AlertHost;
use crate::host::paper::PaperHost;
use crate::host::portfolio::PortfolioHost;
use crate::host::portfolio::card::PortfolioCardEnv;
use crate::host::settings::{SettingsHost, SettingsHostAction};
use crate::host::setup::{Outcome, SetupAssistant};
use crate::host::snapshot::SnapshotHost;
use crate::host::tab::window::TabWindowHost;
use crate::host::update::{Phase, UpdateHost, UpdateView};
use crate::i18n::tr;
use crate::model::alert::{AlertRuntimeCommand, AlertRuntimeCommandPayload};
use crate::model::pages::{ListPages, PagedList};
use crate::model::tab::saved_window::WindowState;
use crate::model::tab::windows::WindowId;
use crate::model::watchlist::WatchlistInstrument;
use crate::native_bridge;
use crate::service::alert::background_service::BackgroundAlertService;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::ui::alert::banner::{BannerAction, SharedAlertBanner};
use crate::ui::chart::symbol_picker;
use crate::ui::icons::Icon;
use crate::ui::kit;
use crate::ui::settings::app_themes::preview::Preview;
use crate::ui::settings::mcp::McpSettingsInput;
use crate::ui::settings::window;
use crate::ui::shortcut;
use crate::ui::theme;
use crate::ui::window::tab_bar::{self, TabBar, TabView, WindowChoice};
use crate::ui::window::update_sheet;
use eframe::egui;
use local_charts_market_core::lock::lock;
use std::sync::{Arc, Mutex};

/// The Settings window's viewport (the same id `sync_settings_viewport` opens it under).
/// The viewport of the assistant's own window.
pub(super) fn doji_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("local-charts-doji")
}

pub(super) fn settings_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("degenview-settings")
}

/// Take a bounded copy while the chart is unlocked by the other viewports.
/// The chart has already applied adjustments and the replay cut. A current quote
/// must never leak into a replay, even if it is already in the quote book.
fn settings_preview(tabs: &SharedTabs, quotes: &WatchlistQuoteBook) -> Option<Preview> {
    let content = tabs.content(tabs.focused_tab())?;
    let (mut preview, instrument) = {
        let tab = lock(&content);
        let TabContent::Chart(chart) = &*tab else {
            return None;
        };
        let data = chart.chart_data(chart.focused_market_chart_id()?)?;
        let title = chart.tab_chart()?;
        let quoted = data.replay_ms.is_none() && title.wants_quote();
        (
            Preview::new(title, data.timeframe, data.candles),
            quoted.then_some(data.instrument),
        )
    };
    preview.quote = instrument.and_then(|market| quotes.get(&market));
    Some(preview)
}

/// Brings an already-open Settings or Alerts window in front of the tab windows. Asking to open
/// a window that exists but sits behind the main one would otherwise do nothing visible.
pub(super) fn raise_viewport(ctx: &egui::Context, viewport: egui::ViewportId) {
    ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::Focus);
    ctx.request_repaint_of(viewport);
}

/// Titles the window, but only when the title changed. Every viewport command asks egui for
/// another frame, so sending the same title each frame kept the app repainting at the display's
/// rate for as long as a window was open.
pub(super) fn set_window_title(ctx: &egui::Context, title: String) {
    let remembered = egui::Id::unique(("window_title", ctx.viewport_id()));
    let unchanged = ctx.data(|data| data.get_temp::<String>(remembered).as_ref() == Some(&title));
    if !unchanged {
        ctx.data_mut(|data| data.insert_temp(remembered, title.clone()));
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }
}

/// What every window callback needs; cloned into each deferred viewport.
#[derive(Clone)]
pub(super) struct WindowEnv {
    pub(super) tabs: SharedTabs,
    pub(super) portfolio_host: Arc<Mutex<PortfolioHost>>,
    pub(super) card_env: PortfolioCardEnv,
    pub(super) paper_host: Arc<Mutex<PaperHost>>,
    pub(super) trading_hub: Arc<crate::host::trading::TradingHub>,
    pub(super) alert_host: Arc<Mutex<AlertHost>>,
    pub(super) alert_scripts: Arc<Mutex<crate::host::pine::subscription::PineSubscriptionHost>>,
    pub(super) alert_fx: SharedFxRates,
    pub(super) app_actions: Arc<Mutex<Vec<AppAction>>>,
    pub(super) session_save_error: SessionSaveError,
    pub(super) updates: UpdateHost,
    pub(super) setup: SetupAssistant,
    pub(super) snapshots: SnapshotHost,
    pub(super) liquidations: crate::host::liquidation::LiquidationHost,
    pub(super) fundamentals: Option<crate::host::fundamentals::FundamentalsHost>,
    pub(super) calendar: crate::host::calendar::CalendarHost,
    pub(super) account: crate::host::account::AccountHost,
    pub(super) news: crate::host::news::NewsHost,
    pub(super) quote_access: crate::service::watchlist_quotes::QuoteAccess,
    pub(super) taker_flow: crate::host::taker_flow::TakerFlowHost,
    pub(super) depth: crate::host::depth::DepthHost,
    pub(super) mcp_questions: McpQuestions,
    /// Doji, the built-in assistant, whose window floats over the focused window.
    pub(super) doji: super::mcp::DojiWindow,
    pub(super) screener: crate::workspace::screener::Screener,
    /// The alert banner: every window paints it, wherever the user is looking.
    pub(super) alert_banner: SharedAlertBanner,
    /// The shared quotes the tab strip reads its prices from.
    pub(super) quote_book: WatchlistQuoteBook,
}

/// One window: the tab strip, then the tab showing.
fn show_window(
    ui: &mut egui::Ui,
    env: &WindowEnv,
    window_id: WindowId,
    chart_info: Option<crate::pine_studio::ChartInfo>,
) {
    let ctx = ui.ctx().clone();
    crate::graphics::observe_frame(&ctx);
    let exits = crate::build_info::WINDOW_CLOSE_EXITS && !env.tabs.is_page_window(window_id);
    if ui.input(|input| input.viewport().close_requested()) {
        // Let the coordinator flush the whole desktop and ask about edited scripts
        // while every tab is still alive. Never let the OS destroy a strip first.
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        env.updates
            .desktop
            .note_viewport_focus(ctx.viewport_id(), false);
        env.updates.close_review_in(ctx.viewport_id());
        env.tabs.windows().request_close_window(window_id, exits);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        return;
    }
    let Some(window) = env.tabs.windows().window(window_id) else {
        return;
    };
    crate::ui::window::chrome::paint_rounded_corners(&ctx);
    native_bridge::center_traffic_lights(tab_bar::HEIGHT);
    native_bridge::round_window_corners();
    let focused = ui.input(|input| {
        input.viewport().focused == Some(true) && input.viewport().minimized != Some(true)
    });
    env.updates
        .desktop
        .note_viewport_focus(ctx.viewport_id(), focused);
    if focused {
        env.tabs.windows().note_focused(window_id);
    }
    env.doji.take_up_dock();
    // The floating card belongs to the window of the app that was in front last, and stays in it
    // while another program has the focus: it is not drawn by every window, but not by a window
    // only while that window is focused either.
    let doji_open = if env.tabs.windows().focused_window() == Some(window_id) {
        let chart_tab = env.tabs.content(window.active).is_some_and(|content| {
            content
                .lock()
                .is_ok_and(|content| matches!(&*content, TabContent::Chart(_)))
        });
        let doji = env.doji.show(&ctx, chart_tab);
        if doji.open_settings
            && let Ok(mut pending) = env.app_actions.lock()
        {
            pending.push(AppAction::OpenAiSettings);
        }
        doji.open
    } else {
        false
    };
    if focused {
        // A tab change reaches the root's frame, which publishes the Edit menu's state.
        if env.tabs.note_focused_tab(window.active) {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    // A tab being dragged is driven from the window that received the press.
    env.tabs.windows().drive_drag(&ctx, window_id);
    let host_drag = env.tabs.windows().drag_view(window_id);
    let drag = tab_bar::DragView {
        dragging: host_drag.dragging,
        incoming: host_drag.incoming.and_then(|(tab, slot, left)| {
            Some(tab_bar::Incoming {
                tab: env.tabs.view(tab)?,
                slot,
                left,
            })
        }),
    };
    let views: Vec<TabView> = window
        .tabs
        .iter()
        .filter_map(|id| env.tabs.view(*id))
        .collect();
    let others: Vec<WindowChoice> = env
        .tabs
        .windows()
        .snapshot()
        .into_iter()
        .filter(|(other, _)| other.id != window_id)
        .filter_map(|(other, _)| {
            Some(WindowChoice {
                id: other.id,
                title: env.tabs.view(other.active)?.title,
            })
        })
        .collect();
    let update = env.updates.view_for(&ctx);
    // Shown in every window, focused or not: the charts are often only looked at.
    let mark = crate::paths::PERSONAL.then(|| UpdateView {
        phase: env.updates.desktop.mark().unwrap_or(Phase::UpToDate),
        checking: false,
        checked_ago: None,
    });
    let output = tab_bar::panel()
        .show(ui, |ui| {
            TabBar {
                window: window_id,
                tabs: &views,
                active: window.active,
                can_reopen: env.tabs.can_reopen(),
                drag,
                other_windows: &others,
                quotes: &env.quote_book,
                style: env.tabs.titles().style(),
                update: Some(mark.as_ref().unwrap_or(&update)),
                version: crate::paths::PERSONAL.then_some(crate::service::update::desktop::VERSION),
                exits,
            }
            .show(ui)
        })
        .inner;
    let (outer, inner, state) = ui.input(|input| {
        let viewport = input.viewport();
        let state = if viewport.minimized == Some(true) {
            WindowState::Minimized
        } else if viewport.fullscreen == Some(true) {
            WindowState::Fullscreen
        } else if viewport.maximized == Some(true) {
            WindowState::Maximized
        } else {
            WindowState::Normal
        };
        (viewport.outer_rect, viewport.inner_rect, state)
    });
    env.tabs.windows().publish_view(
        window_id,
        outer.map(|outer| native_bridge::launch_position(outer.min, ctx.native_pixels_per_point())),
        inner.map_or_else(|| ui.ctx().content_rect().size(), |inner| inner.size()),
        state,
    );
    env.tabs.windows().publish_geometry(
        window_id,
        outer,
        inner,
        output.strip,
        output.scroll,
        state,
    );

    let mut events = output.events;
    // Titles belong to the tabs and the style to the app, not to the window host.
    events.retain(|event| match event {
        tab_bar::TabBarEvent::SetCustomTitle { tab, title } => {
            env.tabs.set_custom_title(*tab, title.clone());
            false
        }
        tab_bar::TabBarEvent::SetLink { tab, color } => {
            env.tabs.set_link(*tab, *color);
            false
        }
        tab_bar::TabBarEvent::SetLinkToggles { color, toggles } => {
            // A failed write leaves the choice in force until the app quits.
            let _ = env.tabs.links().set_toggles(None, *color, *toggles);
            false
        }
        tab_bar::TabBarEvent::SetTitleStyle(style) => {
            // A failed write leaves the choice in force until the app quits.
            let _ = env.tabs.titles().set(None, *style);
            false
        }
        _ => true,
    });
    if events.contains(&tab_bar::TabBarEvent::UpdateClicked) {
        if crate::paths::PERSONAL {
            // A ready update restarts as the card's own button does; any other state shows the card.
            if !env.updates.desktop.arm() {
                env.updates.desktop.recall_notice();
            } else if let Ok(mut pending) = env.app_actions.lock() {
                pending.push(AppAction::Quit);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            } else {
                env.updates.desktop.disarm();
            }
        } else {
            env.updates.activate(&ctx);
        }
    }
    if events.contains(&tab_bar::TabBarEvent::VersionClicked)
        && let Ok(mut pending) = env.app_actions.lock()
    {
        pending.push(AppAction::OpenDesktopUpdates);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    update_sheet::show_review(&ctx, &env.updates, &update);
    if let Some(action) = env.alert_banner.show(&ctx, super::now_ms())
        && let Ok(mut pending) = env.app_actions.lock()
    {
        pending.push(match action {
            BannerAction::OpenChart(asset) => AppAction::OpenWatchlistInNewTab(
                WatchlistInstrument::new(asset.instrument, asset.name, asset.symbol),
            ),
            BannerAction::EditAlert(id) => AppAction::EditPriceAlert(id),
            BannerAction::FromCard { event_id, snooze } => {
                AppAction::AlertFromCard { event_id, snooze }
            }
        });
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    // The window in front last keeps the card while another program has the focus: the charts are
    // often only looked at, and nobody would see it otherwise.
    if crate::paths::PERSONAL && env.tabs.windows().focused_window() == Some(window_id) {
        show_desktop_update(&ctx, env);
    }
    if focused {
        // First, so what the app has to say (a restart, a failed save, a question from a client)
        // is drawn above it.
        if env.setup.show(&ctx) == Some(Outcome::ImportTradingView)
            && let Ok(mut pending) = env.app_actions.lock()
        {
            pending.push(AppAction::ChooseTradingViewImport);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        show_restart_prompt(&ctx, env, &update);
        show_session_save_error(&ctx, env);
        env.mcp_questions.show(&ctx, doji_open);
        if !shortcut::is_mac()
            && ui.input(|input| {
                input.events.iter().any(|event| {
                    matches!(event, egui::Event::Key { pressed: true, modifiers, .. } if modifiers.ctrl)
                })
            })
        {
            let pine = env.tabs.content(window.active).is_some_and(|content| {
                content
                    .lock()
                    .is_ok_and(|content| matches!(&*content, TabContent::Pine(_)))
            });
            if let Some(command) = shortcut::desktop::take(ui, &window, pine) {
                use shortcut::desktop::Command;
                use tab_bar::TabBarEvent;
                match command {
                    Command::Select(tab) => events.push(TabBarEvent::Select(tab)),
                    Command::Cycle(forward) => {
                        env.tabs.windows().cycle_window(window_id, forward);
                    }
                    Command::NewWindow => events.push(TabBarEvent::NewWindow),
                    Command::Duplicate => events.push(TabBarEvent::Duplicate(window.active)),
                    Command::Reopen => events.push(TabBarEvent::ReopenChart),
                    Command::Exit => events.push(TabBarEvent::Exit),
                }
            }
        }
        let modal = ctx.memory(|memory| memory.top_modal_layer().is_some());
        if !modal
            && ui.input_mut(|input| shortcut::OPEN_SCREENER.consume_once(input))
            && let Ok(mut pending) = env.app_actions.lock()
        {
            pending.push(AppAction::Screener(
                crate::workspace::screener::Request::Toggle { keys: true },
            ));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        let mut toggle_doji = false;
        let cycle = ui.input_mut(|input| {
            // macOS reaches these two through File ▸ New Tab / Close Tab.
            if !shortcut::is_mac() && shortcut::NEW_TAB.consume(input) {
                events.push(tab_bar::TabBarEvent::New);
            }
            if !shortcut::is_mac() && shortcut::CLOSE_TAB.consume(input) {
                events.push(tab_bar::TabBarEvent::Close(window.active));
            }
            if crate::build_info::WINDOW_CLOSE_EXITS && shortcut::EXIT_DESKTOP.consume(input) {
                events.push(tab_bar::TabBarEvent::Exit);
            }
            // And Settings through the app menu's Settings…
            if !shortcut::is_mac() && shortcut::OPEN_SETTINGS.consume(input) {
                events.push(tab_bar::TabBarEvent::OpenSettings);
            }
            // The assistant's window over whichever tab is in front; macOS has View ▸ Doji.
            if !shortcut::is_mac() && shortcut::TOGGLE_DOJI.consume(input) {
                toggle_doji = true;
            }
            if shortcut::NEXT_TAB.consume(input) {
                Some(true)
            } else if shortcut::PREVIOUS_TAB.consume(input) {
                Some(false)
            } else {
                None
            }
        });
        if let Some(forward) = cycle {
            env.tabs.windows().cycle_window(window_id, forward);
        }
        if toggle_doji {
            env.doji.toggle(env.tabs.content(window.active).as_deref());
        }
    }
    if !events.is_empty() {
        env.tabs.windows().apply(window_id, events);
        // New and Close are the app's to carry out.
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    let Some(window) = env.tabs.windows().window(window_id) else {
        return;
    };
    let Some(content) = env.tabs.content(window.active) else {
        return;
    };
    if let Some(view) = env.tabs.view(window.active) {
        set_window_title(&ctx, view.title);
    }
    // Beside the watchlist, below the tab bar: the assistant, when it is docked as a sidebar.
    let sidebar = env.doji.show_sidebar(ui);
    if sidebar.open_settings
        && let Ok(mut pending) = env.app_actions.lock()
    {
        pending.push(AppAction::OpenAiSettings);
    }
    let own_screener = content
        .lock()
        .is_ok_and(|content| matches!(&*content, TabContent::Screener(_)));
    let around = if own_screener {
        env.tabs.note_screener_window(window_id, &env.screener);
        env.tabs.around_screener(window_id, &env.screener)
    } else {
        Default::default()
    };
    ui.push_id(window.active, |ui| {
        show_tab(ui, env, window.active, &content, chart_info, &around);
    });
}

/// Asks whether to quit although something was not saved.
pub(super) fn show_exit_question(
    ctx: &egui::Context,
    question: &ExitQuestion,
) -> Option<kit::ConfirmOutcome> {
    let (title, message) = question.words();
    kit::alert(
        ctx,
        egui::Id::unique("session-exit-failed"),
        &kit::Alert {
            icon: Icon::Triangle,
            tint: kit::ORANGE,
            title: &title,
            message: &message,
            accept: tr!("Exit without saving"),
            dismiss: tr!("Cancel"),
            cautious: true,
        },
    )
}

/// Says the open tabs could not be saved, with the raw error to copy into a bug report. Only the
/// focused window asks; any dismissal hides it until a different failure comes. Saving goes on.
fn show_session_save_error(ctx: &egui::Context, env: &WindowEnv) {
    let error = &env.session_save_error;
    if let Some(question) = error.exit_pending() {
        let answer = show_exit_question(ctx, &question);
        match answer {
            Some(kit::ConfirmOutcome::Confirmed) => {
                error.dismiss();
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
            }
            Some(kit::ConfirmOutcome::Cancelled) => {
                error.dismiss();
                if let Ok(mut pending) = env.app_actions.lock() {
                    pending.push(AppAction::QuitDecided { proceed: false });
                }
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            None => {}
        }
        return;
    }
    let Some(message) = error.visible_message() else {
        return;
    };
    let spec = kit::Notice {
        icon: Icon::Triangle,
        tint: kit::ORANGE,
        title: tr!("Couldn\u{2019}t Save Open Tabs"),
        message: tr!(
            "Local Charts couldn\u{2019}t save which tabs are open, so they may not reopen after a restart. It keeps trying in the background."
        ),
    };
    let dismissed = kit::notice_with(ctx, egui::Id::unique("session-save-error"), &spec, |ui| {
        ui.add_space(10.0);
        ui.add(
            egui::Label::new(kit::text(
                &message,
                kit::size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap()
            .selectable(true),
        );
    });
    if dismissed {
        error.dismiss();
    }
}

/// The card about an update to this build, and what its buttons ask for.
fn show_desktop_update(ctx: &egui::Context, env: &WindowEnv) {
    use crate::ui::settings::desktop_preferences::{self, UpdateAction};
    if let Some(action) = desktop_preferences::prompt(ctx, &env.updates.desktop) {
        if let Ok(mut pending) = env.app_actions.lock() {
            pending.push(match action {
                UpdateAction::Review => AppAction::OpenDesktopUpdates,
                UpdateAction::Restart => AppAction::Quit,
            });
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        } else {
            env.updates.desktop.disarm();
        }
    }
}

/// Asks to restart once an update is installed and ready. Only the focused window asks, so one
/// question shows however many windows are open; "Later" leaves the tab bar's Restart mark.
fn show_restart_prompt(ctx: &egui::Context, env: &WindowEnv, update: &UpdateView) {
    if crate::paths::PERSONAL {
        return;
    }
    let Phase::Ready { version } = &update.phase else {
        return;
    };
    if !env.updates.restart_prompt_pending() {
        return;
    }
    let message = tr!(
        "Local Charts {version} is ready. Local Charts will close and reopen.",
        version = version
    );
    let outcome = kit::alert(
        ctx,
        egui::Id::unique("update-restart-prompt"),
        &kit::Alert {
            icon: Icon::Cycle,
            tint: kit::ORANGE,
            title: tr!("Restart to finish updating?"),
            message: &message,
            accept: tr!("Restart Now"),
            dismiss: tr!("Later"),
            cautious: false,
        },
    );
    match outcome {
        // A failed swap turns the tab bar's mark red with the reason; nothing quits.
        Some(kit::ConfirmOutcome::Confirmed) if env.updates.restart().is_ok() => {
            // Through the same question as ⌘Q: edited scripts are asked about before the app goes.
            if let Ok(mut pending) = env.app_actions.lock() {
                pending.push(AppAction::Quit);
            }
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        Some(kit::ConfirmOutcome::Confirmed) => {}
        Some(kit::ConfirmOutcome::Cancelled) => env.updates.dismiss_restart_prompt(),
        None => {}
    }
}

impl LocalChartsApp {
    pub(super) fn sync_viewports(&self, ctx: &egui::Context) {
        // What a script alert would watch: the focused chart's market.
        let chart_info = self
            .focused_pine_target()
            .map(|target| crate::pine_studio::ChartInfo {
                on: target.on,
                construction: target.construction,
                title: target
                    .instrument
                    .source
                    .display_symbol(&target.instrument.symbol),
                source_name: target
                    .instrument
                    .source
                    .name_beside(&target.instrument.symbol)
                    .to_owned(),
                timeframe: target.timeframe.interval().to_owned(),
                symbol_key: target.symbol_key,
                instances: target.instances,
            });
        let env = WindowEnv {
            tabs: self.tabs.shared().clone(),
            portfolio_host: Arc::clone(&self.portfolio),
            card_env: self.card_env.clone(),
            paper_host: Arc::clone(&self.paper),
            trading_hub: Arc::clone(&self.trading_hub),
            alert_host: Arc::clone(self.alerts.host()),
            alert_scripts: self.pine_host.clone(),
            alert_fx: self.alerts.fx_shared().clone(),
            app_actions: Arc::clone(&self.actions),
            session_save_error: self.session.error().clone(),
            updates: self.updates.clone(),
            setup: self.setup.clone(),
            snapshots: self.snapshots.clone(),
            liquidations: self.liquidations.clone(),
            fundamentals: self.fundamentals.clone(),
            calendar: self.calendar.clone(),
            account: self.account.clone(),
            news: self.news.clone(),
            quote_access: crate::service::watchlist_quotes::QuoteAccess {
                book: self.quote_book.clone(),
                coordinator: self.quote_coordinator.clone(),
            },
            taker_flow: self.taker_flow.clone(),
            depth: self.depth.clone(),
            mcp_questions: self.mcp.questions().clone(),
            doji: self.mcp.doji().clone(),
            screener: self.screener.clone(),
            alert_banner: self.alerts.banner().clone(),
            quote_book: self.quote_book.clone(),
        };
        let windows = self.tabs.windows().snapshot();
        let mut live_viewports: std::collections::HashSet<egui::ViewportId> = windows
            .iter()
            .map(|(window, _)| TabWindowHost::viewport_id(window.id))
            .chain([egui::ViewportId::ROOT])
            .collect();
        if self.mcp.doji().wants_window() {
            live_viewports.insert(doji_viewport_id());
        }
        if self.settings_host.lock().is_ok_and(|host| host.is_open()) {
            live_viewports.insert(settings_viewport_id());
        }
        if self.alerts.window_is_open() {
            live_viewports.insert(crate::app::alert::alerts_viewport_id());
        }
        if self.alerts.script_editor_is_open() {
            live_viewports.insert(crate::app::alert::script_editor_viewport_id());
        }
        if self.financials.is_open() {
            live_viewports.insert(crate::app::financials::viewport_id());
        }
        self.updates
            .desktop
            .retain_focused_viewports(|id| live_viewports.contains(&id));
        crate::host::publish_live_viewports(ctx, live_viewports);
        for (window, placement) in windows {
            let (title, tab_min) = env
                .tabs
                .content(window.active)
                .and_then(|content| {
                    let content = content.lock().ok()?;
                    let min = match &*content {
                        TabContent::Pine(_) => Some([620.0, symbol_picker::MIN_HOST_SIZE[1]]),
                        TabContent::Screener(_) => Some([480.0, 480.0]),
                        TabContent::News(_) => Some([360.0, 360.0]),
                        _ => None,
                    };
                    Some((content.title(), min))
                })
                .unwrap_or_default();
            // The Pine Studio shrinks to what its panes' minimums allow, and no further than
            // its market picker fits; the screener as far as its narrow layout goes.
            let min = tab_min.unwrap_or([960.0, 620.0]);
            let builder = crate::ui::window::chrome::apply(
                placement.apply(
                    egui::ViewportBuilder::default()
                        .with_title(title)
                        .with_min_inner_size(min),
                ),
            );
            let env = env.clone();
            let chart_info = chart_info.clone();
            let window_id = window.id;
            ctx.show_viewport_deferred(
                TabWindowHost::viewport_id(window_id),
                builder,
                move |ui, _class| {
                    show_window(ui, &env, window_id, chart_info.clone());
                    // Over everything the window drew.
                    crate::ui::window::chrome::handle_resize_edges(ui.ctx());
                },
            );
        }
        // AppKit must let the app save layouts and ask about unsaved scripts before ⌘Q.
        native_bridge::intercept_quit(self.tabs.intercept_quit());
    }

    /// The assistant's own window, while it is open and set to sit in one. Closing it with its
    /// title bar closes the assistant.
    pub(super) fn sync_doji_viewport(&self, ctx: &egui::Context) {
        let doji = self.mcp.doji().clone();
        if !doji.wants_window() {
            self.updates
                .desktop
                .note_viewport_focus(doji_viewport_id(), false);
            return;
        }
        let app_actions = Arc::clone(&self.actions);
        let updates = self.updates.clone();
        let builder = crate::ui::window::chrome::branded(
            egui::ViewportBuilder::default()
                .with_title(tr!("Doji"))
                .with_inner_size([420.0, 640.0])
                .with_min_inner_size(crate::ui::doji::MIN_WINDOW),
        );
        ctx.show_viewport_deferred(doji_viewport_id(), builder, move |ui, _class| {
            if ui.input(|input| input.viewport().close_requested()) {
                updates
                    .desktop
                    .note_viewport_focus(doji_viewport_id(), false);
                doji.close();
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                return;
            }
            let focused = ui.input(|input| {
                input.viewport().focused == Some(true) && input.viewport().minimized != Some(true)
            });
            updates
                .desktop
                .note_viewport_focus(doji_viewport_id(), focused);
            let shown = doji.show_window(ui);
            if shown.open_settings
                && let Ok(mut pending) = app_actions.lock()
            {
                pending.push(AppAction::OpenAiSettings);
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
        });
    }

    pub(super) fn sync_settings_viewport(&self, ctx: &egui::Context) {
        if !self
            .settings_host
            .lock()
            .map(|host| host.is_open())
            .unwrap_or(false)
        {
            self.updates
                .desktop
                .note_viewport_focus(settings_viewport_id(), false);
            return;
        }
        let host = Arc::clone(&self.settings_host);
        let mcp_host = Arc::clone(self.mcp.host());
        let alert_host = Arc::clone(self.alerts.host());
        let pine_host = Arc::clone(&self.pine_host);
        let store = Arc::clone(&self.store);
        let registration = self.alerts.registration().clone();
        let app_actions = Arc::clone(&self.actions);
        let updates = self.updates.clone();
        let sync = self.sync.clone();
        let link = self.link.clone();
        let mcp_questions = self.mcp.questions().clone();
        let doji = self.mcp.doji().clone();
        let trading_hub = Arc::clone(&self.trading_hub);
        let watchlist = Arc::clone(&self.watchlist);
        let portfolio = Arc::clone(&self.portfolio);
        let builder = crate::ui::window::chrome::branded(
            egui::ViewportBuilder::default()
                .with_title(tr!("Settings"))
                .with_inner_size(window::WINDOW_SIZE)
                .with_min_inner_size(window::MIN_SIZE),
        );
        let tabs = self.tabs.shared().clone();
        let quotes = self.quote_book.clone();
        ctx.show_viewport_deferred(settings_viewport_id(), builder, move |ui, _class| {
            // Never hold the Settings host or store while acquiring a chart.
            let preview = if host.lock().is_ok_and(|host| host.wants_chart_preview()) {
                settings_preview(&tabs, &quotes)
            } else {
                None
            };
            let closing = ui.input(|input| input.viewport().close_requested());
            // Read before the store is locked, and told of a switch after it is let go: the
            // assistant keeps its source in the store.
            let engine = doji.engine();
            // The same goes for the lists, whose owners keep their view in the store.
            let list_pages = ListPages {
                watchlists: lock(&watchlist)
                    .lists()
                    .iter()
                    .map(|list| (list.id, list.name.clone(), list.display.pages))
                    .collect(),
                positions: lock(&portfolio).position_pages(),
            };
            let mut paged = Vec::new();
            if let Ok(mut host) = host.lock() {
                let store = lock(&store);
                let (notifications, health, alerts) = {
                    let alert = lock(&alert_host);
                    (
                        alert.settings().clone(),
                        alert.health().clone(),
                        alert.snapshot().alerts.clone(),
                    )
                };
                let subscriptions = store.pine_subscriptions_cached();
                // How many price and script alerts post to an endpoint, for the delete
                // confirmation.
                let reference_count = |id| {
                    alerts
                        .iter()
                        .filter(|alert| alert.webhook_endpoint_ids.contains(&id))
                        .count()
                        + subscriptions
                            .iter()
                            .filter(|subscription| subscription.webhook_endpoint_ids.contains(&id))
                            .count()
                };
                let now = now_ms();
                // The MCP host is only read here (no store access), so holding the store
                // lock above cannot deadlock; its changes are queued and applied per frame.
                let mcp = {
                    let mcp = lock(&mcp_host);
                    (
                        mcp.status(),
                        mcp.settings().clone(),
                        mcp.clients(),
                        mcp.global_permissions(),
                        mcp.fresh_token().cloned(),
                        mcp.load_error().map(str::to_owned),
                        mcp.notice().map(str::to_owned),
                        mcp.can_reset(),
                        mcp.activity(),
                        mcp.activity_unreadable(),
                        mcp.tls_fingerprint().map(str::to_owned),
                    )
                };
                let mcp_input = McpSettingsInput {
                    status: &mcp.0,
                    settings: &mcp.1,
                    clients: &mcp.2,
                    global: &mcp.3,
                    fresh_token: mcp
                        .4
                        .as_ref()
                        .map(|fresh| (fresh.client_name.as_str(), fresh.token.as_str())),
                    load_error: mcp.5.as_deref(),
                    can_reset: mcp.7,
                    notice: mcp.6.as_deref(),
                    activity: &mcp.8,
                    activity_unreadable: mcp.9,
                    tls_fingerprint: mcp.10.as_deref(),
                    now_ms: now,
                    utc_offset_secs: crate::service::system::timezone::local_utc_offset_secs(now),
                };
                let ctx = ui.ctx().clone();
                let actions = host.show(
                    &ctx,
                    |state, forms, input, form_inputs| {
                        let mut page = || window::show(ui, state, forms, input, form_inputs);
                        if closing {
                            // Keeps what was typed and not saved yet.
                            crate::ui::kit::last_look(&ctx, page)
                        } else {
                            page()
                        }
                    },
                    &store,
                    &notifications,
                    &health,
                    mcp_input,
                    engine,
                    &updates,
                    &sync,
                    &link,
                    &trading_hub,
                    &list_pages,
                    preview.as_ref(),
                    now,
                    &reference_count,
                );
                // A question from an MCP client is answered where the user is looking.
                let focused = !closing
                    && ui.input(|input| {
                        input.viewport().focused == Some(true)
                            && input.viewport().minimized != Some(true)
                    });
                updates
                    .desktop
                    .note_viewport_focus(settings_viewport_id(), focused);
                if focused {
                    mcp_questions.show(ui.ctx(), false);
                }
                for action in actions {
                    match action {
                        SettingsHostAction::SetPages(list, pages) => paged.push((list, pages)),
                        SettingsHostAction::Mcp(action) => {
                            if let Ok(mut mcp) = mcp_host.lock() {
                                mcp.queue(action);
                            }
                            ui.ctx().request_repaint();
                        }
                        SettingsHostAction::UpdateNotifications(settings) => {
                            let _ = store.enqueue_alert_command(&AlertRuntimeCommand::new(
                                AlertRuntimeCommandPayload::UpdateSettings(settings),
                                now,
                            ));
                        }
                        SettingsHostAction::QuitForUpdate => {
                            // Through the same question as ⌘Q: edited scripts are asked
                            // about before the app goes.
                            if let Ok(mut pending) = app_actions.lock() {
                                pending.push(AppAction::Quit);
                            }
                            ui.ctx().request_repaint();
                        }
                        SettingsHostAction::OpenSetupAssistant => {
                            if let Ok(mut pending) = app_actions.lock() {
                                pending.push(AppAction::OpenSetupAssistant);
                            }
                            ui.ctx().request_repaint();
                        }
                        SettingsHostAction::Restart => {
                            if let Ok(mut pending) = app_actions.lock() {
                                pending.push(AppAction::Restart);
                            }
                            ui.ctx().request_repaint();
                        }
                        SettingsHostAction::ApplyGraphics(prefs) => {
                            if let Ok(mut pending) = app_actions.lock() {
                                pending.push(AppAction::ApplyGraphics(prefs));
                            }
                            // The surface is applied in the root's `logic`, which Settings'
                            // own repaint does not run.
                            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                        }
                        SettingsHostAction::OpenLoginItems => {
                            BackgroundAlertService::open_login_items();
                        }
                        SettingsHostAction::OpenNotificationSettings => {
                            crate::platform::open_notification_settings();
                        }
                        SettingsHostAction::RetryRegistration => {
                            registration.retry(now);
                        }
                        SettingsHostAction::EndpointDeleted(id) => {
                            // Alerts stop pointing at a webhook that no longer exists.
                            for alert in alerts
                                .iter()
                                .filter(|alert| alert.webhook_endpoint_ids.contains(&id))
                            {
                                let mut updated = alert.clone();
                                updated
                                    .webhook_endpoint_ids
                                    .retain(|endpoint| *endpoint != id);
                                let _ = store.enqueue_alert_command(&AlertRuntimeCommand::new(
                                    AlertRuntimeCommandPayload::Save {
                                        alert: Box::new(updated),
                                        baseline: None,
                                    },
                                    now,
                                ));
                            }
                            if subscriptions
                                .iter()
                                .any(|subscription| subscription.webhook_endpoint_ids.contains(&id))
                            {
                                for mut subscription in store.pine_subscriptions() {
                                    if subscription.webhook_endpoint_ids.contains(&id)
                                        && let Some(revision) =
                                            subscription.snapshot.as_ref().map(|s| s.revision)
                                    {
                                        subscription
                                            .webhook_endpoint_ids
                                            .retain(|endpoint| *endpoint != id);
                                        let _ = store.update_pine_alert(&subscription, revision);
                                    }
                                }
                                if let Ok(mut pine) = pine_host.lock() {
                                    pine.reload(&store);
                                }
                            }
                        }
                    }
                }
                if closing {
                    host.set_open(false);
                }
            }
            if closing {
                // The viewport id is reused when Settings opens again.
                updates
                    .desktop
                    .note_viewport_focus(settings_viewport_id(), false);
                updates.close_review_in(settings_viewport_id());
            }
            for (list, pages) in paged {
                match list {
                    PagedList::Watchlist(id) => {
                        // A list deleted meanwhile has nothing to change; a failed save is kept
                        // by the store, and the sidebar says it.
                        let _ = lock(&watchlist).set_pages(id, pages);
                    }
                    PagedList::Positions => lock(&portfolio).set_position_pages(pages),
                }
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
        });
    }

    /// Shows the Settings window: from the macOS menu, or the strip's button and Ctrl+, elsewhere.
    pub(super) fn open_settings(&self, ctx: &egui::Context) {
        self.open_settings_page(ctx, |host| host.set_open(true));
    }

    /// Opens the Setup Assistant over the window the person last worked in, which comes forward:
    /// from Settings ▸ About it would otherwise open behind the Settings window. The assistant is
    /// drawn in a tab window, so with none open (macOS keeps running after the last one closes)
    /// a new tab opens one for it.
    pub(super) fn open_setup_assistant(&mut self, ctx: &egui::Context) {
        self.setup.open(ctx);
        if self.tabs.windows().focused_window().is_none() {
            self.add_tab(None);
            ctx.request_repaint();
        }
        if let Some(window) = self.tabs.windows().focused_window() {
            raise_viewport(ctx, TabWindowHost::viewport_id(window));
        }
    }

    /// Opens Settings through `open` (which may pick a page). A window that is already open is
    /// raised, since it may be hidden behind the tab windows.
    pub(super) fn open_settings_page(
        &self,
        ctx: &egui::Context,
        open: impl FnOnce(&mut SettingsHost),
    ) {
        if let Ok(mut host) = self.settings_host.lock() {
            let was_open = host.is_open();
            open(&mut host);
            if was_open {
                raise_viewport(ctx, settings_viewport_id());
            }
        }
    }
}
