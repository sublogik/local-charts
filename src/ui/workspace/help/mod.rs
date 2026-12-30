//! The desktop help sheet. All topics are bundled and searchable offline.
//! Settings, symbol search and the screener remain the only places that change data.
mod guide;
mod navigation;
#[cfg(test)]
mod tests;
mod topics;
use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::{kit, theme};
use eframe::egui::{self, Align, Id, Key, Label, Layout, Ui, vec2};
use local_charts_market_core::DataSource;
use topics::Topic;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Settings(DataSource),
    SecSettings,
    DeviceSync,
    Screener,
    Symbol(Option<DataSource>),
    ChartSettings,
    Calendar,
    Shortcuts,
    Templates,
    AskForPosts,
}

#[derive(Default)]
pub struct Help {
    #[cfg(windows)]
    meter: crate::service::system::resources::Meter,
    open: bool,
    focus: bool,
    query: String,
    chosen: Topic,
    copied: Option<std::time::Instant>,
    diag_duration_secs: u64,
    diag_notice: Option<(String, std::time::Instant)>,
    diag_save: Option<crate::service::work_queue::Pending<Result<bool, String>>>,
    reveal: bool,
    reading: bool,
    reset_scroll: bool,
}

impl Help {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        #[cfg(windows)]
        if !self.open {
            self.meter = Default::default();
        }
        self.open = true;
        self.focus = true;
        self.reveal = true;
        self.reading = false;
        self.reset_scroll = true;
    }

    /// Deep links and related articles must work even if the previous search
    /// has no match for the destination.
    fn visit(&mut self, topic: Topic) {
        self.query.clear();
        self.chosen = topic;
        self.reveal = true;
        self.reading = true;
        self.reset_scroll = true;
    }

    pub fn for_provider(&mut self, source: DataSource) {
        self.open();
        self.visit(Topic::provider(source));
    }

    pub fn privacy(&mut self) {
        self.open();
        self.visit(Topic::Privacy);
    }

    pub fn show(&mut self, ctx: &egui::Context, current: Option<DataSource>) -> Option<Action> {
        if ctx.memory(|m| m.top_modal_layer().is_none())
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F1))
        {
            self.open();
        }
        if !self.open {
            return None;
        }
        let room = ctx.content_rect().size();
        let size = (room - vec2(32.0, 32.0)).clamp(vec2(260.0, 212.0), vec2(920.0, 672.0));
        let id = Id::unique("local-charts-help");
        let ((action, close), dismissed) = kit::sheet::show_dismissable(ctx, id, size.x, |ui| {
            let (bounds, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            self.layout(ui, bounds, current)
        });
        if close || dismissed || action.is_some() {
            self.open = false;
            self.query.clear();
        }
        action
    }
    fn article(&mut self, ui: &mut Ui, current: Option<DataSource>) -> Option<Action> {
        let (heading, text, goal, docs) = self.chosen.article(current);
        guide::title(ui, heading);
        if self.chosen == Topic::Diagnostics {
            ui.spacing_mut().item_spacing.y = 8.0;
            #[cfg(windows)]
            {
                if let Some(info) = self.meter.sample() {
                    usage(ui, info);
                }
                ui.ctx()
                    .request_repaint_after(crate::service::system::resources::INTERVAL);
            }
            self.diagnostics_recorder(ui);
            gateway_usage(ui);
            return None;
        }
        #[cfg(windows)]
        {
            self.meter = Default::default();
        }
        let mut action = None;
        if self.chosen == Topic::Schwab {
            action = guide::actions(ui, goal, None);
            ui.add_space(16.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                crate::ui::settings::equity_access::schwab_approval(ui);
                crate::ui::settings::equity_access::schwab_callback(ui, &mut self.copied);
            });
            ui.add_space(16.0);
        }
        if self.chosen == Topic::Ibkr {
            guide::gateway(ui, text);
        } else {
            for (i, para) in text.lines().enumerate() {
                if i != 0 {
                    ui.add_space(12.0);
                }
                guide::paragraph(ui, para);
            }
        }
        if let Some((caption, detail)) = self.chosen.related() {
            ui.add_space(20.0);
            ui.label(kit::text(
                caption,
                16.0,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.add_space(8.0);
            guide::paragraph(ui, detail);
        }
        if let Some(hint) = self.chosen.feed_controls() {
            ui.add_space(12.0);
            guide::paragraph(ui, hint);
        }
        if let Some(feed) = current
            && matches!(self.chosen, Topic::Feeds | Topic::Missing | Topic::Sessions)
        {
            ui.add_space(16.0);
            ui.horizontal_wrapped(|ui| {
                icons::inline(ui, Icon::ChartLine, 14.0, theme::text_secondary());
                ui.label(kit::text(
                    tr!("Active chart"),
                    13.0,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
                ui.label(kit::text(
                    feed.display_name(),
                    13.0,
                    kit::MEDIUM,
                    theme::text_primary(),
                ));
            });
        }
        match self.chosen {
            Topic::Schwab | Topic::Paste => {}
            Topic::Scan => {
                ui.add_space(16.);
                guide::paragraph(
                    ui,
                    tr!(
                        "Select Add filter or press Shift+F. Pick a field, set its interval and condition, then apply. Click a value to edit it directly. 500k, 300M and 1.5b work in either case."
                    ),
                );
                ui.add_space(12.);
                guide::paragraph(
                    ui,
                    tr!(
                        "Applied filters stay above the table. Click a name to open its settings. Choose Add another copy to use a different period. Performance compares 1W through 5Y."
                    ),
                );
                ui.add_space(12.);
                guide::paragraph(
                    ui,
                    tr!(
                        "Open MA distance to compare all 12 averages. Choose the SMAs used for Closest MA. Click the percentage or dollar column to rank by distance."
                    ),
                );
                ui.add_space(12.);
                guide::paragraph(
                    ui,
                    tr!(
                        "CSV opens local files without a broker request. Use Screener export for any columns with a Symbol heading, or Daily history for grouped price bars."
                    ),
                );
            }
            Topic::Shortcuts => {
                ui.add_space(16.0);
                action = guide::actions(ui, goal, None);
                guide::shortcuts(ui);
            }
            Topic::Privacy => {
                ui.add_space(12.);
                guide::paragraph(
                    ui,
                    tr!(
                        "New Windows profiles check GitHub every 30 minutes, download updates and install on exit. Change these options or back up local settings in Settings → About."
                    ),
                );
                ui.add_space(20.0);
                action = guide::actions(ui, Action::AskForPosts, None);
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                connections(ui);
            }
            Topic::Feeds => {
                ui.add_space(16.0);
                for &source in crate::model::screener::SOURCES {
                    let yahoo = source == DataSource::Yahoo;
                    let shortcut = if yahoo {
                        tr!("Search symbol")
                    } else {
                        tr!("Open Settings")
                    };
                    if kit::menu_row(
                        ui,
                        kit::MenuRow {
                            icon: Some(if yahoo { Icon::Magnifier } else { Icon::Gear }),
                            shortcut: Some(shortcut),
                            ..kit::MenuRow::new(source.display_name())
                        },
                    )
                    .clicked()
                    {
                        action = Some(if yahoo {
                            Action::Symbol(Some(source))
                        } else {
                            Action::Settings(source)
                        });
                    }
                }
            }
            _ => {
                ui.add_space(20.0);
                action = guide::actions(ui, goal, docs);
            }
        }
        self.related(ui);
        action
    }
}
fn gateway_usage(ui: &mut Ui) {
    let a = crate::service::ibkr::activity();
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(2));
    ui.separator();
    ui.label(kit::text(
        tr!("Gateway activity"),
        15.0,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
    ui.add(Label::new(kit::text(
        tr!("Local Charts only, since launch. Other apps share Gateway. These counts do not measure your account limits or charges."),
        13.0, kit::REGULAR, theme::text_secondary()
    )).wrap());
    let room = ui.available_width();
    let row = |ui: &mut Ui, label: &str, value: String| {
        ui.horizontal(|ui| {
            ui.allocate_ui(vec2((room - 86.0).max(72.0), 17.0), |ui| {
                ui.add(
                    Label::new(kit::text(
                        label,
                        13.0,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ))
                    .wrap(),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(kit::text(value, 13.0, kit::MEDIUM, theme::text_primary()).monospace());
            });
        });
    };
    ui.spacing_mut().item_spacing.y = 2.0;
    row(
        ui,
        tr!("Bar streams · active / opened"),
        format!("{} / {}", a.active_live, a.live),
    );
    row(
        ui,
        tr!("Quote streams · active / peak"),
        format!("{} / {}", a.active_quotes, a.peak_quotes),
    );
    for (label, count) in [
        (tr!("Stream reuses"), a.reused),
        (tr!("History requests"), a.pages),
        (tr!("Quote requests"), a.quotes),
        (tr!("Stock screener"), a.scans),
        (tr!("Symbol lookups"), a.searches),
        (tr!("Connections opened"), a.connections),
        (tr!("Requests held back"), a.backed_off),
    ] {
        row(ui, label, count.to_string());
    }
    if a.desktop {
        row(
            ui,
            tr!("IBKR Desktop history requests · last minute"),
            a.desktop_pages.to_string(),
        );
        if a.desktop_paused_seconds > 0 {
            row(
                ui,
                tr!("IBKR Desktop is asked again in"),
                tr!("{seconds} s", seconds = a.desktop_paused_seconds),
            );
        }
    }
    if let Some(code) = a.last_code {
        row(
            ui,
            tr!("Refusals · last code"),
            format!("{} · {code}", a.refused),
        );
    }
}

fn connections(ui: &mut Ui) {
    use crate::service::net::stock_activity;
    ui.horizontal_wrapped(|ui| {
        kit::open_button(
            ui,
            "TCPView",
            "https://learn.microsoft.com/en-us/sysinternals/downloads/tcpview",
        );
        if kit::sheet_button(ui, tr!("Source code"), false, true).clicked() {
            crate::platform::show_source();
        }
    });
    if !crate::paths::PERSONAL && !cfg!(test) {
        return;
    }
    let activity = stock_activity::read();
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            tr!("Connection attempts"),
            15.0,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        if kit::sheet_button(ui, tr!("Reset"), false, !activity.empty()).clicked() {
            stock_activity::reset();
        }
    });
    ui.add(egui::Label::new(kit::text(
        tr!("This session only. The list covers built-in network clients and may omit other connections. No URLs, symbols or keys are logged here."),
        13.0, kit::REGULAR, theme::text_secondary(),
    )).wrap());
    if activity.empty() {
        ui.label(tr!("No attempts recorded."));
    }
    ui.spacing_mut().item_spacing.y = 4.0;
    for label in activity
        .gateway()
        .then_some("IB Gateway / TWS")
        .into_iter()
        .chain(activity.hosts())
        .chain(activity.other().then(|| tr!("Other")))
    {
        ui.label(kit::text(label, 13.0, kit::MEDIUM, theme::text_primary()).monospace());
    }
}

impl Help {
    fn diagnostics_recorder(&mut self, ui: &mut Ui) {
        use crate::service::diagnostics;
        use crate::service::equity_access;
        use crate::service::keychain::api_keys;
        use crate::service::system::file_dialog;
        use crate::service::work_queue;
        use std::time::Duration;

        if self.diag_duration_secs == 0 {
            self.diag_duration_secs = 300;
        }
        if let Some(done) = self
            .diag_save
            .as_mut()
            .and_then(|p| p.poll_or(|| Err(tr!("Unavailable").to_owned())))
        {
            self.diag_save = None;
            match done {
                Ok(true) => {
                    self.diag_notice =
                        Some((tr!("Report saved.").to_owned(), std::time::Instant::now()));
                }
                Ok(false) => {}
                Err(err) => {
                    self.diag_notice = Some((err, std::time::Instant::now()));
                }
            }
        }
        let status = diagnostics::status();
        if status.active {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        ui.separator();
        ui.label(kit::text(
            tr!("Provider diagnostics"),
            15.0,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        ui.add(
            egui::Label::new(
                kit::text(
                    tr!("Record provider requests, status codes and errors for a short time to share in a GitHub issue. API keys, tokens, emails and local paths are removed automatically. Recording stops on its own when the timer ends."),
                    13.0,
                    kit::REGULAR,
                    theme::text_secondary(),
                ),
            )
            .wrap(),
        );
        ui.horizontal_wrapped(|ui| {
            let mut chosen = self.diag_duration_secs;
            kit::segmented(
                ui,
                ui.scope_id().with("diag-duration"),
                &[(120, "2m"), (300, "5m"), (600, "10m")],
                &mut chosen,
            );
            if chosen != self.diag_duration_secs && !status.active {
                self.diag_duration_secs = chosen;
            }
            if status.active {
                if kit::sheet_button(ui, tr!("Stop"), false, true).clicked() {
                    diagnostics::stop();
                }
                let mins = status.remaining_secs / 60;
                let secs = status.remaining_secs % 60;
                ui.label(kit::text(
                    format!(
                        "{} · {mins}:{secs:02} · {}",
                        tr!("Recording"),
                        status.events
                    ),
                    13.0,
                    kit::MEDIUM,
                    theme::text_primary(),
                ));
            } else {
                if kit::sheet_button(ui, tr!("Start recording"), false, true).clicked() {
                    diagnostics::start(self.diag_duration_secs);
                    self.diag_notice = None;
                }
                if status.events > 0 {
                    ui.label(kit::text(
                        format!("{}", status.events),
                        13.0,
                        kit::MEDIUM,
                        theme::text_secondary(),
                    ));
                }
            }
        });
        // Only an explicitly configured service has setup status. An available built-in
        // provider or a default Gateway address is no evidence of a working connection.
        let report_providers = || {
            [
                ("Schwab", equity_access::configured(DataSource::Schwab)),
                ("Massive", equity_access::configured(DataSource::Massive)),
                (
                    "Alpaca",
                    api_keys::key_stamp(DataSource::Alpaca).and_then(|s| s.configured),
                ),
                (
                    "SEC EDGAR",
                    Some(crate::service::fundamentals::contact_saved()),
                ),
            ]
        };
        ui.add(egui::Label::new(kit::text(
            tr!("The timer limits the event log. Reports also include provider setup, connection attempts since launch or reset, and Local Charts’ Gateway activity since launch."),
            12.5, kit::REGULAR, theme::text_secondary(),
        )).wrap());
        let has_report = status.events > 0 || !status.active;
        ui.horizontal_wrapped(|ui| {
            if kit::sheet_button(ui, tr!("Copy report"), false, has_report).clicked() {
                let md = diagnostics::format_markdown_report(
                    &report_providers(),
                    crate::service::ibkr::activity(),
                );
                ui.ctx().copy_text(md);
                self.diag_notice = Some((tr!("Copied.").to_owned(), std::time::Instant::now()));
            }
            if kit::sheet_button(ui, tr!("Save report…"), false, has_report).clicked()
                && self.diag_save.is_none()
            {
                let md = diagnostics::format_markdown_report(
                    &report_providers(),
                    crate::service::ibkr::activity(),
                );
                let title = tr!("Save report…");
                self.diag_save =
                    Some(work_queue::SNAPSHOTS.start(Some(ui.ctx().into()), move || {
                        match file_dialog::choose_save_path(title, "local-charts-diagnostics.md") {
                            Ok(Some(path)) => file_dialog::write_text(&path, &md).map(|()| true),
                            Ok(None) => Ok(false),
                            Err(e) => Err(e),
                        }
                    }));
            }
            if kit::sheet_button(ui, tr!("Clear"), false, status.events > 0 || status.active)
                .clicked()
            {
                diagnostics::clear();
                self.diag_notice = None;
            }
        });
        if let Some((text, at)) = &self.diag_notice {
            if at.elapsed() < Duration::from_secs(6) {
                ui.label(kit::text(text, 12.5, kit::MEDIUM, theme::text_secondary()));
            } else {
                self.diag_notice = None;
            }
        }
    }
}

#[cfg(windows)]
fn usage(ui: &mut Ui, info: crate::service::system::resources::Reading) {
    let percent = info
        .cpu
        .map_or_else(|| "—".to_owned(), |value| format!("{value:.2}%"));
    let values = [
        ("CPU", percent),
        ("RAM", format!("{} MiB", info.ram_mib)),
        (tr!("Peak RAM"), format!("{} MiB", info.peak_mib)),
        (tr!("Private memory"), format!("{} MiB", info.private_mib)),
    ];
    let span = values
        .iter()
        .map(|(name, value)| {
            let measure = |word: &str, size| {
                kit::galley(
                    ui,
                    word,
                    size,
                    kit::MEDIUM,
                    theme::text_primary(),
                    f32::INFINITY,
                )
                .size()
                .x
            };
            measure(name, 12.0).max(measure(value, 15.0)) + 20.0
        })
        .fold(104_f32, f32::max);
    let columns = if ui.available_width() >= span * 4.0 {
        4
    } else {
        2
    };
    let width = ui.available_width() / columns as f32;
    for row in values.chunks(columns) {
        let (bounds, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 48.0), egui::Sense::hover());
        for (i, (label, value)) in row.iter().enumerate() {
            let x = bounds.left() + width * i as f32;
            if i > 0 {
                ui.painter().vline(
                    x - 8.0,
                    bounds.shrink(4.0).y_range(),
                    egui::Stroke::new(1.0, theme::ink(28)),
                );
            }
            for (text, size, y, ink) in [
                (*label, 12.0, 2.0, theme::text_secondary()),
                (value.as_str(), 15.0, 22.0, theme::text_primary()),
            ] {
                let galley = kit::galley_fitted(ui, text, size, kit::MEDIUM, ink, width - 16.0);
                ui.painter()
                    .galley(egui::pos2(x, bounds.top() + y), galley, ink);
            }
        }
        response.on_hover_text(tr!(
            "RAM shows the working set. Private memory includes committed pages outside RAM."
        ));
    }
}
