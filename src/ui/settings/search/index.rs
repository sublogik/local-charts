//! The catalogue contains only labels, descriptions and command bindings. Never build
//! it by walking a form or copying a rendered page: those can hold account details.
use super::{Hit, Target, words};
use crate::i18n::tr;
use crate::ui::settings::{market_data::Service, window::SettingsSection as Page};
use crate::ui::shortcut::custom;

pub(super) fn find(query: &str) -> Vec<Hit> {
    find_for_build(query, crate::paths::PERSONAL)
}

pub(super) fn find_for_build(query: &str, personal: bool) -> Vec<Hit> {
    let query = words(query);
    let mut hits = Vec::new();
    if query.is_empty() {
        return Vec::new();
    }
    for page in Page::visible() {
        let mut add = |title: &'static str, aliases: &str, target: Target| {
            let name = words(title);
            let terms = format!("{name} {} {}", words(page.title()), words(aliases));
            if !query.split_whitespace().all(|word| {
                if word.chars().count() == 1 && word.is_ascii() {
                    terms.split_whitespace().any(|part| part == word)
                } else {
                    terms.contains(word)
                }
            }) {
                return;
            }
            let rank = if name == query {
                0
            } else if name.contains(&query) {
                1
            } else {
                2
            };
            hits.push((
                rank,
                Hit {
                    page,
                    title,
                    target,
                },
            ));
        };
        add(page.title(), page.key(), Target::Page);
        if page == Page::Shortcuts {
            for entry in custom::entries() {
                let label = entry.shortcut.label();
                add(
                    entry.title,
                    &format!("{} {}", entry.group, label),
                    Target::Command(label),
                );
            }
            continue;
        }
        if page == Page::MarketData {
            for provider in Service::ALL {
                let extra = match provider {
                    Service::Ibkr => "ibkr gateway tws flex account reader",
                    Service::Schwab => "redirect reconnect app secret",
                    Service::SecEdgar => "contact email filings dividend",
                    Service::Alpaca => "sign in login secret",
                    Service::Oanda => "environment account token",
                    Service::DxFeed => "demo socket token dxlink",
                    Service::Tiingo => "background history usage remove",
                    _ => "",
                };
                add(
                    provider.title(),
                    &format!("{} {} {extra}", provider.summary(), tr!("API Key")),
                    Target::Provider(provider),
                );
            }
            let ibkr = Service::Ibkr.title();
            add(
                tr!("Where the program listens"),
                &format!(
                    "{ibkr} ibkr gateway tws host reserve reserved quote lines test connection {} {} {} {}",
                    tr!("Computer"),
                    tr!("Port"),
                    tr!("Reserve quote lines"),
                    tr!("Test Connection")
                ),
                Target::ProviderHeading(Service::Ibkr),
            );
            add(
                super::super::ibkr_desktop::TITLE,
                &format!(
                    "{ibkr} local api server certificate file port access token {} {} {}",
                    tr!("Certificate file"),
                    tr!("Port"),
                    tr!("Access token")
                ),
                Target::ProviderHeading(Service::Ibkr),
            );
            add(
                tr!("Keep chart previews on this device"),
                &format!("{ibkr} ibkr charts cache retention recent candles expire"),
                Target::ProviderHeading(Service::Ibkr),
            );
            continue;
        }
        let mut topic = |title: &'static str, heading: &'static str, aliases: &str| {
            add(title, aliases, Target::Heading(heading))
        };
        match page {
            Page::Appearance => {
                topic(
                    tr!("Theme"),
                    tr!("Theme"),
                    &format!(
                        "{} {} {} {} {} app theme colors colours light dark system automatic custom duplicate edit import export reset",
                        tr!("Dark"),
                        tr!("Light"),
                        tr!("Automatic"),
                        tr!("Create Theme"),
                        tr!("Duplicate & Customize")
                    ),
                );
                topic(
                    tr!("Tabs"),
                    tr!("Tabs"),
                    "tab title layout name symbol price",
                );
                topic(
                    tr!("Chart time zone"),
                    tr!("Time zone"),
                    "timezone clock utc fixed offset local time",
                );
                topic(
                    tr!("Watermark"),
                    tr!("Charts"),
                    "chart name logo icon brand hide",
                );
                topic(
                    tr!("Daily change"),
                    tr!("Watchlist"),
                    "watchlist percentage previous close session",
                );
                topic(
                    tr!("Interface language"),
                    tr!("Language"),
                    "translation locale restart",
                );
                topic(
                    tr!("Sidebar appearance"),
                    tr!("Sidebar appearance"),
                    "watchlist sidebar presets colors colours style",
                );
                topic(
                    tr!("Long lists"),
                    tr!("Long lists"),
                    "watchlist portfolio positions pages rows scrolling pagination",
                );
            }
            Page::Shortcuts | Page::MarketData => unreachable!(),
            Page::PineStudio => {
                topic(
                    tr!("Editor Theme"),
                    tr!("Editor Theme"),
                    "code editor syntax colors colours dark light customize import export theme",
                );
                topic(
                    tr!("Font size"),
                    tr!("Typography"),
                    &format!(
                        "{} {} fonts code text smaller bigger editor line spacing height typography",
                        tr!("Font"),
                        tr!("Line height")
                    ),
                );
                topic(
                    tr!("Live Preview"),
                    tr!("Live Preview"),
                    "editor script preview chart",
                );
            }
            Page::Notifications => {
                topic(
                    tr!("Price Alert Delivery"),
                    tr!("Delivery"),
                    "script alerts notifications enable disable blocked",
                );
                topic(
                    tr!("Sound"),
                    tr!("Delivery"),
                    "mute noise silent alert sounds",
                );
                topic(
                    tr!("In-App Banners"),
                    tr!("Delivery"),
                    "desktop notifications popup",
                );
                topic(
                    tr!("Fill sound"),
                    tr!("Paper trading"),
                    "paper orders fills mute",
                );
                if crate::platform::has_desktop_notifications() {
                    topic(
                        crate::platform::desktop_notifications_title(),
                        tr!("Delivery"),
                        "desktop notifications permission system",
                    );
                }
                if crate::platform::has_system_notifications() {
                    topic(
                        tr!("Background agent"),
                        tr!("Background agent"),
                        "background service heartbeat gaps registration permission system notifications",
                    );
                }
            }
            Page::Snapshots => {
                topic(
                    tr!("Resolution"),
                    tr!("Images"),
                    "chart image quality screenshots size scale",
                );
                topic(
                    tr!("Include orders, executions and positions in snapshots"),
                    tr!("Images"),
                    "privacy hide trades trading overlay",
                );
                topic(
                    tr!("Hosting"),
                    tr!("Hosting"),
                    "upload image share link host api key retention endpoint",
                );
                topic(
                    tr!("Approved destinations"),
                    tr!("Privacy"),
                    "privacy forget revoke",
                );
            }
            Page::Graphics => {
                topic(
                    tr!("VSync"),
                    tr!("Mouse and display"),
                    &format!(
                        "sticky mouse lag slow jerky tearing cursor stutter refresh rate {}",
                        tr!(
                            "If the mouse feels sticky inside Local Charts, try turning VSync off."
                        )
                    ),
                );
                topic(
                    tr!("Buffering"),
                    tr!("Feel"),
                    "frame queue double triple smoother snappy",
                );
                if crate::graphics::prefs::BackendChoice::selectable().len() > 1 {
                    topic(
                        tr!("Graphics API"),
                        tr!("Graphics API"),
                        "backend vulkan directx restart",
                    );
                }
                topic(
                    tr!("GPU"),
                    tr!("This computer"),
                    "adapter current renderer video card",
                );
            }
            Page::Brokers => {
                topic(
                    tr!("Paper trading"),
                    tr!("Paper trading"),
                    "practice simulated account fill sound",
                );
                topic(
                    tr!("Access"),
                    tr!("Access"),
                    "broker account api key permissions trade venue environment region connect disconnect remove",
                );
                topic(
                    tr!("Trading"),
                    tr!("Trading"),
                    "order confirmation limit cancel quantity spend market buy working orders on charts",
                );
            }
            Page::MetaTrader => {
                topic(tr!("Terminal"), tr!("Terminal"), "mt5 read markets");
                topic(
                    tr!("Broker clock"),
                    tr!("Data"),
                    "mt5 server time zone offset",
                );
                topic(tr!("Traded volume"), tr!("Data"), "mt5 chart prices");
                topic(
                    tr!("Keep candles on this computer"),
                    tr!("Advanced"),
                    "mt5 recent first history offline cache",
                );
            }
            Page::DataSources => {
                topic(
                    tr!("Add a source"),
                    tr!("Add a source"),
                    &format!(
                        "{} csv parquet json web api rest stream websocket database sql postgresql sqlite local push token import series",
                        super::super::data_sources::search_terms()
                    ),
                );
                topic(
                    tr!("Details"),
                    tr!("Details"),
                    "inspect history gaps edit retry refresh reconnect export duplicate remove clear",
                );
            }
            Page::Webhooks => topic(
                tr!("Endpoints"),
                tr!("Endpoints"),
                "alert destination url method secret token headers request test delivery",
            ),
            Page::Network => {
                topic(
                    tr!("Proxy"),
                    tr!("Proxy"),
                    "internet access automatic system manual off vpn direct route",
                );
                topic(
                    tr!("Server"),
                    tr!("Server"),
                    &format!(
                        "proxy manual protocol socks5 http address {} {}",
                        tr!("Host"),
                        tr!("Port")
                    ),
                );
                topic(
                    tr!("Sign in"),
                    tr!("Sign in"),
                    &format!(
                        "proxy manual login username password {} {} {}",
                        tr!("User name"),
                        tr!("Replace password"),
                        tr!("Remove password")
                    ),
                );
                topic(
                    tr!("Skip the proxy"),
                    tr!("Skip the proxy"),
                    &format!(
                        "proxy bypass exceptions hosts local no_proxy {}",
                        tr!("Hosts that connect directly")
                    ),
                );
                topic(
                    tr!("DNS over HTTPS"),
                    tr!("DNS over HTTPS"),
                    "doh server lookup name resolution connection test",
                );
            }
            Page::PhoneLink => {
                topic(
                    tr!("Phone link"),
                    tr!("Phone link"),
                    &format!(
                        "android mobile gateway charts {}",
                        tr!("Let my phone read charts here")
                    ),
                );
                topic(
                    tr!("Networks"),
                    tr!("Networks"),
                    "android wifi private network lan tailscale",
                );
                topic(
                    tr!("Phones"),
                    tr!("Phones"),
                    &format!(
                        "android devices pairing qr code remove disconnect {}",
                        tr!("Add phone")
                    ),
                );
                topic(
                    tr!("Identity"),
                    tr!("Identity"),
                    &format!("android identity reset {}", tr!("Make a new identity…")),
                );
                topic(
                    tr!("If your phone cannot connect"),
                    tr!("If your phone cannot connect"),
                    "troubleshoot firewall port",
                );
            }
            Page::Sync => {
                if crate::platform::has_device_sync() {
                    topic(
                        tr!("Pair devices"),
                        tr!("Pair devices"),
                        "device sync join pairing code",
                    );
                    topic(
                        tr!("Pair another device"),
                        tr!("Pair another device"),
                        &format!("copy pairing code {}", tr!("Copy pairing code")),
                    );
                    // The live status card is headed by the device or destination.
                    topic(
                        tr!("Status"),
                        page.title(),
                        &format!(
                            "last exchange sync now pause resume unpair pending removals review {} {} {} {}",
                            tr!("Sync now"),
                            tr!("Pause sync"),
                            tr!("Resume sync"),
                            tr!("Remove pairing"),
                        ),
                    );
                    topic(
                        tr!("Conflicting changes"),
                        tr!("Conflicting changes"),
                        "conflicts review copies",
                    );
                } else {
                    topic(
                        tr!("Status"),
                        tr!("Status"),
                        "last sync now pending removals review",
                    );
                    let conflicts = super::super::sync::icloud_conflicts_title();
                    topic(conflicts, conflicts, "icloud conflicts review copies");
                    topic(
                        tr!("Delete iCloud data"),
                        tr!("Delete iCloud data"),
                        "remove cloud data recovery",
                    );
                }
                topic(
                    tr!("What syncs"),
                    tr!("What syncs"),
                    &format!(
                        "{} {} {} watchlists layouts drawings templates categories",
                        tr!("Watchlist"),
                        tr!("Layouts"),
                        tr!("Templates")
                    ),
                );
            }
            Page::Ai => {
                topic(
                    tr!("Claude subscription"),
                    tr!("Claude subscription"),
                    "doji code check",
                );
                topic(tr!("Provider"), tr!("Provider"), "doji llm ai server");
                topic(
                    tr!("API access"),
                    tr!("API access"),
                    "doji api key endpoint base url",
                );
                topic(tr!("Model"), tr!("Model"), "doji language model refresh");
                topic(
                    tr!("Permissions"),
                    tr!("Permissions"),
                    "doji confirm changes edits",
                );
                topic(
                    tr!("Clear saved conversations"),
                    tr!("Conversations"),
                    "doji privacy remove delete chat history",
                );
            }
            Page::Mcp => {
                topic(
                    tr!("MCP Server"),
                    tr!("MCP Server"),
                    "enable address port endpoint status connection",
                );
                topic(
                    tr!("Security"),
                    tr!("Security"),
                    "approval authentication rights permissions remote access certificate fingerprint",
                );
                topic(
                    tr!("Credentials"),
                    tr!("Credentials"),
                    "generate token copy reset",
                );
                topic(
                    tr!("Clients"),
                    tr!("Clients"),
                    "approved connected remote ip ranges revoke",
                );
            }
            Page::Storage => {
                topic(
                    tr!("Saved on this computer"),
                    tr!("Saved on this computer"),
                    "disk space cache size location files logos lookups reveal",
                );
                topic(
                    tr!("Clear cache"),
                    tr!("Clear cache"),
                    "free disk space storage delete clean up",
                );
            }
            Page::About => {
                topic(
                    tr!("Build Info"),
                    tr!("Build Info"),
                    "version date copy documentation project links",
                );
                topic(tr!("License"), tr!("License"), "licence gpl");
                topic(
                    tr!("Setup Assistant"),
                    tr!("Setup Assistant"),
                    "first start reopen welcome guide setup wizard",
                );
                if personal {
                    topic(
                        tr!("Settings backup"),
                        tr!("Settings backup"),
                        &format!(
                            "{} {} {} export import preferences template restore undo",
                            tr!("Export settings"),
                            tr!("Import settings"),
                            tr!("Undo"),
                        ),
                    );
                    topic(
                        tr!("Updates"),
                        tr!("Updates"),
                        &format!(
                            "{} {} {} {} {} {} {} check interval cadence daily live automatic download install restart",
                            tr!("Check GitHub in the background"),
                            tr!("Download updates automatically"),
                            tr!("Install updates when I exit"),
                            tr!("Restart to update"),
                            tr!("Check for Updates…"),
                            tr!("View Release"),
                            tr!("Release Notes"),
                        ),
                    );
                } else {
                    topic(
                        tr!("Release Notes"),
                        tr!("Updates"),
                        "check for updates version release channel new automatic download restart install",
                    );
                }
            }
        }
    }
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, hit)| hit).collect()
}
