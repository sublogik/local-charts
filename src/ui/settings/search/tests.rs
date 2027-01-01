use super::*;
use crate::i18n::{Locale, with_locale};
use crate::ui::{settings::window::SettingsSection as Page, shortcut::custom};

#[test]
fn the_index_follows_the_platform_languages_and_real_commands() {
    for locale in Locale::selectable().into_iter().filter(|l| l.is_natural()) {
        with_locale(locale, || {
            for page in Page::ALL {
                let visible = Page::visible().any(|s| s == page);
                let found = index::find(page.title())
                    .iter()
                    .any(|hit| hit.page == page && matches!(hit.target, Target::Page));
                assert_eq!(visible, found, "{page:?} in {}", locale.tag());
            }
            assert_eq!(
                index::find(tr!("Chart time zone"))[0].page,
                Page::Appearance
            );
        });
    }
    for service in Service::ALL {
        assert!(
            index::find(service.title())
                .iter()
                .any(|hit| matches!(hit.target, Target::Provider(s) if s == service))
        );
    }
    for command in custom::entries() {
        assert!(
            index::find(command.title)
                .iter()
                .any(|hit| hit.title == command.title && matches!(hit.target, Target::Command(_)))
        );
    }
}

#[test]
fn search_understands_shortcut_names_words_and_provider_descriptions() {
    for (words, expected) in [
        ("mouse sticky", "VSync"),
        ("smaller text", "Font size"),
        ("US stocks", "Alpaca"),
        ("watermark", "Watermark"),
        ("disk space", "Saved on this computer"),
        ("DNS", "DNS over HTTPS"),
    ] {
        assert_eq!(index::find(words)[0].title, expected);
    }
    let command = crate::ui::shortcut::SNAPSHOT_COPY_IMAGE.label();
    let hits = index::find(&command.replace('+', " "));
    assert!(hits.iter().any(|hit| hit.title == "Copy selected chart"));
    assert!(index::find("   ").is_empty());
    assert!(index::find("zzzunknownxxx").is_empty());
}

#[test]
fn external_links_leave_search_including_a_previous_no_match() {
    let mut state = SettingsState::default();
    state.search.set_query("zzzunknownxxx");
    state.open_section(Page::Network);
    assert!(!state.search.active());
    assert_eq!(state.section, Page::Network);
}

#[test]
fn finding_a_control_inside_interactive_brokers_opens_the_card_at_that_control() {
    let ctx = egui::Context::default();
    for (query, heading) in [
        (
            "keep chart previews",
            tr!("Keep chart previews on this device"),
        ),
        ("IBKR Desktop", "IBKR Desktop"),
        ("IBKR certificate file", "IBKR Desktop"),
    ] {
        let mut state = SettingsState::default();
        state.search.set_query(query);
        assert!(!state.search.hits.is_empty(), "{query}");
        let mut output = ctx.run_ui(Default::default(), |ui| {
            state.choose(ui, 0);
        });
        output.textures_delta.clear();
        assert_eq!(state.section, Page::MarketData, "{query}");
        assert!(state.market_data.is_open(Service::Ibkr), "{query}");
        assert_eq!(state.search.heading, Some(heading), "{query}");
    }
}

#[test]
fn watchlist_sidebar_presets_are_searchable_from_appearance() {
    for query in ["watchlist sidebar preset", tr!("Sidebar appearance")] {
        let hits = index::find(query);
        assert!(hits.iter().any(|hit|
            hit.page == Page::Appearance
            && matches!(hit.target, Target::Heading(title) if title == tr!("Sidebar appearance"))
        ), "{query}");
    }
}

#[test]
fn backup_and_update_results_lead_to_their_actual_about_cards() {
    for (personal, query, heading) in [
        (true, tr!("Settings backup"), tr!("Settings backup")),
        (true, "export preferences", tr!("Settings backup")),
        (true, tr!("Download updates automatically"), tr!("Updates")),
        (true, tr!("View Release"), tr!("Updates")),
        (false, tr!("Release Notes"), tr!("Updates")),
    ] {
        let hits = index::find_for_build(query, personal);
        assert!(!hits.is_empty(), "{query}");
        assert_eq!(hits[0].page, Page::About, "{query}");
        assert!(
            matches!(hits[0].target, Target::Heading(title) if title == heading),
            "{query}"
        );
    }
    assert!(
        !index::find_for_build(tr!("Settings backup"), false)
            .iter()
            .any(|hit| hit.title == tr!("Settings backup"))
    );
}

fn check_target(query: &str, page: Page, heading: &'static str) {
    let hits = index::find(query);
    assert!(
        hits.iter().any(|hit| hit.page == page
            && matches!(hit.target, Target::Heading(title) if title == heading)),
        "{query} must locate {heading}"
    );
}

#[test]
fn a_network_search_finds_the_specific_proxy_setting() {
    for (query, heading) in [
        ("proxy bypass", tr!("Skip the proxy")),
        ("SOCKS5 proxy", tr!("Server")),
        ("proxy sign in", tr!("Sign in")),
    ] {
        check_target(query, Page::Network, heading);
    }
}

#[test]
fn phone_controls_can_be_found_on_builds_with_phone_link() {
    for (query, heading) in [
        ("phone identity reset", tr!("Identity")),
        ("phone Tailscale", tr!("Networks")),
        (tr!("Add phone"), tr!("Phones")),
    ] {
        if crate::platform::has_phone_link() {
            check_target(query, Page::PhoneLink, heading);
        } else {
            assert!(
                !index::find(query)
                    .iter()
                    .any(|hit| hit.page == Page::PhoneLink)
            );
        }
    }
}

#[test]
fn search_returns_only_the_sync_controls_for_this_platform() {
    if crate::platform::has_device_sync() {
        check_target("sync now", Page::Sync, Page::Sync.title());
        check_target("approve paired phone", Page::Sync, Page::Sync.title());
        assert!(
            index::find("copy pairing code")
                .iter()
                .all(|hit| hit.page != Page::Sync)
        );
        assert!(
            index::find(tr!("Delete iCloud data"))
                .iter()
                .all(|hit| hit.page != Page::Sync)
        );
    } else if crate::platform::has_icloud_sync() {
        check_target(
            tr!("Delete iCloud data"),
            Page::Sync,
            tr!("Delete iCloud data"),
        );
        check_target(
            "iCloud conflicts",
            Page::Sync,
            super::super::sync::icloud_conflicts_title(),
        );
        assert!(
            index::find("copy pairing code")
                .iter()
                .all(|hit| hit.page != Page::Sync)
        );
    }
}

#[test]
fn searching_for_a_source_type_leaves_an_old_detail_without_starting_a_source() {
    use crate::ui::settings::data_sources::DetailView;
    for query in ["parquet", "PostgreSQL", tr!("Add a push source…")] {
        check_target(query, Page::DataSources, tr!("Add a source"));
    }

    let mut state = SettingsState::default();
    state.data_sources.detail = Some(DetailView {
        id: "fixture".to_owned(),
        series: 0,
    });
    state.search.set_query(tr!("Add a source"));
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |ui| state.choose(ui, 0));
    output.textures_delta.clear();
    assert_eq!(state.section, Page::DataSources);
    assert!(state.data_sources.detail.is_none());
    assert!(state.data_sources.sheet.is_none());
    assert!(state.data_sources.push.is_none());
}
