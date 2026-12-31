use super::AppAction;
use super::LocalChartsApp;
use super::now_ms;
use super::tabs::TabContent;
use crate::host::settings::SettingsHost;
use crate::host::tab::window::TabRequest;
use crate::host::tradingview::Start;

use crate::model::alert::{AlertRuntimeCommand, AlertRuntimeCommandPayload};
use crate::model::pine::command::NewScript;
use crate::model::tab::windows::WindowClose;

use crate::native_bridge::{self, NativeCommand};
use crate::pine_studio::ExitReason;
use crate::pine_studio::editor::EditAction;

use crate::ui::window::tab_bar;
use crate::workspace::AddOutcome;
use eframe::egui;
use std::sync::{Arc, Mutex};

/// An app-level key must reach the host from any viewport, including Settings.
/// Run after input capture, so recording a new binding cannot exit the app.
pub(super) struct RestartShortcut(pub(super) Arc<Mutex<Vec<AppAction>>>);

impl egui::Plugin for RestartShortcut {
    fn debug_name(&self) -> &'static str {
        "restart_shortcut"
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let restart = ui.input_mut(|input| {
            // AltGr can be reported as Ctrl+Alt when typing on Windows.
            !input
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Ime(_)))
                && crate::ui::shortcut::RESTART_APP.consume_once(input)
        });
        if restart
            && let Ok(mut queue) = self.0.lock()
            && !queue.contains(&AppAction::Restart)
        {
            queue.push(AppAction::Restart);
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

impl LocalChartsApp {
    pub(super) fn process_commands(&mut self, ctx: &egui::Context) {
        native_bridge::follow_language();
        native_bridge::set_edit_menu(
            self.with_focused_pine_studio(|pine| pine.edit_menu())
                .unwrap_or_default(),
        );
        native_bridge::set_new_script_enabled(
            self.with_focused_pine_studio(|pine| pine.can_create_script())
                .unwrap_or(false),
        );
        for command in native_bridge::take_commands() {
            match command {
                NativeCommand::NewScript => {
                    self.with_focused_pine_studio(|pine| pine.new_script());
                    ctx.request_repaint();
                }
                NativeCommand::EditCut
                | NativeCommand::EditCopy
                | NativeCommand::EditPaste
                | NativeCommand::GoToDefinition
                | NativeCommand::RenameSymbol => {
                    let action = match command {
                        NativeCommand::EditCut => EditAction::Cut,
                        NativeCommand::EditCopy => EditAction::Copy,
                        NativeCommand::EditPaste => EditAction::Paste,
                        NativeCommand::GoToDefinition => EditAction::GoToDefinition,
                        _ => EditAction::Rename,
                    };
                    self.with_focused_pine_studio(|pine| pine.edit_command(action));
                    ctx.request_repaint();
                }
                NativeCommand::NewTab => {
                    let window = self.tabs.windows().focused_window();
                    self.add_tab(window);
                }
                NativeCommand::CloseTab => {
                    if let Some(tab) = self.tabs.windows().focused_tab() {
                        self.tabs.request_close(ctx, tab);
                    }
                }
                NativeCommand::MoveTabToNewWindow => self.tabs.windows().detach_active(),
                NativeCommand::MergeAllWindows => self.tabs.windows().merge_all(),
                NativeCommand::SelectNextTab => {
                    self.tabs.windows().cycle(true);
                }
                NativeCommand::SelectPreviousTab => {
                    self.tabs.windows().cycle(false);
                }
                NativeCommand::OpenSettings => self.open_settings(ctx),
                NativeCommand::CheckForUpdates => {
                    self.open_settings_page(ctx, SettingsHost::open_about);
                    self.updates.check_now(ctx);
                }
                NativeCommand::OpenPineStudio => self.open_pine(ctx),
                NativeCommand::OpenPortfolio => self.open_portfolio(ctx),
                NativeCommand::ToggleDoji => {
                    let front = self.tabs.content(self.tabs.focused_tab());
                    self.mcp.doji().toggle(front.as_deref());
                    ctx.request_repaint();
                }
                NativeCommand::ImportTradingView => self.import_tradingview(Start::Welcome, ctx),
                NativeCommand::OpenSetupAssistant => self.open_setup_assistant(ctx),
                NativeCommand::OpenDocs => {
                    ctx.open_url(egui::OpenUrl::new_tab(tab_bar::DOCS_URL));
                }
                NativeCommand::OpenGitHub => {
                    ctx.open_url(egui::OpenUrl::new_tab(tab_bar::GITHUB_URL));
                }
                NativeCommand::OpenCoffee => {
                    ctx.open_url(egui::OpenUrl::new_tab(tab_bar::COFFEE_URL));
                }
                NativeCommand::Quit => self.request_quit(ctx),
                NativeCommand::SaveCurrentLayout => {
                    let focused = self.tabs.focused_tab();
                    // File ▸ Save (⌘S) belongs to the focused tab: a chart saves its layout,
                    // the Pine Studio saves the script open in its editor.
                    for tab in self.tabs.slots() {
                        let Ok(mut content) = tab.content.lock() else {
                            continue;
                        };
                        match &mut *content {
                            TabContent::Chart(workspace)
                                if workspace.id() == focused && workspace.screener_has_keys() =>
                            {
                                self.screener.save_screen();
                                ctx.request_repaint();
                                break;
                            }
                            TabContent::Screener(tab) if tab.id() == focused => {
                                tab.screener().save_screen();
                                ctx.request_repaint();
                                break;
                            }
                            TabContent::Chart(workspace) if workspace.id() == focused => {
                                workspace.save_layout(ctx);
                                break;
                            }
                            TabContent::Pine(pine) if pine.id() == focused => {
                                pine.request_save();
                                ctx.request_repaint();
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        let actions = self
            .actions
            .lock()
            .map(|mut actions| std::mem::take(&mut *actions))
            .unwrap_or_default();
        for action in actions {
            match action {
                AppAction::Quit => self.request_quit(ctx),
                AppAction::Restart => {
                    self.reopen_on_exit = true;
                    self.request_quit(ctx);
                }
                AppAction::QuitDecided { proceed } => {
                    if proceed {
                        // The next script window with edits asks in turn; none left, and it quits.
                        self.request_quit(ctx);
                    } else {
                        self.call_off_quit();
                    }
                }
                AppAction::OpenPortfolio => self.open_portfolio(ctx),
                AppAction::OpenAccount(page) => self.open_account(page, ctx),
                AppAction::OpenNews { window } => self.tabs.open_news(window, ctx),
                AppAction::ToggleNewsDock { tab } => {
                    self.tabs.toggle_news_dock(tab, &self.news, ctx);
                }
                AppAction::DockNews { page, chart } => {
                    self.tabs.dock_news(page, chart, ctx);
                }
                AppAction::OpenNewsTab { chart } => {
                    self.tabs.open_news_tab(chart, ctx);
                }
                AppAction::ReadNews(target) => self.tabs.read_news(target, ctx),
                AppAction::OpenFinnhubSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_finnhub);
                }
                AppAction::OpenPine => self.open_pine(ctx),
                AppAction::Panel { tab, request } => self.panel_request(tab, request, ctx),
                AppAction::Screener(request) => self.screener_request(request, ctx),
                AppAction::NewEditor { window } => {
                    self.create_editor_tab(Some(crate::pine_studio::Document::Library), window)
                }
                AppAction::FocusEditor(id) => {
                    self.tabs.show(ctx, id);
                }
                AppAction::ScriptsImported => self.sync.note_scripts_changed(),
                AppAction::ChooseTradingViewImport => self.import_tradingview(Start::Choose, ctx),
                AppAction::OpenSetupAssistant => self.open_setup_assistant(ctx),
                AppAction::OpenSettings => self.open_settings(ctx),
                AppAction::OpenPineSource(target) => self.open_pine_source(ctx, &target),
                AppAction::OpenAlpacaSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_alpaca);
                }
                AppAction::OpenStockSettings(source) => {
                    self.open_settings_page(ctx, |host| host.open_stock_feed(source));
                }
                AppAction::OpenDesktopUpdates => {
                    self.open_settings_page(ctx, SettingsHost::open_about)
                }
                AppAction::OpenSecSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_sec_edgar);
                }
                AppAction::OpenOandaSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_oanda);
                }
                AppAction::OpenBitpandaSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_bitpanda);
                }
                AppAction::OpenTwelveDataSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_twelvedata);
                }
                AppAction::OpenTiingoSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_tiingo);
                }
                AppAction::OpenBrokerSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_brokers);
                }
                AppAction::OpenAiSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_ai);
                }
                AppAction::ApplyGraphics(prefs) => {
                    self.graphics_prefs = prefs;
                    ctx.request_repaint();
                }
                AppAction::OpenSyncSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_sync);
                }
                AppAction::OpenShortcutSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_shortcuts);
                }
                AppAction::OpenSnapshotSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_snapshots);
                }
                AppAction::OpenEditorThemeSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_editor_themes);
                }
                AppAction::OpenAlerts => self.alerts.open_window(ctx),
                AppAction::ShowAlertCenter(target) => self.alerts.show_center(ctx, target),
                AppAction::OpenFinancials(instrument, place) => {
                    self.financials.open(ctx, instrument, place);
                }
                AppAction::SavePriceAlert { alert, baseline } => {
                    if let Ok(store) = self.store.lock() {
                        if let Err(error) =
                            self.alerts
                                .registration()
                                .commit(&store, alert, baseline, now_ms())
                        {
                            self.alerts.show_save_error(ctx, error);
                        }
                    }
                }
                AppAction::AlertFromCard { event_id, snooze } => {
                    let now = now_ms();
                    let command = AlertRuntimeCommand::new(
                        AlertRuntimeCommandPayload::FromCard {
                            event_id,
                            snooze_until_ms: snooze.then(|| now.saturating_add(15 * 60_000)),
                        },
                        now,
                    );
                    if let Err(error) = local_charts_market_core::lock::lock(&self.store)
                        .enqueue_alert_command(&command)
                    {
                        self.alerts.show_save_error(ctx, error);
                    }
                }
                AppAction::SetAlertState { id, state } => {
                    if let Ok(store) = self.store.lock() {
                        if let Err(error) = store.enqueue_alert_command(&AlertRuntimeCommand::new(
                            AlertRuntimeCommandPayload::SetState {
                                id,
                                state,
                                baseline: None,
                            },
                            now_ms(),
                        )) {
                            self.alerts.show_save_error(ctx, error);
                        }
                    }
                }
                AppAction::MoveAlert { alert, baseline } => {
                    if let Ok(store) = self.store.lock() {
                        if let Err(error) = store.enqueue_alert_command(&AlertRuntimeCommand::new(
                            AlertRuntimeCommandPayload::Save { alert, baseline },
                            now_ms(),
                        )) {
                            self.alerts.show_save_error(ctx, error);
                        }
                    }
                }
                AppAction::DeleteAlert(original) => {
                    if let Ok(store) = self.store.lock() {
                        if let Err(error) = store.enqueue_alert_delete(original, now_ms()) {
                            self.alerts.show_save_error(ctx, error);
                        }
                    }
                }
                AppAction::OpenWebhookSettings => {
                    self.open_settings_page(ctx, SettingsHost::open_webhooks);
                }
                AppAction::EditPriceAlert(id) => self.alerts.edit(ctx, id),
                AppAction::OpenWatchlistInNewTab(item) => self.add_watchlist_tab(item, ctx),
                AppAction::WatchlistOpen {
                    panel_tab,
                    source_tab,
                    item,
                    how,
                } => self.open_from_detached_watchlist(panel_tab, source_tab, item, how, ctx),
                AppAction::CreateWatchlistAlert {
                    panel_tab,
                    source_tab,
                    item,
                } => {
                    if let Some(tab) = super::side_panel::chart_tab_for_dock(
                        self.tabs.shared(),
                        panel_tab,
                        source_tab,
                    ) && let Some(content) = self.tabs.content(tab)
                        && let Ok(mut guard) = content.lock()
                        && let TabContent::Chart(ws) = &mut *guard
                    {
                        if !ws.has_alert_draft() {
                            ws.request_price_alert(&item);
                        }
                        drop(guard);
                        self.tabs.show(ctx, tab);
                        self.tabs.repaint_windows(ctx);
                    } else {
                        self.alerts.open_window(ctx);
                    }
                }
                AppAction::AddPineScript {
                    update,
                    script_id,
                    name,
                    source,
                } => {
                    let mut waiting = None;
                    if let Some((tab, _)) = self.tabs.pine_target()
                        && let Some(content) = self.tabs.content(tab)
                        && let Ok(mut content) = content.lock()
                        && let TabContent::Chart(workspace) = &mut *content
                    {
                        let script = NewScript::new(script_id, &name, &source);
                        let outcome = if update {
                            workspace.apply_editor_script(script)
                        } else {
                            workspace.add_script_on_focused(script)
                        };
                        waiting = matches!(outcome, AddOutcome::AwaitingInputs(_)).then_some(tab);
                    }
                    // A script that asks for clicks has to be seen to be answered.
                    if let Some(tab) = waiting {
                        self.tabs.show(ctx, tab);
                    }
                }
                AppAction::OpenPineAlertChart {
                    symbol_key,
                    timeframe,
                } => self.open_alert_chart(&symbol_key, &timeframe, ctx),
                AppAction::SavePineAlert(subscription) => {
                    let result = local_charts_market_core::lock::lock(&self.store)
                        .insert_pine_alert(&subscription);
                    if let Err(error) = result {
                        self.alerts.show_save_error(ctx, error);
                    } else {
                        self.alerts.registration().enable_monitoring(
                            &local_charts_market_core::lock::lock(&self.store),
                            now_ms(),
                        );
                    }
                }
            }
        }
        let side_panels = self
            .side_panels
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default();
        for action in side_panels {
            self.tabs.handle_side_panel_action(ctx, action);
        }
        let mut requests = self.tabs.windows().take_requests().into_iter().peekable();
        while let Some(request) = requests.next() {
            match request {
                TabRequest::New(window) => {
                    self.add_tab(Some(window));
                }
                TabRequest::NewWindow(window) => self.new_window(window, ctx),
                TabRequest::Duplicate(window, tab) => {
                    if let Some(saved) = self.tabs.duplicate_chart(tab) {
                        self.restore_chart_tab(window, saved, ctx);
                    }
                }
                TabRequest::ReopenChart(window) => {
                    // A close and its undo may have reached the root in the same frame.
                    self.tabs.drop_closed(ctx);
                    if let Some(saved) = self.tabs.reopen_chart() {
                        self.restore_chart_tab(window, saved, ctx);
                    }
                }
                TabRequest::Close(tab) => {
                    // Close Others and Close to the Right enqueue one request per tab.
                    let mut tabs = vec![tab];
                    while let Some(TabRequest::Close(tab)) = requests.peek() {
                        tabs.push(*tab);
                        requests.next();
                    }
                    self.tabs.request_close_tabs(ctx, &tabs);
                }
                TabRequest::OpenSettings(window) => {
                    self.open_settings_in(ctx, Some(window), |host| host.set_open(true));
                }
                TabRequest::Exit => self.request_quit(ctx),
                TabRequest::CloseWindow(window) => match self.tabs.windows().close_window(window) {
                    WindowClose::Quit => self.request_quit(ctx),
                    WindowClose::CloseTabs => {
                        self.tabs
                            .request_close_tabs(ctx, &self.tabs.windows().tabs_of(window));
                    }
                },
            }
        }
        self.tabs.drop_closed(ctx);
    }

    pub(super) fn request_quit(&mut self, ctx: &egui::Context) {
        let asking =
            self.tabs
                .slots()
                .iter()
                .find_map(|tab| match &mut *tab.content.lock().ok()? {
                    TabContent::Pine(pine) => pine.begin_exit(ExitReason::Quit).then(|| pine.id()),
                    _ => None,
                });
        match asking {
            Some(id) => self.tabs.show(ctx, id),
            None => match self.flush_desktop() {
                Ok(()) => {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                }
                Err(question) => {
                    self.session.error().confirm_exit(question);
                    self.tabs.repaint_windows(ctx);
                }
            },
        }
    }

    /// Cancel or a failed save: the quit stays off and no window keeps asking.
    pub(super) fn call_off_quit(&mut self) {
        // A restart was waiting on this quit; the app keeps running, so it must not start again
        // when it exits some other time.
        self.updates.disarm_relaunch();
        self.reopen_on_exit = false;
        for tab in self.tabs.slots() {
            if let Ok(mut content) = tab.content.lock()
                && let TabContent::Pine(pine) = &mut *content
            {
                pine.cancel_exit();
            }
        }
    }
}
