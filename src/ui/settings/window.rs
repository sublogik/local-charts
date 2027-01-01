//! The app's Settings window: a sidebar of badge-and-title rows beside the selected page —
//! Appearance, Market Data (the services charts and filings come from), Brokers, Custom Sources,
//! Notifications (how alerts are delivered, and the background agent's health), Webhooks, Graphics,
//! Storage (the cache) and About, among others.
//!
//! A pure view: it reads settings values and returns `SettingsAction`s for the host.

use crate::i18n::{tr, tr_n};
use crate::model::alert::{
    AlertNotificationPermission, AlertNotificationSettings, AlertRuntimeHealth, AlertServiceState,
};
use crate::model::labels;
use crate::model::mcp::McpAction;
use crate::platform;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{Tone, time_text::relative_time};
use crate::ui::settings::ai::AiSettingsInput;
use crate::ui::settings::forms::{FormAction, FormInputs, KeyForms};
use crate::ui::settings::mcp::{self, McpSettingsInput, McpSettingsState};
use crate::ui::settings::storage::{self, StorageAction, StorageState};
use crate::ui::settings::tiingo::{TiingoAction, TiingoState};
use crate::ui::settings::{market_data, search};
use crate::ui::webhook::settings::{
    self, WebhookSettingsAction, WebhookSettingsInput, WebhookSettingsState,
};
use crate::ui::{kit, settings::card, theme};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use local_charts_market_core::Listing;

pub const SIDEBAR_WIDTH: f32 = 224.0;
/// The Settings overlay: the sidebar and a 616-point page.
pub const WINDOW_SIZE: Vec2 = Vec2::new(840.0, 660.0);
/// Navigation shares the page area and keeps search visible at this size.
#[cfg(test)]
pub const MIN_SIZE: Vec2 = Vec2::new(520.0, 400.0);
const OVERLAY_MARGIN: f32 = 32.0;
const OVERLAY_MIN: f32 = 240.0;
const OVERLAY_RADIUS: u8 = 12;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SettingsSection {
    #[default]
    Appearance,
    Shortcuts,
    PineStudio,
    MarketData,
    MetaTrader,
    Brokers,
    DataSources,
    Ai,
    Notifications,
    Webhooks,
    Snapshots,
    Mcp,
    Sync,
    PhoneLink,
    Network,
    Graphics,
    Storage,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 18] = [
        Self::Appearance,
        Self::Shortcuts,
        Self::PineStudio,
        Self::Notifications,
        Self::Snapshots,
        Self::Graphics,
        Self::MarketData,
        Self::Brokers,
        Self::MetaTrader,
        Self::DataSources,
        Self::Webhooks,
        Self::Network,
        Self::PhoneLink,
        Self::Sync,
        Self::Ai,
        Self::Mcp,
        Self::Storage,
        Self::About,
    ];

    /// The sections this build shows. iCloud Sync, the phone link and MetaTrader 5 only
    /// exist where they can work.
    pub fn visible() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(|section| match section {
            Self::Sync => crate::platform::has_icloud_sync() || crate::platform::has_device_sync(),
            Self::MetaTrader => crate::platform::reads_metatrader(),
            Self::PhoneLink => crate::platform::has_phone_link(),
            _ => true,
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => tr!("Appearance"),
            Self::Shortcuts => tr!("Keyboard shortcuts"),
            Self::MarketData => tr!("Market Data"),
            Self::Graphics => tr!("Graphics"),
            Self::PineStudio => tr!("Pine Studio"),
            Self::MetaTrader => "MetaTrader 5",
            Self::Brokers => tr!("Brokers"),
            Self::DataSources => tr!("Custom Sources"),
            Self::Ai => tr!("AI Assistant"),
            Self::Notifications => tr!("Notifications"),
            Self::Webhooks => tr!("Webhooks"),
            Self::Snapshots => tr!("Snapshots"),
            Self::Network => tr!("Network"),
            Self::Storage => tr!("Storage"),
            Self::Mcp => tr!("MCP Server"),
            Self::Sync if crate::platform::has_device_sync() => tr!("Device sync"),
            Self::Sync => tr!("iCloud Sync"),
            Self::PhoneLink => tr!("Phone"),
            Self::About => tr!("About"),
        }
    }

    /// The sidebar badge colour, as in the system Settings app.
    pub fn tint(self) -> Color32 {
        match self {
            Self::Shortcuts => Color32::from_gray(153),
            Self::Appearance => Color32::from_rgb(94, 92, 230),
            Self::MarketData => Color32::from_rgb(255, 159, 10),
            Self::Graphics => Color32::from_rgb(255, 149, 0),
            Self::PineStudio => Color32::from_rgb(172, 142, 104),
            Self::MetaTrader => Color32::from_rgb(212, 175, 55),
            Self::Brokers => Color32::from_rgb(255, 112, 67),
            Self::DataSources => Color32::from_rgb(0, 199, 190),
            Self::Ai => Color32::from_rgb(255, 214, 10),
            Self::Notifications => Color32::from_rgb(48, 209, 88),
            Self::Webhooks => Color32::from_rgb(48, 176, 199),
            Self::Snapshots => Color32::from_rgb(76, 201, 98),
            Self::Network => Color32::from_rgb(90, 200, 250),
            Self::Storage => Color32::from_rgb(52, 199, 89),
            Self::Mcp => Color32::from_rgb(191, 90, 242),
            Self::Sync => Color32::from_rgb(255, 100, 130),
            Self::PhoneLink => Color32::from_rgb(120, 200, 160),
            Self::About => Color32::from_rgb(142, 142, 147),
        }
    }

    /// A stable name for the section, which its widgets' ids are made from.
    pub fn key(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Shortcuts => "keyboard-shortcuts",
            Self::MarketData => "market-data",
            Self::Graphics => "graphics",
            Self::PineStudio => "pinestudio",
            Self::MetaTrader => "metatrader",
            Self::Brokers => "brokers",
            Self::DataSources => "data-sources",
            Self::Ai => "ai",
            Self::Notifications => "notifications",
            Self::Webhooks => "webhooks",
            Self::Snapshots => "snapshots",
            Self::Network => "network",
            Self::Storage => "storage",
            Self::Mcp => "mcp",
            Self::Sync if crate::platform::has_device_sync() => "device-sync",
            Self::Sync => "icloud",
            Self::PhoneLink => "phone-link",
            Self::About => "about",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsAction {
    SetShortcuts(crate::model::shortcuts::Overrides),
    Webhook(WebhookSettingsAction),
    /// A request from the Storage page: read the cache sizes, or clear the cache.
    Storage(StorageAction),
    /// A request from the Tiingo page about the history kept on this computer.
    Tiingo(TiingoAction),
    /// The MetaTrader 5 page changed something.
    MetaTrader(crate::ui::settings::metatrader::MetaTraderAction),
    /// The Custom Sources page asked for something.
    DataSources(crate::ui::settings::data_sources::Action),
    /// A tab title style on the Appearance page was picked (or restored to the default).
    SetTabTitleStyle(crate::model::tab::title::TabTitleStyle),
    /// A language on the Appearance page was picked; it applies at the next start.
    SetLanguage(crate::i18n::Preference),
    /// A chart time zone on the Appearance page was picked.
    SetChartTimezone(crate::model::timezone::ChartTimezone),
    /// Show the app's name on every chart, or hide it.
    SetNameMark(bool),
    /// What a market's change is measured from, picked on the Appearance page.
    SetDailyChange(crate::model::watchlist::daily_change::DailyChange),
    SetSidebar(super::appearance::SidebarChoice),
    /// A list is shown scrolling or in pages.
    SetPages(
        crate::model::pages::PagedList,
        crate::model::pages::PageSettings,
    ),
    /// The language prompt's Restart Now: quit and open the app again.
    Restart,
    /// A switch on the Notifications page changed: the whole new settings value.
    UpdateNotifications(AlertNotificationSettings),
    /// The paper-trading card on the Notifications page changed.
    SetPaperPrefs(crate::model::paper::prefs::PaperPrefs),
    RetryRegistration,
    OpenLoginItems,
    OpenNotificationSettings,
    /// The Snapshots page changed something about sharing or the images.
    Snapshots(crate::ui::settings::snapshots::SnapshotsAction),
    /// The MCP Server page asked the MCP host to change something.
    Mcp(McpAction),
    /// Doji's source was switched on the AI Assistant page.
    /// A key or address form (AI Assistant, SEC EDGAR) asked for something.
    Form(FormAction),
    /// The Network page changed the proxy.
    Network(crate::ui::settings::network::NetworkAction),
    /// The Graphics page changed how frames are presented or which backend to start with.
    Graphics(crate::ui::settings::graphics::GraphicsAction),
    /// An update was swapped in and a helper will reopen the app: quit now.
    QuitForUpdate,
    /// The About page's Setup Assistant row: open the assistant.
    OpenSetupAssistant,
    /// The About page chose which releases updates offer.
    SetUpdateChannel(crate::service::update::check::Channel),
}

pub struct SettingsInput<'a> {
    pub preview: Option<&'a super::app_themes::preview::Preview>,
    pub notifications: &'a AlertNotificationSettings,
    pub health: &'a AlertRuntimeHealth,
    pub webhooks: WebhookSettingsInput<'a>,
    pub mcp: McpSettingsInput<'a>,
    /// Where Doji's answers come from; `None` where Claude Code cannot be run.
    pub doji: Option<crate::ui::settings::ai::DojiEngine>,
    pub snapshots: crate::ui::settings::snapshots::SnapshotsInput<'a>,
    pub data_sources: &'a crate::ui::settings::data_sources::Input,
    pub metatrader: crate::ui::settings::metatrader::MetaTraderInput,
    pub network: crate::ui::settings::network::NetworkInput<'a>,
    pub graphics: crate::ui::settings::graphics::GraphicsInput<'a>,
    pub updates: &'a crate::host::update::UpdateHost,
    pub sync: &'a crate::host::sync::SyncHost,
    pub link: &'a crate::host::link::LinkHost,
    pub trading_hub: &'a std::sync::Arc<crate::host::trading::TradingHub>,
    pub editor_themes: &'a crate::host::editor_theme::EditorThemeHost,
    pub app_themes: &'a crate::host::app_theme::AppThemeHost,
    pub tab_title_style: crate::model::tab::title::TabTitleStyle,
    pub list_pages: &'a crate::model::pages::ListPages,
    pub(crate) sidebar: &'a crate::ui::watchlist::appearance::Preferences,
    /// The language the next start uses: the saved choice.
    pub language: crate::i18n::Preference,
    pub now_ms: i64,
}

#[derive(Default)]
pub struct SettingsState {
    pub(crate) sidebar_failed: bool,
    pub section: SettingsSection,
    pub(super) search: search::Search,
    /// The page on screen in the last frame, if the window was open.
    pub(crate) drawn: Option<SettingsSection>,
    /// True for one frame after dismissal so the active page can flush autosave in `kit::last_look`.
    pub(crate) closing: bool,
    pub shortcuts: super::shortcuts::State,
    pub webhooks: WebhookSettingsState,
    pub market_data: market_data::MarketDataState,
    pub brokers: crate::ui::settings::brokers::BrokersState,
    pub network: crate::ui::settings::network::NetworkState,
    pub graphics: crate::ui::settings::graphics::GraphicsState,
    pub storage: StorageState,
    pub tiingo: TiingoState,
    pub data_sources: crate::ui::settings::data_sources::State,
    pub mcp: McpSettingsState,
    pub snapshots: crate::ui::settings::snapshots::SnapshotsState,
    pub app_themes: crate::ui::settings::app_themes::State,
    pub pine_studio: crate::ui::settings::pine_studio::PineStudioState,
    /// The question "restart to change the language?" is waiting for an answer.
    pub restart_prompt: bool,
}

// MARK: Pure labels

/// The background agent's state in words.
pub fn service_label(state: AlertServiceState) -> &'static str {
    match state {
        AlertServiceState::Enabled => tr!("Running in background"),
        AlertServiceState::RequiresApproval => tr!("Needs approval in Login Items"),
        AlertServiceState::Disabled => tr!("Foreground only"),
        AlertServiceState::NotFound => tr!("Agent not embedded"),
        AlertServiceState::Failed => tr!("Registration failed"),
        AlertServiceState::Unavailable => tr!("Unavailable"),
    }
}

pub fn service_tone(state: AlertServiceState) -> Tone {
    match state {
        AlertServiceState::Enabled => Tone::Good,
        AlertServiceState::RequiresApproval => Tone::Warning,
        AlertServiceState::Failed | AlertServiceState::NotFound => Tone::Bad,
        AlertServiceState::Disabled | AlertServiceState::Unavailable => Tone::Neutral,
    }
}

pub fn permission_label(permission: AlertNotificationPermission) -> &'static str {
    match permission {
        AlertNotificationPermission::Authorized => tr!("Authorized"),
        AlertNotificationPermission::Provisional => tr!("Provisional"),
        AlertNotificationPermission::Ephemeral => tr!("Ephemeral"),
        AlertNotificationPermission::Denied => tr!("Denied"),
        AlertNotificationPermission::NotDetermined => tr!("Not requested"),
        AlertNotificationPermission::Unknown => tr!("Unknown"),
    }
}

pub fn permission_tone(permission: AlertNotificationPermission) -> Tone {
    match permission {
        AlertNotificationPermission::Authorized
        | AlertNotificationPermission::Provisional
        | AlertNotificationPermission::Ephemeral => Tone::Good,
        AlertNotificationPermission::Denied => Tone::Bad,
        AlertNotificationPermission::NotDetermined | AlertNotificationPermission::Unknown => {
            Tone::Neutral
        }
    }
}

/// A provider's line: its last error, or whether data has arrived yet.
pub fn provider_label(last_error: Option<&str>, has_quote: bool) -> String {
    match last_error {
        Some(error) => error.to_owned(),
        None if has_quote => tr!("Healthy").to_owned(),
        None => tr!("Waiting for data").to_owned(),
    }
}

/// "3 unreconciled data gaps".
pub fn gaps_title(count: usize) -> String {
    tr_n!(
        count,
        "{count} unreconciled data gap",
        "{count} unreconciled data gaps"
    )
}

/// One switch on the Notifications page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationSwitch {
    Delivery,
    Sound,
    InAppBanners,
    MacosNotifications,
}

impl NotificationSwitch {
    pub const ALL: [Self; 4] = [
        Self::Delivery,
        Self::Sound,
        Self::InAppBanners,
        Self::MacosNotifications,
    ];

    /// The switches this platform can honour: macOS Notifications exists only on macOS.
    pub fn available() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(|switch| {
            *switch != Self::MacosNotifications || platform::has_desktop_notifications()
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Delivery => tr!("Price Alert Delivery"),
            Self::Sound => tr!("Sound"),
            Self::InAppBanners => tr!("In-App Banners"),
            Self::MacosNotifications => platform::desktop_notifications_title(),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Delivery => {
                tr!("Evaluate armed alerts and deliver them when their conditions are met.")
            }
            Self::Sound => tr!("Play an alert sound when a notification is delivered."),
            Self::InAppBanners => tr!("Show alerts inside Local Charts while the app is open."),
            Self::MacosNotifications => platform::desktop_notifications_hint(),
        }
    }

    pub fn get(self, settings: &AlertNotificationSettings) -> bool {
        match self {
            Self::Delivery => settings.delivery_enabled,
            Self::Sound => settings.sound_enabled,
            Self::InAppBanners => settings.in_app_banners_enabled,
            Self::MacosNotifications => settings.macos_notifications_enabled,
        }
    }

    /// The settings with this switch set; everything else is untouched.
    pub fn set(
        self,
        settings: &AlertNotificationSettings,
        value: bool,
    ) -> AlertNotificationSettings {
        let mut updated = settings.clone();
        match self {
            Self::Delivery => updated.delivery_enabled = value,
            Self::Sound => updated.sound_enabled = value,
            Self::InAppBanners => updated.in_app_banners_enabled = value,
            Self::MacosNotifications => updated.macos_notifications_enabled = value,
        }
        updated
    }
}

// MARK: View

pub(in crate::ui) const INSET: f32 = 24.0;

impl SettingsSection {
    pub(in crate::ui) fn icon(self) -> Icon {
        match self {
            Self::Appearance => Icon::Palette,
            Self::Shortcuts => Icon::Keyboard,
            Self::MarketData => Icon::Link,
            Self::Graphics => Icon::GraphicsCard,
            Self::PineStudio => Icon::AngleBrackets,
            Self::MetaTrader => Icon::BarChart,
            Self::Brokers => Icon::ArrowLeftRight,
            Self::DataSources => Icon::DocText,
            Self::Ai => Icon::Doji,
            Self::Notifications => Icon::BellBadge,
            Self::Webhooks => Icon::Webhook,
            Self::Snapshots => Icon::Camera,
            Self::Network => Icon::Globe,
            Self::Storage => Icon::Storage,
            Self::Mcp => Icon::LockFill,
            Self::Sync => Icon::Cycle,
            Self::PhoneLink => Icon::Phone,
            Self::About => Icon::InfoCircle,
        }
    }
}

/// A status line in a page's body: the icon, then the message, wrapped to the page.
pub(in crate::ui) fn status_message(ui: &mut egui::Ui, text: &str, is_error: bool) {
    let color = if is_error { kit::RED } else { kit::GREEN };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = STATUS_GAP;
        icons::inline(
            ui,
            if is_error {
                Icon::TriangleFill
            } else {
                Icon::CheckCircleFill
            },
            STATUS_ICON,
            color,
        );
        ui.add(egui::Label::new(status_text(text, color)).wrap());
    });
}

const STATUS_ICON: f32 = 12.0;
const STATUS_GAP: f32 = 6.0;

fn status_text(text: &str, color: egui::Color32) -> egui::RichText {
    kit::text(text, kit::size::CAPTION + 0.5, kit::REGULAR, color)
}

/// How tall [`status_message`] is where it has `width`, for a layout that makes room for it first.
pub(in crate::ui) fn status_message_height(ui: &egui::Ui, text: &str, width: f32) -> f32 {
    egui::WidgetText::from(status_text(text, kit::RED))
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Wrap),
            width - STATUS_ICON - STATUS_GAP,
            egui::FontSelection::Default,
        )
        .size()
        .y
        .max(STATUS_ICON)
}

/// Draws Settings as an in-window modal overlay over the owning tab window.
/// Returns the actions emitted this frame and whether the overlay finished closing.
pub fn show_overlay(
    ctx: &egui::Context,
    state: &mut SettingsState,
    forms: &mut KeyForms,
    input: &SettingsInput,
    form_inputs: &FormInputs,
) -> (Vec<SettingsAction>, bool) {
    show_overlay_with(ctx, state, |page, section, state, actions| {
        draw_page(
            page,
            section,
            state,
            forms,
            input,
            form_inputs,
            actions,
        );
    })
}

fn show_overlay_with(
    ctx: &egui::Context,
    state: &mut SettingsState,
    mut draw_section: impl FnMut(&mut egui::Ui, SettingsSection, &mut SettingsState, &mut Vec<SettingsAction>),
) -> (Vec<SettingsAction>, bool) {
    let id = egui::Id::unique("settings-overlay");
    let modal_id = kit::sheet::window_id(ctx, id);
    let leaving = std::mem::take(&mut state.closing);

    let screen = ctx.content_rect().size();
    let min = Vec2::splat(OVERLAY_MIN).min(screen);
    let size = (screen - Vec2::splat(OVERLAY_MARGIN)).clamp(min, WINDOW_SIZE);
    let inner = (size - Vec2::splat(2.0)).max(Vec2::splat(1.0));

    let escape = kit::sheet::Escape::before(ctx, id);
    let capturing_before = state.shortcuts.capturing();
    let menu_before = kit::popover::is_open(ctx) || kit::focus::any_menu_open(ctx);

    let mut actions = Vec::new();
    let mut draw = || {
        egui::Modal::new(modal_id)
            .backdrop_color(Color32::from_black_alpha(110))
            .frame(
                egui::Frame::new()
                    .fill(theme::floating())
                    .corner_radius(f32::from(OVERLAY_RADIUS))
                    .stroke(Stroke::new(1.0, theme::ink(22)))
                    .inner_margin(egui::Margin::same(1))
                    .shadow(egui::Shadow {
                        offset: [0, 12],
                        blur: 40,
                        spread: 0,
                        color: Color32::from_black_alpha(130),
                    }),
            )
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(inner, Sense::hover());
                kit::sheet::per_window(ui, |ui| {
                    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    settings_frame_in(&mut body, rect, state, true, |page, section, state| {
                        draw_section(page, section, state, &mut actions);
                    })
                })
            })
    };

    let shown = if leaving {
        kit::last_look(ctx, draw)
    } else {
        draw()
    };
    if leaving {
        return (actions, true);
    }

    ask_to_restart(ctx, state, &mut actions);

    let close_clicked = shown.inner && shown.is_top_modal;
    let escaped = escape.pressed(ctx, &shown) && !capturing_before;
    let backdrop = shown.is_top_modal
        && !capturing_before
        && !menu_before
        && !shown.any_popup_open
        && shown.backdrop_response.clicked();

    if close_clicked || escaped || backdrop {
        state.closing = true;
        ctx.request_repaint();
    }
    (actions, false)
}

#[cfg(test)]
fn settings_frame(
    ui: &mut egui::Ui,
    state: &mut SettingsState,
    draw: impl FnOnce(&mut egui::Ui, SettingsSection, &mut SettingsState),
) {
    settings_frame_in(ui, ui.ctx().content_rect(), state, false, draw);
}

/// The navigation uses its own scroll area. At small widths the same list can take
/// the place of the page, leaving the entire width available for editing forms.
fn settings_frame_in(
    ui: &mut egui::Ui,
    full: Rect,
    state: &mut SettingsState,
    overlay: bool,
    draw: impl FnOnce(&mut egui::Ui, SettingsSection, &mut SettingsState),
) -> bool {
    let input_section = state.section;
    let inner_radius = OVERLAY_RADIUS.saturating_sub(1);
    if !overlay {
        ui.painter().rect_filled(full, 0., theme::floating());
    }
    let mut close_clicked = false;
    let compact = full.width() < SIDEBAR_WIDTH + 504.;
    let mut content = if compact {
        let header = full.with_max_y(full.top() + 48.);
        let rounding = if overlay {
            egui::CornerRadius {
                nw: inner_radius,
                ne: inner_radius,
                sw: 0,
                se: 0,
            }
        } else {
            egui::CornerRadius::ZERO
        };
        ui.painter()
            .rect_filled(header, rounding, theme::background());
        let bar_rect = header.shrink2(egui::vec2(12., 4.));
        let left_rect = if overlay {
            let close_rect = Rect::from_min_max(
                Pos2::new(bar_rect.right() - 26., bar_rect.top()),
                bar_rect.max,
            );
            let mut close_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(close_rect)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            close_clicked = icons::button(
                &mut close_ui,
                Icon::Xmark,
                26.,
                theme::text_secondary(),
                tr!("Close"),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
            bar_rect.with_max_x((bar_rect.right() - 34.).max(bar_rect.left()))
        } else {
            bar_rect
        };
        let mut bar = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        if icons::button(
            &mut bar,
            Icon::List,
            26.,
            theme::text_secondary(),
            tr!("Settings"),
        )
        .clicked()
        {
            state.shortcuts.cancel();
            state.search.menu = !state.search.menu;
        }
        search::field(&mut bar, state);
        ui.painter().hline(
            header.x_range(),
            header.bottom(),
            Stroke::new(1., theme::separator()),
        );
        full.with_min_y(header.bottom() + 1.)
    } else {
        state.search.menu = false;
        let rail = full.with_max_x(full.left() + SIDEBAR_WIDTH);
        let rounding = if overlay {
            egui::CornerRadius {
                nw: inner_radius,
                sw: inner_radius,
                ne: 0,
                se: 0,
            }
        } else {
            egui::CornerRadius::ZERO
        };
        ui.painter()
            .rect_filled(rail, rounding, theme::background());
        ui.painter().vline(
            rail.right(),
            full.y_range(),
            Stroke::new(1., theme::separator()),
        );
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(rail));
        sidebar(&mut side, state);
        full.with_min_x(rail.right() + 1.)
    };

    if overlay && !compact {
        let strip = content.with_max_y(content.top() + 36.);
        let mut close_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(strip.shrink2(egui::vec2(10., 5.)))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        close_clicked = icons::button(
            &mut close_ui,
            Icon::Xmark,
            26.,
            theme::text_secondary(),
            tr!("Close"),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked();
        content = content.with_min_y(strip.bottom());
    }

    // Search, the compact menu, and direct links all leave through the same autosave
    // path. A field can still flush its draft before its widgets disappear.
    let to = (!state.search.active() && !state.search.menu).then_some(state.section);
    let from = state.drawn;
    // Enter can choose a result while drawing the search field. The host prepared this
    // draw for the old section, so request the new inputs before consuming the reveal.
    if from.is_none() && to.is_some_and(|section| section != input_section) {
        ui.ctx().request_discard("settings destination changed");
        ui.ctx().request_repaint();
        return close_clicked;
    }
    let mut builder = egui::UiBuilder::new().max_rect(content);
    if to.is_some()
        && (from.is_none() || from == to)
        && let Some(title) = state.search.heading.take()
    {
        builder = builder
            .ui_stack_info(egui::UiStackInfo::default().with_tag_value("settings-reveal", title));
    }
    let mut page = ui.new_child(builder);
    let ctx = ui.ctx().clone();
    if from.is_none() && to.is_none() {
        if state.search.menu {
            navigation(&mut page, state, theme::floating());
        } else {
            search::results(&mut page, state);
        }
    } else {
        turn_page(&ctx, from, to, |section| draw(&mut page, section, state));
    }
    state.drawn = to;
    close_clicked
}

/// Give the outgoing page exactly one final draw, including when search replaces it.
fn turn_page(
    ctx: &egui::Context,
    from: Option<SettingsSection>,
    to: Option<SettingsSection>,
    draw: impl FnOnce(SettingsSection),
) {
    if let Some(old) = from.filter(|from| Some(*from) != to) {
        ctx.request_repaint();
        kit::last_look(ctx, || draw(old));
    } else if let Some(page) = to {
        draw(page);
    }
}

/// The page of `section`, and what the user did on it.
fn draw_page(
    page: &mut egui::Ui,
    section: SettingsSection,
    state: &mut SettingsState,
    forms: &mut KeyForms,
    input: &SettingsInput,
    form_inputs: &FormInputs,
    actions: &mut Vec<SettingsAction>,
) {
    if section != SettingsSection::Shortcuts {
        state.shortcuts.cancel();
    }
    if section != SettingsSection::Storage {
        // Coming back to the page reads the sizes again.
        state.storage.leave();
    }
    if section != SettingsSection::MarketData {
        state.tiingo.leave();
    }
    if section != SettingsSection::Appearance {
        state.app_themes.leave();
    }
    if section != SettingsSection::PineStudio {
        // Coming back to the page starts at the themes, not in the middle of an edit.
        state.pine_studio.leave();
    }
    match section {
        SettingsSection::Appearance => {
            crate::ui::settings::app_themes::page(
                page,
                section,
                &mut state.app_themes,
                input.app_themes,
                |ui| {
                    super::app_themes::preview::show(ui, input.preview, input.tab_title_style);
                    ui.add_space(12.);
                    if let Some(language) = super::appearance::workspace(
                        ui,
                        input.tab_title_style,
                        input.language,
                        actions,
                    ) {
                        actions.push(SettingsAction::SetLanguage(language));
                        state.restart_prompt = language != crate::i18n::preference();
                    }
                    if let Some(choice) = super::appearance::sidebar(
                        ui,
                        input.list_pages,
                        input.sidebar,
                        state.sidebar_failed,
                    ) {
                        actions.push(SettingsAction::SetSidebar(choice));
                    }
                    if let Some((list, pages)) =
                        crate::ui::settings::appearance::list_pages(ui, input.list_pages)
                    {
                        actions.push(SettingsAction::SetPages(list, pages));
                    }
                },
            );
        }
        SettingsSection::Graphics => {
            let mut graphics_actions = Vec::new();
            page_shell(
                page,
                section,
                tr!("If the mouse feels sticky inside Local Charts, try turning VSync off."),
                |ui| {
                    crate::ui::settings::graphics::body(
                        ui,
                        &mut state.graphics,
                        &input.graphics,
                        &mut graphics_actions,
                    )
                },
            );
            actions.extend(graphics_actions.into_iter().map(SettingsAction::Graphics));
        }
        SettingsSection::Shortcuts => {
            super::shortcuts::page(page, &mut state.shortcuts, actions);
        }
        SettingsSection::PineStudio => {
            crate::ui::settings::pine_studio::page(
                page,
                section,
                &mut state.pine_studio,
                input.editor_themes,
            );
        }
        SettingsSection::MarketData => {
            let mut asked = market_data::Asked::default();
            page_shell(
                page,
                section,
                tr!(
                    "Connect the services Local Charts reads market data and company filings from."
                ),
                |ui| {
                    asked = market_data::body(
                        ui,
                        &mut market_data::Page {
                            state: &mut state.market_data,
                            forms: &mut *forms,
                            tiingo: &mut state.tiingo,
                            inputs: form_inputs,
                        },
                    );
                },
            );
            actions.extend(asked.forms.into_iter().map(SettingsAction::Form));
            actions.extend(asked.tiingo.into_iter().map(SettingsAction::Tiingo));
        }
        SettingsSection::Brokers => {
            page_shell(
                page,
                section,
                tr!(
                    "Connect a broker to trade for real from your charts. Paper trading is separate."
                ),
                |ui| {
                    if let Some(prefs) = crate::ui::settings::brokers::body(
                        ui,
                        &mut state.brokers,
                        input.trading_hub,
                    ) {
                        actions.push(SettingsAction::SetPaperPrefs(prefs));
                    }
                },
            );
        }
        SettingsSection::Ai => {
            let mut ai_actions = Vec::new();
            page_shell(
                page,
                section,
                tr!(
                    "Choose the AI behind Doji, with your Claude subscription or your own key, and what it may do on its own."
                ),
                |ui| {
                    crate::ui::settings::ai::body(
                        ui,
                        &mut forms.ai,
                        &AiSettingsInput {
                            prefs: &form_inputs.ai_prefs,
                            doji_always_allow: input.mcp.settings.in_app_always_allow,
                            doji: input.doji.clone(),
                        },
                        &mut ai_actions,
                    )
                },
            );
            actions.extend(ai_actions.into_iter().map(|action| match action {
                // Sealed with the MCP settings, so it goes where those are kept.
                crate::ui::settings::ai::AiAction::SetDojiAlwaysAllow(always) => {
                    SettingsAction::Mcp(crate::model::mcp::McpAction::SetInAppAlwaysAllow(always))
                }
                action => SettingsAction::Form(FormAction::Ai(action)),
            }));
        }
        SettingsSection::DataSources => {
            let mut data_actions = Vec::new();
            page_shell(
                page,
                section,
                tr!("Chart your own data. Each series is a symbol like CUSTOM:NAME."),
                |ui| {
                    crate::ui::settings::data_sources::body(
                        ui,
                        &mut state.data_sources,
                        input.data_sources,
                        &mut data_actions,
                    )
                },
            );
            actions.extend(data_actions.into_iter().map(SettingsAction::DataSources));
        }
        SettingsSection::MetaTrader => {
            let mut metatrader_actions = Vec::new();
            page_shell(
                page,
                section,
                tr!("Live prices and history from MetaTrader 5 on this computer."),
                |ui| {
                    crate::ui::settings::metatrader::body(
                        ui,
                        &input.metatrader,
                        &mut metatrader_actions,
                    )
                },
            );
            actions.extend(
                metatrader_actions
                    .into_iter()
                    .map(SettingsAction::MetaTrader),
            );
        }
        SettingsSection::PhoneLink => {
            page_shell(
                page,
                section,
                tr!(
                    "See your Interactive Brokers charts on your own phone, read from this computer."
                ),
                |ui| {
                    let shown = input.link.page();
                    let mut asked = Vec::new();
                    crate::ui::settings::link::body(
                        ui,
                        &mut forms.link,
                        &shown,
                        input.now_ms,
                        &mut asked,
                    );
                    asked.into_iter().for_each(|action| input.link.act(action));
                },
            );
        }
        SettingsSection::Network => {
            let mut network_actions = Vec::new();
            page_shell(
                page,
                section,
                tr!(
                    "Configure the proxy and DNS resolver Local Charts uses for network connections."
                ),
                |ui| {
                    crate::ui::settings::network::body(
                        ui,
                        &mut state.network,
                        &input.network,
                        &mut network_actions,
                    )
                },
            );
            actions.extend(network_actions.into_iter().map(SettingsAction::Network));
        }
        SettingsSection::Notifications => {
            page_shell(
                page,
                section,
                tr!(
                    "Choose how Local Charts delivers price alerts and check on background delivery."
                ),
                |ui| notifications_page(ui, input, actions),
            );
        }
        SettingsSection::Storage => {
            let mut storage_actions = Vec::new();
            page_shell(
                page,
                section,
                tr!("Logos and lookups saved on this computer so they appear instantly."),
                |ui| storage::body(ui, &mut state.storage, &mut storage_actions),
            );
            actions.extend(storage_actions.into_iter().map(SettingsAction::Storage));
        }
        SettingsSection::Mcp => {
            let mut mcp_actions = Vec::new();
            page_shell(page, section, crate::platform::mcp_page_hint(), |ui| {
                mcp::body(ui, &mut state.mcp, &input.mcp, &mut mcp_actions)
            });
            actions.extend(mcp_actions.into_iter().map(SettingsAction::Mcp));
        }
        SettingsSection::Snapshots => {
            let mut snapshot_actions = Vec::new();
            page_shell(
                page,
                section,
                tr!("Share a picture of a chart, and choose what it shows."),
                |ui| {
                    crate::ui::settings::snapshots::body(
                        ui,
                        &mut state.snapshots,
                        &input.snapshots,
                        &mut snapshot_actions,
                    )
                },
            );
            actions.extend(snapshot_actions.into_iter().map(SettingsAction::Snapshots));
        }
        SettingsSection::About => {
            let about = crate::ui::settings::about::show(page, input.updates);
            if about.quit {
                actions.push(SettingsAction::QuitForUpdate);
            }
            if let Some(channel) = about.channel {
                actions.push(SettingsAction::SetUpdateChannel(channel));
            }
            if about.open_setup {
                actions.push(SettingsAction::OpenSetupAssistant);
            }
        }
        SettingsSection::Sync => {
            page_shell(
                page,
                section,
                if input.sync.is_device_sync() {
                    tr!(
                        "Changes sync directly while this computer is awake and Local Charts is open. You can keep working offline."
                    )
                } else {
                    tr!(
                        "Keep your watchlists, layouts, drawings, templates, scripts, portfolios and paper trading the same on every Mac."
                    )
                },
                |ui| {
                    if input.sync.is_device_sync() {
                        let shown = input.link.page();
                        let mut asked = Vec::new();
                        crate::ui::settings::sync::device::page(
                            ui,
                            input.sync,
                            &input.sync.view(),
                            input.now_ms,
                            &mut forms.link,
                            &shown,
                            &mut asked,
                        );
                        asked.into_iter().for_each(|action| input.link.act(action));
                    } else {
                        crate::ui::settings::sync::body(ui, input.sync, input.now_ms);
                    }
                },
            );
        }
        SettingsSection::Webhooks => {
            let mut webhook_actions = Vec::new();
            page_shell(
                page,
                section,
                tr!(
                    "Send alert messages to external HTTP endpoints, such as a trading bot or a chat channel."
                ),
                |ui| webhook_actions = settings::body(ui, &mut state.webhooks, &input.webhooks),
            );
            actions.extend(webhook_actions.into_iter().map(SettingsAction::Webhook));
        }
    }
}

/// After a language is picked: offers to restart now, since the language applies at the next start.
/// "Later" leaves the choice saved; the language card does not ask again.
fn ask_to_restart(
    ctx: &egui::Context,
    state: &mut SettingsState,
    actions: &mut Vec<SettingsAction>,
) {
    if !state.restart_prompt {
        return;
    }
    let outcome = kit::alert(
        ctx,
        egui::Id::unique("settings-language-restart"),
        &kit::Alert {
            icon: Icon::Cycle,
            tint: kit::ORANGE,
            title: tr!("Restart to change the language?"),
            message: tr!("Local Charts will close and reopen."),
            accept: tr!("Restart Now"),
            dismiss: tr!("Later"),
            cautious: false,
        },
    );
    match outcome {
        Some(kit::ConfirmOutcome::Confirmed) => {
            state.restart_prompt = false;
            actions.push(SettingsAction::Restart);
        }
        Some(kit::ConfirmOutcome::Cancelled) => state.restart_prompt = false,
        None => {}
    }
}

/// Keep the search in reach even when navigation is scrolled to the last page.
fn sidebar(ui: &mut egui::Ui, state: &mut SettingsState) {
    ui.spacing_mut().item_spacing.y = 0.;
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(11, 12))
        .show(ui, |ui| {
            search::field(ui, state);
        });
    navigation(ui, state, theme::background());
}

fn navigation(ui: &mut egui::Ui, state: &mut SettingsState, fade: Color32) {
    kit::scroll::keep_bars_visible(ui);
    ui.spacing_mut().item_spacing.y = 0.;
    let scroll = egui::ScrollArea::vertical()
        .id_salt("settings-navigation")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(10, 3))
                .show(ui, |ui| {
                    let mut system = false;
                    for section in SettingsSection::visible() {
                        let heading = match section {
                            SettingsSection::Appearance => Some(tr!("Workspace")),
                            SettingsSection::MarketData => Some(tr!("Data & connections")),
                            SettingsSection::PhoneLink
                            | SettingsSection::Sync
                            | SettingsSection::Ai
                                if !system =>
                            {
                                system = true;
                                Some(tr!("Devices & system"))
                            }
                            _ => None,
                        };
                        if let Some(title) = heading {
                            if section != SettingsSection::Appearance {
                                ui.add_space(5.);
                            }
                            let label = kit::paragraph(
                                ui,
                                &title.to_uppercase(),
                                kit::size::CAPTION + 0.5,
                                kit::SEMIBOLD,
                                theme::text_tertiary(),
                                ui.available_width() - 16.,
                            );
                            let (rect, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), (label.size().y + 9.).max(23.)),
                                Sense::hover(),
                            );
                            ui.painter().galley(
                                egui::pos2(rect.left() + 9., rect.center().y - label.size().y / 2.),
                                label,
                                theme::text_tertiary(),
                            );
                        }
                        if nav_row(
                            ui,
                            section,
                            !state.search.active() && section == state.section,
                        ) {
                            state.open_section(section);
                        }
                    }
                });
        });
    kit::scroll::fade_page(ui, &scroll, fade);
}

fn nav_row(ui: &mut egui::Ui, section: SettingsSection, selected: bool) -> bool {
    let width = ui.available_width();
    let title = kit::paragraph(
        ui,
        section.title(),
        kit::size::BODY,
        if selected {
            kit::SEMIBOLD
        } else {
            kit::REGULAR
        },
        if selected {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
        width - 45.,
    );
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(width, (title.size().y + 8.).max(29.)),
        Sense::hover(),
    );
    let response = ui
        .interact(
            rect,
            egui::Id::unique(("settings-section", section.key())),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::selected_as(
        response,
        egui::Role::RadioButton,
        section.title(),
        selected,
    );
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 5., theme::selected_tint(false));
    } else if response.hovered() || response.has_focus() {
        painter.rect_filled(rect, 5., kit::primary(0.06));
    }
    let icon = Rect::from_center_size(
        Pos2::new(rect.left() + 18., rect.center().y),
        Vec2::splat(15.),
    );
    icons::paint(
        painter,
        icon,
        section.icon(),
        if selected {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    painter.galley(
        Pos2::new(rect.left() + 36., rect.center().y - title.size().y / 2.),
        title,
        theme::text_primary(),
    );
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    response.clicked()
}

/// A page is one scrolling surface. Form actions stay beside the settings they affect.
pub(in crate::ui) fn page_shell(
    ui: &mut egui::Ui,
    section: SettingsSection,
    subtitle: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    page_contents(ui, section.key(), |ui| {
        page_header(ui, section, subtitle);
        ui.add_space(16.);
        body(ui);
    });
}

pub(super) fn page_contents(ui: &mut egui::Ui, key: &str, body: impl FnOnce(&mut egui::Ui)) {
    let mut page = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
    kit::scroll::keep_bars_visible(&mut page);
    let scroll = egui::ScrollArea::vertical()
        .id_salt(("settings-page", key))
        .auto_shrink([false, false])
        .show(&mut page, |ui| {
            let inset = if ui.available_width() < 540. {
                14.
            } else {
                INSET
            };
            let width = (ui.available_width() - 2. * inset).min(760.);
            ui.add_space(inset);
            let bounds = ui.available_rect_before_wrap();
            let rect = Rect::from_min_size(
                egui::pos2(bounds.center().x - width * 0.5, bounds.top()),
                Vec2::new(width, bounds.height()),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = Vec2::new(8., 0.);
                body(ui);
                ui.add_space(inset);
            });
        });
    kit::scroll::fade_page(&page, &scroll, theme::floating());
}

pub(in crate::ui) fn page_header(ui: &mut egui::Ui, section: SettingsSection, subtitle: &str) {
    reveal(ui, section.title());
    let title = kit::paragraph(
        ui,
        section.title(),
        kit::size::TITLE2 + 3.,
        kit::SEMIBOLD,
        theme::text_primary(),
        ui.available_width() - 36.,
    );
    let (row, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), title.size().y.max(28.)),
        Sense::hover(),
    );
    let icon = Rect::from_center_size(
        egui::pos2(row.right() - 12., row.center().y),
        Vec2::splat(20.),
    );
    icons::paint(ui.painter(), icon, section.icon(), theme::text_secondary());
    ui.painter().galley(
        Pos2::new(row.left(), row.center().y - title.size().y / 2.),
        title,
        theme::text_primary(),
    );
    response.on_hover_text(subtitle);
}

/// A search result marks its destination for a single draw. The tag belongs to
/// this page only, so the same form inside the Setup Assistant cannot receive it.
pub(super) fn reveal(ui: &egui::Ui, title: &str) {
    let target = ui
        .stack()
        .iter()
        .find_map(|level| level.tags().get_downcast::<&str>("settings-reveal"));
    if target == Some(&title) {
        let at = ui.next_widget_position();
        ui.scroll_to_rect(
            Rect::from_min_size(at - Vec2::new(0., 14.), Vec2::new(1., 40.)),
            Some(egui::Align::Min),
        );
    }
}

/// A titled group inside a page: heading, optional description, then its content.
pub(in crate::ui) fn section(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: Option<&str>,
    content: impl FnOnce(&mut egui::Ui),
) {
    reveal(ui, title);
    ui.label(kit::text(
        title,
        kit::size::HEADLINE,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
    if let Some(subtitle) = subtitle {
        ui.add_space(2.0);
        ui.add(
            egui::Label::new(kit::text(
                subtitle,
                kit::size::SUBHEADLINE + 1.0,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
    }
    ui.add_space(10.0);
    content(ui);
    ui.add_space(18.0);
}

/// The quiet rounded card settings content sits in.
pub(in crate::ui) fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    kit::card_frame(false).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 12.0;
        content(ui);
    });
}

impl NotificationSwitch {
    fn icon(self) -> Icon {
        match self {
            Self::Delivery => Icon::BellBadge,
            Self::Sound => Icon::SpeakerWave,
            Self::InAppBanners => Icon::RectTop,
            Self::MacosNotifications if cfg!(windows) => Icon::Bell,
            Self::MacosNotifications => Icon::MacWindow,
        }
    }
}

fn notifications_page(ui: &mut egui::Ui, input: &SettingsInput, actions: &mut Vec<SettingsAction>) {
    section(ui, tr!("Delivery"), None, |ui| {
        for (index, switch) in NotificationSwitch::available().enumerate() {
            if index > 0 {
                ui.add_space(10.0);
            }
            card::card(
                ui,
                switch.icon(),
                switch.title(),
                Some(switch.hint()),
                |ui| {
                    let mut value = switch.get(input.notifications);
                    if card::switch(ui, &mut value) {
                        actions.push(SettingsAction::UpdateNotifications(
                            switch.set(input.notifications, value),
                        ));
                    }
                },
            );
        }
    });

    section(ui, tr!("Paper trading"), None, |ui| {
        card::card(
            ui,
            Icon::SpeakerWave,
            tr!("Fill sound"),
            Some(tr!("Play a sound when a paper order is filled.")),
            |ui| {
                let prefs = input.trading_hub.paper_prefs();
                let mut value = prefs.fill_sound;
                if card::switch(ui, &mut value) {
                    actions.push(SettingsAction::SetPaperPrefs(
                        crate::model::paper::prefs::PaperPrefs { fill_sound: value },
                    ));
                }
            },
        );
    });

    // The background agent, Login Items and the permission prompt are macOS services.
    if !platform::has_system_notifications() {
        return;
    }
    section(
        ui,
        tr!("Background agent"),
        Some(tr!("Keeps alerts evaluating while Local Charts is closed.")),
        |ui| {
            let health = input.health;
            card(ui, |ui| {
                row(ui, tr!("Status"), |ui| {
                    kit::status_badge(
                        ui,
                        service_label(health.service_state),
                        service_tone(health.service_state),
                    );
                });
                kit::divider(ui);
                row(ui, tr!("Notification permission"), |ui| {
                    kit::status_badge(
                        ui,
                        permission_label(health.notification_permission),
                        permission_tone(health.notification_permission),
                    );
                });
                if let Some(heartbeat) = health.heartbeat_ms {
                    kit::divider(ui);
                    row(ui, tr!("Last heartbeat"), |ui| {
                        ui.label(kit::text(
                            relative_time(input.now_ms, heartbeat),
                            kit::size::BODY,
                            kit::REGULAR,
                            theme::text_secondary(),
                        ));
                    });
                }
                for provider in &health.providers {
                    kit::divider(ui);
                    let listing = Listing::new(provider.source, provider.market);
                    row(ui, &labels::listing(listing), |ui| {
                        kit::status_badge(
                            ui,
                            &provider_label(
                                provider.last_error.as_deref(),
                                provider.last_successful_quote_ms.is_some(),
                            ),
                            if provider.last_error.is_none() {
                                Tone::Good
                            } else {
                                Tone::Bad
                            },
                        );
                    });
                }
            });
            if !health.unreconciled_gaps.is_empty() {
                ui.add_space(10.0);
                kit::notice_card(
                    ui,
                    Icon::TriangleFill,
                    kit::ORANGE,
                    &gaps_title(health.unreconciled_gaps.len()),
                    None,
                    None,
                );
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                // Registration and Login Items only mean something once an agent is embedded.
                let has_agent = !matches!(
                    health.service_state,
                    AlertServiceState::NotFound | AlertServiceState::Unavailable
                );
                if has_agent {
                    if kit::push_button(ui, None, tr!("Retry Registration"), true).clicked() {
                        actions.push(SettingsAction::RetryRegistration);
                    }
                    if kit::push_button(ui, None, tr!("Login Items Settings"), true).clicked() {
                        actions.push(SettingsAction::OpenLoginItems);
                    }
                }
                if kit::push_button(ui, None, tr!("Notification Settings"), true).clicked() {
                    actions.push(SettingsAction::OpenNotificationSettings);
                }
            });
            ui.add_space(10.0);
            ui.add(
                egui::Label::new(kit::text(
                    tr!("If the background item is disabled or unavailable, alerts keep evaluating while Local Charts is open."),
                    kit::size::CAPTION + 0.5,
                    kit::REGULAR,
                    theme::text_secondary(),
                ))
                .wrap(),
            );
        },
    );
}

pub(in crate::ui) fn row(ui: &mut egui::Ui, title: &str, value: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(22.0);
        ui.label(kit::text(
            title,
            kit::size::SUBHEADLINE + 1.0,
            kit::REGULAR,
            theme::text_primary(),
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), value);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The AI page as the user saw it fail: a provider's paragraph as the Test Connection result.
    /// The paragraph shows as a card, and the page has no bar under it, in both themes.
    #[test]
    fn the_ai_page_shows_a_long_error_as_a_card_and_has_no_bar_under_it() {
        use crate::service::keychain::ai_keys::AiKeyStore;
        use crate::service::llm::models::ModelList;
        use crate::service::llm::prefs::AiPrefs;
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::settings::ai::{self, AiSettingsInput};
        use crate::ui::theme::AppTheme;
        let _theme = crate::ui::theme::RestoreDefaultTheme;
        let failure = crate::service::llm::sample::server_error().report();
        for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            let mut screen = Screen::new(WINDOW_SIZE - Vec2::new(SIDEBAR_WIDTH, 0.0));
            theme::apply(&screen.ctx, app_theme);
            // A server of the user's own needs no key, so its list can fail without one.
            let prefs = AiPrefs {
                provider: crate::service::llm::ProviderKind::Compatible,
                compatible_base_url: "http://localhost:11434/v1".to_owned(),
                ..AiPrefs::default()
            };
            let mut state = ai::AiSettingsState::default();
            state.load(&prefs);
            state.answer_models(AiKeyStore::shared(), ModelList::Failed(failure.clone()));
            let mut actions = Vec::new();
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let mut page = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    page_shell(&mut page, SettingsSection::Ai, "Choose the AI behind Doji, with your own key, and what it may do on its own.", |ui| {
                        ai::body(ui, &mut state, &AiSettingsInput { prefs: &prefs, doji_always_allow: false, doji: None }, &mut actions)
                    });
                }));
            }
            assert!(
                matches!(state.models(AiKeyStore::shared()), ModelList::Failed(_)),
                "{name}: the list is not asked for again by itself"
            );
            if gallery_dir().is_some() {
                screen.save(&format!("settings-ai-{name}"), last.expect("a frame"));
            }
        }
    }

    /// The AI page with its provider chips and the permission switch, on and off, and the switch
    /// reporting what it was turned to.
    #[test]
    fn the_ai_page_offers_the_providers_and_the_permission_switch() {
        use crate::service::llm::prefs::AiPrefs;
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::settings::ai::{self, AiAction, AiSettingsInput};
        use crate::ui::theme::AppTheme;
        let _theme = crate::ui::theme::RestoreDefaultTheme;
        for (name, always) in [("asks", false), ("always", true)] {
            let mut screen = Screen::new(WINDOW_SIZE - Vec2::new(SIDEBAR_WIDTH, 0.0));
            theme::apply(&screen.ctx, AppTheme::Dark);
            let prefs = AiPrefs {
                provider: crate::service::llm::ProviderKind::DeepSeek,
                ..AiPrefs::default()
            };
            let mut state = ai::AiSettingsState::default();
            let mut actions: Vec<AiAction> = Vec::new();
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let mut page = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    page_shell(&mut page, SettingsSection::Ai, "AI", |ui| {
                        ai::body(
                            ui,
                            &mut state,
                            &AiSettingsInput {
                                prefs: &prefs,
                                doji_always_allow: always,
                                doji: None,
                            },
                            &mut actions,
                        )
                    });
                }));
            }
            let words = Screen::words(last.as_ref().expect("a frame"));
            for word in ["DeepSeek", "Google Gemini"] {
                assert!(words.iter().any(|text| text == word), "{word}: {words:?}");
            }
            assert!(actions.is_empty());
            if gallery_dir().is_some() {
                screen.save(
                    &format!("settings-ai-permissions-{name}"),
                    last.expect("a frame"),
                );
            }
        }
    }

    /// The Appearance page (theme and tab tiles) and the headers of Notifications and Snapshots,
    /// drawn in both themes; with `DEGENVIEW_GALLERY_DIR` set they are written out to look at.
    #[test]
    fn the_appearance_page_and_headers_draw_in_both_themes() {
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::theme::AppTheme;
        let _theme = crate::ui::theme::RestoreDefaultTheme;
        for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            // Taller than the window, so the cards under the tabs are in the picture.
            let mut screen = Screen::new(WINDOW_SIZE - Vec2::new(SIDEBAR_WIDTH, -320.0));
            theme::apply(&screen.ctx, app_theme);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let mut page = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    crate::ui::settings::app_themes::page(
                        &mut page,
                        SettingsSection::Appearance,
                        &mut Default::default(),
                        &Default::default(),
                        |ui| {
                            crate::ui::settings::appearance::tabs(
                                ui,
                                crate::model::tab::title::TabTitleStyle::SymbolOnly,
                            );
                            crate::ui::settings::appearance::name_mark(ui, name == "light");
                        },
                    );
                }));
            }
            if gallery_dir().is_some() {
                screen.save(
                    &format!("settings-appearance-{name}"),
                    last.expect("a frame"),
                );
            }
            for section in [SettingsSection::Notifications, SettingsSection::Snapshots] {
                let mut screen = Screen::new(Vec2::new(420.0, 120.0));
                theme::apply(&screen.ctx, app_theme);
                let mut last = None;
                for _ in 0..3 {
                    last = Some(screen.run(Vec::new(), |ui| {
                        page_header(ui, section, "How alerts are delivered.");
                    }));
                }
                if gallery_dir().is_some() {
                    screen.save(
                        &format!("settings-header-{}-{name}", section.key()),
                        last.expect("a frame"),
                    );
                }
            }
        }
    }

    /// The Appearance page with its language card in `locale`, drawn until it settles: the choice
    /// the language card made (none, nothing is clicked), and the last frame.
    fn draw_appearance_page(
        screen: &mut crate::ui::render_tests::Screen,
        locale: crate::i18n::Locale,
    ) -> (Option<crate::i18n::Preference>, egui::FullOutput) {
        use crate::i18n::{Preference, with_locale};
        let mut chosen = None;
        let mut last = None;
        with_locale(locale, || {
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let mut page = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    crate::ui::settings::app_themes::page(
                        &mut page,
                        SettingsSection::Appearance,
                        &mut Default::default(),
                        &Default::default(),
                        |ui| {
                            crate::ui::settings::appearance::tabs(
                                ui,
                                crate::model::tab::title::TabTitleStyle::Full,
                            );
                            crate::ui::settings::appearance::name_mark(ui, true);
                            chosen = crate::ui::settings::appearance::language(
                                ui,
                                Preference::Fixed(locale),
                            );
                        },
                    );
                }));
            }
        });
        (chosen, last.expect("a frame"))
    }

    /// The Appearance page in the pseudo-locale, with its language card: every word of it is put
    /// through `tr!`, so none shows without accents and brackets, and the longer text (40% more)
    /// wraps or makes room, and is never cut.
    #[test]
    fn the_appearance_page_draws_in_the_pseudo_locale() {
        use crate::i18n::{Locale, with_locale};
        use crate::ui::render_tests::{Screen, gallery_dir};
        let _theme = crate::ui::theme::RestoreDefaultTheme;
        // Taller than the window, so the language card at the foot of the page is in the picture.
        let mut screen = Screen::new(WINDOW_SIZE - Vec2::new(SIDEBAR_WIDTH, -320.0));
        theme::apply(&screen.ctx, crate::ui::theme::AppTheme::Dark);
        let (chosen, last) = draw_appearance_page(&mut screen, Locale::PSEUDO);
        with_locale(Locale::PSEUDO, || {
            assert!(SettingsSection::Appearance.title().starts_with('['));
        });
        // Nothing was clicked, and nothing was cut.
        assert_eq!(chosen, None);
        assert_eq!(Screen::truncated_text(&last), Vec::<String>::new());
        if gallery_dir().is_some() {
            screen.save("settings-appearance-pseudo", last);
        }
    }

    /// The same page in English shows every word too: the check that finds a label cut in a longer
    /// language also finds one cut in the language the interface is written in.
    #[test]
    fn the_appearance_page_shows_every_word_in_english() {
        use crate::i18n::Locale;
        use crate::ui::render_tests::Screen;
        let _theme = crate::ui::theme::RestoreDefaultTheme;
        let mut screen = Screen::new(WINDOW_SIZE - Vec2::new(SIDEBAR_WIDTH, -320.0));
        theme::apply(&screen.ctx, crate::ui::theme::AppTheme::Dark);
        let (_, last) = draw_appearance_page(&mut screen, Locale::ENGLISH);
        assert_eq!(Screen::truncated_text(&last), Vec::<String>::new());
    }

    /// Every watchlist and the portfolio's positions can be put in pages from Settings.
    #[test]
    fn each_long_list_is_put_in_pages_from_the_appearance_page() {
        use crate::model::pages::{ListPages, PageSettings, PagedList};
        use crate::ui::render_tests::Clicker;
        use crate::ui::settings::appearance;
        let ids = [1, 2];
        let mut lists = ListPages {
            watchlists: vec![
                (ids[0], "Favorites".into(), PageSettings::default()),
                (ids[1], "Tech".into(), PageSettings::paged(25)),
            ],
            positions: PageSettings::default(),
        };
        let mut clicker = Clicker::new(Vec2::new(600.0, 420.0));
        let mut asked = Vec::new();
        let mut body = |ui: &mut egui::Ui| {
            if let Some((list, pages)) = appearance::list_pages(ui, &lists) {
                match list {
                    PagedList::Positions => lists.positions = pages,
                    PagedList::Watchlist(id) => {
                        lists.watchlists.iter_mut().find(|l| l.0 == id).unwrap().2 = pages;
                    }
                }
                asked.push((list, pages));
            }
        };
        for _ in 0..3 {
            clicker.frame(vec![], &mut body);
        }
        clicker.click("Tech: 25 rows per page", &mut body);
        clicker.click_text("5", &mut body);
        clicker.click("Portfolio positions: Scrolling list", &mut body);
        clicker.save("settings-list-pages", &mut body);
        clicker.click_text("Pages", &mut body);
        clicker.frame(vec![], &mut body);
        assert_eq!(
            asked,
            [
                (PagedList::Watchlist(ids[1]), PageSettings::paged(5)),
                (PagedList::Positions, PageSettings::paged(10)),
            ]
        );
    }

    /// The switch for the name on charts asks for the other choice when clicked, once.
    #[test]
    fn the_name_on_charts_is_switched_from_the_appearance_page() {
        use crate::ui::render_tests::Clicker;
        let mut clicker = Clicker::new(Vec2::new(600.0, 200.0));
        let mut asked = Vec::new();
        let mut shown = false;
        let mut body = |ui: &mut egui::Ui| {
            if let Some(on) = crate::ui::settings::appearance::name_mark(ui, shown) {
                shown = on;
                asked.push(on);
            }
        };
        let name = format!(
            "Show the {} name on charts",
            crate::build_info::PICTURE_NAME
        );
        clicker.frame(Vec::new(), &mut body);
        for _ in 0..2 {
            clicker.frame(Vec::new(), &mut body);
        }
        clicker.click(&name, &mut body);
        clicker.click(&name, &mut body);
        assert_eq!(asked, [true, false]);
    }

    #[test]
    fn a_page_that_is_left_is_drawn_once_more_and_saves() {
        let ctx = egui::Context::default();
        let mut typed = kit::Autosave::typed_secret();
        let drawn = |from, to, typed: &mut kit::Autosave| {
            let mut seen = None;
            turn_page(&ctx, from, Some(to), |section| {
                seen = Some((section, typed.due(&ctx)));
            });
            seen.expect("a page")
        };
        use SettingsSection::{About, MarketData};
        let here = drawn(Some(MarketData), MarketData, &mut typed);
        assert_eq!(here, (MarketData, false), "still typing");
        let left = drawn(Some(MarketData), About, &mut typed);
        assert_eq!(left, (MarketData, true));
        assert_eq!(drawn(Some(About), About, &mut typed), (About, false));
        assert_eq!(drawn(None, About, &mut typed), (About, false));
    }

    /// One frame of the restart question, with `events` arriving in it.
    fn restart_question_frame(
        ctx: &egui::Context,
        state: &mut SettingsState,
        time: f64,
        events: Vec<egui::Event>,
    ) -> Vec<SettingsAction> {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(raw, |ui| ask_to_restart(ui.ctx(), state, &mut actions));
        // Nothing paints the textures this frame asked for.
        output.textures_delta.clear();
        actions
    }

    fn key_press(pressed: bool) -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn nothing_is_asked_until_a_language_is_picked() {
        let ctx = egui::Context::default();
        let mut state = SettingsState::default();
        for step in 0..3 {
            assert!(
                restart_question_frame(&ctx, &mut state, f64::from(step) * 0.1, vec![]).is_empty()
            );
        }
        assert!(!state.restart_prompt);
    }

    #[test]
    fn later_closes_the_question_and_asks_for_no_restart() {
        let ctx = egui::Context::default();
        let mut state = SettingsState {
            restart_prompt: true,
            ..SettingsState::default()
        };
        for step in 0..3 {
            let actions = restart_question_frame(&ctx, &mut state, f64::from(step) * 0.1, vec![]);
            assert!(actions.is_empty());
        }
        assert!(state.restart_prompt, "it waits for an answer");
        // Escape dismisses the dialog.
        let mut actions = restart_question_frame(&ctx, &mut state, 0.4, vec![key_press(true)]);
        actions.extend(restart_question_frame(
            &ctx,
            &mut state,
            0.5,
            vec![key_press(false)],
        ));
        assert!(actions.is_empty(), "{actions:?}");
        assert!(!state.restart_prompt);
    }

    #[test]
    fn restart_now_asks_the_host_to_restart() {
        let ctx = egui::Context::default();
        let mut state = SettingsState {
            restart_prompt: true,
            ..SettingsState::default()
        };
        for step in 0..3 {
            restart_question_frame(&ctx, &mut state, f64::from(step) * 0.1, vec![]);
        }
        let enter = |pressed| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut actions = restart_question_frame(&ctx, &mut state, 0.4, vec![enter(true)]);
        actions.extend(restart_question_frame(
            &ctx,
            &mut state,
            0.5,
            vec![enter(false)],
        ));
        assert!(
            matches!(actions.as_slice(), [SettingsAction::Restart]),
            "{actions:?}"
        );
        assert!(!state.restart_prompt);
    }

    /// The production navigation and pages, with synthetic state and no app services.
    #[test]
    #[ignore = "writes synthetic Settings windows for visual review"]
    fn settings_window_gallery() {
        use crate::i18n::Preference;
        use crate::model::tab::title::TabTitleStyle;
        use crate::ui::settings::app_themes::preview;
        let chart = preview::sample();
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::settings::appearance;
        use crate::ui::theme::{AppTheme, RestoreDefaultTheme};
        if gallery_dir().is_none() {
            return;
        }
        let _restore = RestoreDefaultTheme;
        for (look, mode) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            for (size, area) in [("desktop", WINDOW_SIZE), ("small", MIN_SIZE)] {
                for (zoom, scale) in [("100", 1.), ("150", 1.5)] {
                    let mut screen = Screen::new(area);
                    // Screen queues its own zoom for the first frame.
                    screen.run(Vec::new(), |_| {});
                    screen.ctx.set_pixels_per_point(scale);
                    theme::apply(&screen.ctx, mode);
                    let mut state = SettingsState::default();
                    let host = crate::host::app_theme::AppThemeHost::default();
                    host.set_mode(mode);
                    let mut snap = |state: &mut SettingsState, name: &str| {
                        let mut render = || {
                            screen.run(vec![], |ui| {
                                settings_frame(ui, state, |page, section, state| match section {
                                    SettingsSection::Shortcuts => super::super::shortcuts::page(
                                        page,
                                        &mut state.shortcuts,
                                        &mut Vec::new(),
                                    ),
                                    _ => super::super::app_themes::page(
                                        page,
                                        section,
                                        &mut state.app_themes,
                                        &host,
                                        |ui| {
                                            preview::show(ui, Some(&chart), TabTitleStyle::Full);
                                            ui.add_space(12.);
                                            appearance::workspace(
                                                ui,
                                                TabTitleStyle::Full,
                                                Preference::System,
                                                &mut Vec::new(),
                                            );
                                            appearance::list_pages(ui, &Default::default());
                                        },
                                    ),
                                });
                            })
                        };
                        for _ in 0..4 {
                            render();
                        }
                        let output = render();
                        screen.save(&format!("settings-{name}-{look}-{size}-{zoom}"), output);
                    };
                    snap(&mut state, "appearance");
                    state.open_section(SettingsSection::Shortcuts);
                    snap(&mut state, "shortcuts");
                    state.search.set_query("chart");
                    snap(&mut state, "search");
                    state.search.set_query("zzzunknownxxx");
                    snap(&mut state, "empty");
                    if area == MIN_SIZE {
                        state.search = search::Search::default();
                        state.search.menu = true;
                        snap(&mut state, "navigation");
                    }
                }
            }
        }
    }

    #[test]
    fn opening_search_flushes_a_pending_edit_once_and_escape_returns_to_the_page() {
        use crate::ui::render_tests::Clicker;
        use egui::{Event, Key, Modifiers};
        let mut screen = Clicker::new(MIN_SIZE);
        let mut state = SettingsState::default();
        state.open_section(SettingsSection::MarketData);
        let mut pending = kit::Autosave::typed_secret();
        let mut saved = Vec::new();
        let mut draw = |ui: &mut egui::Ui| {
            settings_frame(ui, &mut state, |page, section, _| {
                if pending.due(page.ctx()) {
                    saved.push(section);
                }
                page.label(section.title());
            })
        };
        screen.frame(vec![], &mut draw);
        screen.frame(
            vec![Event::Key {
                key: Key::F,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }],
            &mut draw,
        );
        screen.frame(vec![Event::Text("sticky mouse".into())], &mut draw);
        screen.frame(vec![], &mut draw);
        assert!(screen.words().iter().any(|word| word == "VSync"));
        screen.press_key(Key::Escape, &mut draw);
        assert!(screen.words().iter().any(|word| word == "Market Data"));
        assert_eq!(saved, [SettingsSection::MarketData]);
    }

    #[test]
    fn arrows_and_pointer_choose_real_results_in_a_compact_window() {
        use crate::ui::render_tests::Clicker;
        let mut screen = Clicker::new(MIN_SIZE);
        let mut state = SettingsState::default();
        state.search.set_query("forex history");
        let mut draw = |ui: &mut egui::Ui| {
            settings_frame(ui, &mut state, |page, section, _| {
                page.label(section.title());
            })
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click_text("Tiingo", &mut draw);
        assert_eq!(state.section, SettingsSection::MarketData);
        assert!(state.market_data.is_open(market_data::Service::Tiingo));
        state.search.set_query("forex");
        let mut draw = |ui: &mut egui::Ui| {
            settings_frame(ui, &mut state, |page, section, _| {
                page.label(section.title());
            })
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click_text("forex", &mut draw);
        assert_eq!(screen.chosen("dxFeed"), Some(false));
        screen.press_key(egui::Key::ArrowDown, &mut draw);
        assert_eq!(screen.chosen("dxFeed"), Some(true));
        screen.press_key(egui::Key::Enter, &mut draw);
        assert!(state.market_data.is_open(market_data::Service::DxFeed));
    }

    #[test]
    fn enter_opens_custom_sources_with_the_destination_input_ready() {
        use crate::ui::render_tests::Clicker;
        use egui::{Event, Key, Modifiers};
        let mut screen = Clicker::new(MIN_SIZE);
        let mut state = SettingsState::default();
        let mut shown = false;
        let mut draw = |ui: &mut egui::Ui| {
            // The host reads the source list only for pages that use it, before drawing.
            let sources_loaded = matches!(
                state.section,
                SettingsSection::MarketData | SettingsSection::DataSources
            );
            settings_frame(ui, &mut state, |_, page, _| {
                if page == SettingsSection::DataSources {
                    assert!(
                        sources_loaded,
                        "a stale empty list would hide the Add button"
                    );
                    shown = true;
                }
            });
        };
        screen.frame(vec![], &mut draw);
        screen.frame(
            vec![Event::Key {
                key: Key::F,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            }],
            &mut draw,
        );
        screen.frame(vec![Event::Text(tr!("Add a source").into())], &mut draw);
        screen.frame(vec![], &mut draw);
        assert!(
            screen
                .words()
                .iter()
                .any(|word| word == SettingsSection::DataSources.title())
        );
        screen.press_key(Key::Enter, &mut draw);
        assert_eq!(state.section, SettingsSection::DataSources);
        assert!(shown);
    }

    #[test]
    fn a_short_sidebar_can_scroll_to_and_open_about() {
        use crate::ui::render_tests::Clicker;
        let mut state = SettingsState::default();
        let mut clicker = Clicker::new(Vec2::new(SIDEBAR_WIDTH, 320.0));
        let mut side = |ui: &mut egui::Ui| sidebar(ui, &mut state);
        clicker.frame(vec![], &mut side);
        clicker.frame(
            vec![
                egui::Event::PointerMoved(Pos2::new(60., 200.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -900.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                    source: egui::MouseWheelSource::Unknown,
                },
            ],
            &mut side,
        );
        for _ in 0..5 {
            clicker.frame(vec![], &mut side);
        }
        clicker.click_text("About", &mut side);
        assert_eq!(state.section, SettingsSection::About);
    }

    #[test]
    fn find_settings_opens_the_mouse_fix_by_plain_words() {
        use crate::ui::render_tests::Clicker;
        let mut state = SettingsState::default();
        let mut clicker = Clicker::new(Vec2::new(SIDEBAR_WIDTH, 400.0));
        let mut side = |ui: &mut egui::Ui| sidebar(ui, &mut state);
        clicker.frame(vec![], &mut side);
        assert_eq!(clicker.chosen("Appearance"), Some(true));
        clicker.frame(
            vec![egui::Event::Key {
                key: egui::Key::F,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            &mut side,
        );
        clicker.frame(vec![egui::Event::Text("sticky mouse".into())], &mut side);
        clicker.press_key(egui::Key::Enter, &mut side);
        assert_eq!(clicker.chosen("Graphics"), Some(true));
        assert_eq!(clicker.chosen("Appearance"), Some(false));
        assert_eq!(state.section, SettingsSection::Graphics);
    }

    #[test]
    fn find_settings_can_cancel_and_then_reveal_the_matching_provider() {
        use crate::ui::render_tests::Clicker;
        let mut state = SettingsState::default();
        let mut clicker = Clicker::new(Vec2::new(SIDEBAR_WIDTH, 400.0));
        let mut side = |ui: &mut egui::Ui| sidebar(ui, &mut state);
        let find = egui::Event::Key {
            key: egui::Key::K,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        clicker.frame(vec![], &mut side);
        clicker.frame(vec![find.clone()], &mut side);
        clicker.frame(vec![egui::Event::Text("Alpaca".into())], &mut side);
        clicker.press_key(egui::Key::Escape, &mut side);
        clicker.frame(vec![find], &mut side);
        clicker.frame(vec![egui::Event::Text("forex history".into())], &mut side);
        clicker.press_key(egui::Key::Enter, &mut side);
        assert_eq!(state.section, SettingsSection::MarketData);
        assert!(state.market_data.is_open(market_data::Service::Tiingo));
        assert!(!state.market_data.is_open(market_data::Service::Alpaca));
    }

    #[test]
    fn sections_have_unique_keys_and_open_on_appearance() {
        let keys: std::collections::HashSet<_> = SettingsSection::ALL
            .iter()
            .map(|section| section.key())
            .collect();
        assert_eq!(keys.len(), SettingsSection::ALL.len());
        // Swift opens Settings on Appearance, first in the sidebar.
        assert_eq!(SettingsSection::default(), SettingsSection::Appearance);
        assert_eq!(SettingsSection::ALL[0], SettingsSection::Appearance);
        assert_eq!(SettingsSection::Webhooks.title(), "Webhooks");
        assert_eq!(SettingsSection::Storage.title(), "Storage");
        // Storage sits before About, which stays last.
        assert_eq!(
            SettingsSection::ALL[SettingsSection::ALL.len() - 1],
            SettingsSection::About
        );
        let tints: std::collections::HashSet<_> = SettingsSection::ALL
            .iter()
            .map(|section| section.tint())
            .collect();
        assert_eq!(
            tints.len(),
            SettingsSection::ALL.len(),
            "each badge is distinct"
        );
        assert_ne!(
            SettingsSection::Notifications.tint(),
            SettingsSection::Webhooks.tint()
        );
    }

    #[test]
    fn provider_lines_say_why_or_that_all_is_well() {
        assert_eq!(provider_label(Some("Rate limited"), true), "Rate limited");
        assert_eq!(provider_label(None, true), "Healthy");
        assert_eq!(provider_label(None, false), "Waiting for data");
        assert_eq!(gaps_title(1), "1 unreconciled data gap");
        assert_eq!(gaps_title(3), "3 unreconciled data gaps");
    }

    #[test]
    fn each_switch_changes_only_its_own_setting() {
        let base = AlertNotificationSettings::default();
        for switch in NotificationSwitch::ALL {
            assert!(switch.get(&base), "{} starts on", switch.title());
            let off = switch.set(&base, false);
            assert!(!switch.get(&off));
            let others_on = NotificationSwitch::ALL
                .iter()
                .filter(|other| **other != switch)
                .all(|other| other.get(&off));
            assert!(
                others_on,
                "turning {} off touched another switch",
                switch.title()
            );
            assert_eq!(switch.set(&off, true), base);
        }
        assert!(NotificationSwitch::Delivery.hint().contains("armed alerts"));
        assert_eq!(
            NotificationSwitch::MacosNotifications.title(),
            if cfg!(windows) {
                "Windows Notifications"
            } else {
                "macOS Notifications"
            }
        );
        assert_eq!(
            NotificationSwitch::available()
                .any(|switch| switch == NotificationSwitch::MacosNotifications),
            platform::has_desktop_notifications()
        );
    }

    /// The AI page with the Claude subscription card: off, on, and not signed in.
    #[test]
    fn the_ai_page_offers_the_claude_subscription() {
        use crate::service::doji::claude::Status;
        use crate::service::llm::prefs::AiPrefs;
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::settings::ai::{self, AiSettingsInput, DojiEngine};
        use crate::ui::theme::AppTheme;
        let _theme = crate::ui::theme::RestoreDefaultTheme;
        let ready = Status::Ready {
            path: "/usr/local/bin/claude".into(),
            version: (2, 1, 332),
        };
        for (name, status, app_theme) in [
            ("off", ready.clone(), AppTheme::Dark),
            ("on", ready, AppTheme::Light),
            ("missing", Status::Missing, AppTheme::Dark),
        ] {
            let mut screen = Screen::new(WINDOW_SIZE - Vec2::new(SIDEBAR_WIDTH, 0.0));
            theme::apply(&screen.ctx, app_theme);
            let prefs = AiPrefs {
                claude_code: name != "off",
                ..AiPrefs::default()
            };
            let mut state = ai::AiSettingsState::default();
            let input = AiSettingsInput {
                prefs: &prefs,
                doji_always_allow: false,
                doji: Some(DojiEngine {
                    status,
                    busy: false,
                }),
            };
            let mut actions = Vec::new();
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(Vec::new(), |ui| {
                    let mut page = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                    page_shell(&mut page, SettingsSection::Ai, "AI", |ui| {
                        ai::body(ui, &mut state, &input, &mut actions)
                    });
                }));
            }
            let words = Screen::words(last.as_ref().expect("a frame"));
            assert!(words.iter().any(|text| text == "Check Claude Code"));
            assert_eq!(
                words.iter().any(|text| text == "Get Claude Code"),
                name == "missing",
                "{words:?}"
            );
            if gallery_dir().is_some() {
                screen.save(
                    &format!("settings-ai-claude-{name}"),
                    last.expect("a frame"),
                );
            }
        }
    }

    #[test]
    fn overlay_closes_via_close_button_in_wide_and_narrow_windows() {
        use crate::ui::render_tests::Clicker;
        use std::cell::Cell;
        for size in [Vec2::new(1280.0, 800.0), Vec2::new(460.0, 680.0)] {
            let mut state = SettingsState::default();
            let closed = Cell::new(false);
            let mut clicker = Clicker::new(size);
            let mut frame = |ui: &mut egui::Ui| {
                let (_, done) = show_overlay_with(ui.ctx(), &mut state, |page, section, _, _| {
                    page_shell(page, section, "Subtitle", |_| {});
                });
                if done {
                    closed.set(true);
                }
            };
            // Let DPI scale and modal layout settle before clicking.
            for _ in 0..3 {
                clicker.frame(vec![], &mut frame);
            }
            assert!(!closed.get(), "overlay starts open at {size:?}");
            clicker.click("Close", &mut frame);
            clicker.frame(vec![], &mut frame);
            assert!(
                closed.get(),
                "clicking Close dismisses Settings overlay at {size:?}"
            );
        }
    }

    #[test]
    fn overlay_flushes_autosave_secret_before_closing() {
        use crate::ui::render_tests::Clicker;
        use std::cell::Cell;
        let mut state = SettingsState::default();
        let mut autosave = kit::Autosave::typed_secret();
        let flushed = Cell::new(false);
        let closed = Cell::new(false);
        let mut clicker = Clicker::new(Vec2::new(1280.0, 800.0));
        let mut frame = |ui: &mut egui::Ui| {
            if closed.get() {
                return;
            }
            let (_, done) = show_overlay_with(ui.ctx(), &mut state, |page, section, _, _| {
                page_shell(page, section, "Subtitle", |ui| {
                    if autosave.due(ui.ctx()) {
                        flushed.set(true);
                    }
                });
            });
            if done {
                assert!(
                    flushed.get(),
                    "autosave must flush during the kit::last_look leaving frame"
                );
                closed.set(true);
            }
        };
        for _ in 0..3 {
            clicker.frame(vec![], &mut frame);
        }
        assert!(!flushed.get() && !closed.get());
        clicker.click("Close", &mut frame);
        clicker.frame(vec![], &mut frame);
        assert!(flushed.get(), "closing Settings flushes pending secret edits");
        assert!(closed.get());
    }

    #[test]
    fn overlay_escape_dismisses_in_layers_before_closing_settings() {
        use crate::ui::render_tests::Clicker;
        let mut state = SettingsState::default();
        state.section = SettingsSection::Shortcuts;
        state.shortcuts.start_reset_prompt();
        let mut closed = false;
        let mut clicker = Clicker::new(Vec2::new(1280.0, 800.0));
        let run = |clicker: &mut Clicker,
                   state: &mut SettingsState,
                   closed: &mut bool,
                   events: Vec<egui::Event>| {
            clicker.frame(events, &mut |ui| {
                if *closed {
                    return;
                }
                let (_, done) = show_overlay_with(ui.ctx(), state, |page, section, state, out| {
                    if section == SettingsSection::Shortcuts {
                        super::super::shortcuts::page(page, &mut state.shortcuts, out);
                    } else {
                        page_shell(page, section, "Subtitle", |_| {});
                    }
                });
                *closed |= done;
            });
        };
        let press_esc = |clicker: &mut Clicker, state: &mut SettingsState, closed: &mut bool| {
            clicker.press_key(egui::Key::Escape, &mut |ui| {
                if *closed {
                    return;
                }
                let (_, done) = show_overlay_with(ui.ctx(), state, |page, section, state, out| {
                    if section == SettingsSection::Shortcuts {
                        super::super::shortcuts::page(page, &mut state.shortcuts, out);
                    } else {
                        page_shell(page, section, "Subtitle", |_| {});
                    }
                });
                *closed |= done;
            });
        };

        for _ in 0..3 {
            run(&mut clicker, &mut state, &mut closed, vec![]);
        }
        // Layer 1: shortcut capture consumes Esc and keeps Settings open.
        assert!(state.shortcuts.capturing());
        press_esc(&mut clicker, &mut state, &mut closed);
        assert!(!state.shortcuts.capturing());
        assert!(!closed, "Esc during shortcut capture must not close Settings");

        // Layer 2: active search consumes Esc and keeps Settings open.
        state.search.set_query("Appearance");
        run(&mut clicker, &mut state, &mut closed, vec![]);
        assert!(state.search.active());
        press_esc(&mut clicker, &mut state, &mut closed);
        assert!(!state.search.active());
        assert!(!closed, "Esc while search is active must not close Settings");

        // Layer 3: sub-modal (restart prompt) consumes Esc and keeps Settings open.
        state.restart_prompt = true;
        run(&mut clicker, &mut state, &mut closed, vec![]);
        run(&mut clicker, &mut state, &mut closed, vec![]);
        press_esc(&mut clicker, &mut state, &mut closed);
        assert!(!state.restart_prompt);
        assert!(!closed, "Esc on a sub-modal must not close Settings");

        // Layer 4: with nothing else on top, Esc closes Settings after its flush frame.
        press_esc(&mut clicker, &mut state, &mut closed);
        run(&mut clicker, &mut state, &mut closed, vec![]);
        assert!(closed, "Esc now closes Settings itself");
    }

    #[test]
    fn overlay_backdrop_click_waits_for_sub_modals_and_popups() {
        use crate::ui::render_tests::Clicker;
        let mut state = SettingsState::default();
        let mut closed = false;
        let mut clicker = Clicker::new(Vec2::new(1280.0, 800.0));
        let draw_step = |ui: &mut egui::Ui, state: &mut SettingsState, closed: &mut bool| {
            if *closed {
                return;
            }
            let (_, done) = show_overlay_with(ui.ctx(), state, |page, section, _, _| {
                page_shell(page, section, "Subtitle", |ui| {
                    let trigger = ui.button("Menu");
                    let popup = egui::Popup::menu(&trigger)
                        .open_memory(trigger.clicked().then_some(egui::SetOpenCommand::Toggle));
                    let _ = kit::show_popup(&trigger, popup, |ui| {
                        ui.label("Choice");
                    });
                });
            });
            *closed |= done;
        };

        for _ in 0..3 {
            clicker.frame(vec![], &mut |ui| draw_step(ui, &mut state, &mut closed));
        }

        // Sub-modal on top: backdrop click must not dismiss Settings.
        state.restart_prompt = true;
        clicker.frame(vec![], &mut |ui| draw_step(ui, &mut state, &mut closed));
        clicker.frame(vec![], &mut |ui| draw_step(ui, &mut state, &mut closed));
        clicker.click_at(Pos2::new(8.0, 8.0), &mut |ui| {
            draw_step(ui, &mut state, &mut closed);
        });
        assert!(
            !closed,
            "backdrop click under a sub-modal must not close Settings"
        );
        state.restart_prompt = false;
        clicker.frame(vec![], &mut |ui| draw_step(ui, &mut state, &mut closed));

        // Open popup inside Settings: backdrop click closes the popup, not Settings.
        clicker.click("Menu", &mut |ui| draw_step(ui, &mut state, &mut closed));
        clicker.click_at(Pos2::new(8.0, 8.0), &mut |ui| {
            draw_step(ui, &mut state, &mut closed);
        });
        assert!(
            !closed,
            "backdrop click while a popup is open must not close Settings"
        );

        // Now Settings is the sole top modal with no popup: backdrop click closes it.
        clicker.click_at(Pos2::new(8.0, 8.0), &mut |ui| {
            draw_step(ui, &mut state, &mut closed);
        });
        clicker.frame(vec![], &mut |ui| draw_step(ui, &mut state, &mut closed));
        assert!(
            closed,
            "backdrop click closes Settings when nothing sits above it"
        );
    }

    #[test]
    fn overlay_reopening_after_interrupted_close_does_not_auto_close() {
        use crate::ui::render_tests::Clicker;
        let mut state = SettingsState::default();
        let mut clicker = Clicker::new(Vec2::new(1280.0, 800.0));
        let draw = |ui: &mut egui::Ui, state: &mut SettingsState| {
            show_overlay_with(ui.ctx(), state, |page, section, _, _| {
                page_shell(page, section, "Subtitle", |_| {});
            })
            .1
        };
        let mut closed = false;
        for _ in 0..3 {
            clicker.frame(vec![], &mut |ui| {
                closed |= draw(ui, &mut state);
            });
        }
        assert!(!closed);
        // Simulate starting a close on Window A, then reopening/moving before the next frame.
        state.closing = true;
        state.open_section(SettingsSection::Webhooks);
        assert!(!state.closing, "opening a section clears any pending close");
        clicker.frame(vec![], &mut |ui| {
            closed |= draw(ui, &mut state);
        });
        assert!(
            !closed,
            "reopened Settings must stay open instead of closing on frame 1"
        );
    }
}
