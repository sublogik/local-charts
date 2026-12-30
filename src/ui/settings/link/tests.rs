use super::*;
use crate::host::link::NetworkRow;
use crate::i18n::{Locale, with_locale};
use crate::model::link::{
    AddressView, Blocked, CodeState, LinkView, PhoneView, PickedNetwork, Route,
};
use crate::ui::render_tests::{Screen, gallery_dir};
use crate::ui::settings::window::{SIDEBAR_WIDTH, SettingsSection, WINDOW_SIZE, page_shell};
use crate::ui::theme::AppTheme;
use eframe::egui::Vec2;
use std::sync::Arc;
use zeroize::Zeroizing;

const NOW: i64 = 1_800_000_000_000;

fn row(id: &str, name: &str, route: Route, on: bool) -> NetworkRow {
    NetworkRow {
        network: PickedNetwork {
            id: id.to_owned(),
            name: name.to_owned(),
        },
        route,
        on,
        here: true,
        blocked: None,
    }
}

pub(in crate::ui) fn off() -> LinkPage {
    LinkPage {
        networks: Some(vec![
            row("home", "Maple 5G", Route::Lan, true),
            row("tailscale", "Tailscale", Route::Tailscale, true),
            NetworkRow {
                blocked: Some(Blocked::Public),
                ..row("cafe", "Cafe Guest", Route::Lan, false)
            },
        ]),
        ..LinkPage::default()
    }
}

fn address(ip: &str, route: Route, state: AddressState) -> AddressView {
    AddressView {
        address: ip.parse().unwrap(),
        route,
        state,
    }
}

pub(in crate::ui) fn on() -> LinkPage {
    LinkPage {
        enabled: true,
        view: LinkView {
            state: ServerState::On,
            port: Some(31_877),
            addresses: vec![
                address("192.168.1.20", Route::Lan, AddressState::Listening),
                address("100.101.102.103", Route::Tailscale, AddressState::Listening),
            ],
            gateway: GatewayStatus::Connected,
            ..LinkView::default()
        },
        ..off()
    }
}

fn with_phones() -> LinkPage {
    let mut page = on();
    page.view.phones = vec![
        PhoneView {
            id: "a".to_owned(),
            name: "Pixel 9".to_owned(),
            last_connected_ms: Some(NOW),
            connected: true,
        },
        PhoneView {
            id: "b".to_owned(),
            name: "Old Galaxy".to_owned(),
            last_connected_ms: Some(NOW - 3 * 3_600_000),
            connected: false,
        },
    ];
    page
}

pub(in crate::ui) fn pairing(code: CodeState) -> LinkPage {
    let mut page = on();
    page.adding = true;
    page.view.code = code;
    page.code = Some(Arc::new(Zeroizing::new(format!(
        "LCP1.{}.{}.31877.192.168.1.20,100.101.102.103",
        "A".repeat(43),
        "b".repeat(43)
    ))));
    page
}

fn asking(error: Option<&str>) -> CodeState {
    CodeState::Asking {
        name: "Pixel 9".to_owned(),
        check: "479 496".to_owned(),
        error: error.map(str::to_owned),
    }
}

fn elsewhere() -> LinkPage {
    LinkPage {
        elsewhere: true,
        ..with_phones()
    }
}

fn blocked() -> LinkPage {
    let mut page = on();
    page.view.addresses[0].state = AddressState::PortInUse;
    page.view.addresses[1].state = AddressState::Failed("the address is gone".to_owned());
    page.view.gateway = GatewayStatus::SignedOut;
    page
}

fn unreadable() -> LinkPage {
    LinkPage {
        enabled: true,
        unreadable: true,
        ..off()
    }
}

fn draw(ui: &mut Ui, state: &mut LinkState, page: &LinkPage, actions: &mut Vec<LinkAction>) {
    let mut area = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
    page_shell(
        &mut area,
        SettingsSection::PhoneLink,
        crate::i18n::tr!(
            "See your Interactive Brokers charts on your own phone, read from this computer."
        ),
        |ui| body(ui, state, page, NOW, actions),
    );
}

/// The words of a page, drawn tall enough to hold all of them.
fn words(page: &LinkPage) -> Vec<String> {
    let mut screen = Screen::new(Vec2::new(616.0, 1500.0));
    let (mut state, mut actions) = (LinkState::default(), Vec::new());
    let mut last = Vec::new();
    for _ in 0..3 {
        let output = screen.run(Vec::new(), |ui| draw(ui, &mut state, page, &mut actions));
        last = Screen::words(&output);
    }
    assert!(actions.is_empty(), "drawing alone asked for something");
    last
}

/// Presses `button` on `page` and returns what was asked for.
fn press(state: &mut LinkState, page: &LinkPage, button: &str) -> Vec<LinkAction> {
    let mut screen = Screen::new(Vec2::new(616.0, 1500.0));
    let mut actions = Vec::new();
    let mut at = None;
    for _ in 0..4 {
        let output = screen.run(Vec::new(), |ui| draw(ui, state, page, &mut actions));
        at = Screen::rect_of(&output, button);
    }
    let pos = at.unwrap_or_else(|| panic!("no {button}")).center();
    for pressed in [true, false] {
        let events = vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        screen.run(events, |ui| draw(ui, state, page, &mut actions));
    }
    screen.run(Vec::new(), |ui| draw(ui, state, page, &mut actions));
    actions
}

fn says(words: &[String], text: &str) -> bool {
    words.iter().any(|word| word.contains(text))
}

#[test]
fn the_page_says_what_stands_in_the_way() {
    let shown = words(&off());
    assert!(says(&shown, "Allow private networks only"));
    assert!(says(&shown, "marks this network as public"));
    assert!(says(&shown, "Open Settings"));
    assert!(!says(&shown, "New-NetFirewallRule"));

    // No phone has come through: how to check, and a rule for this port only.
    let shown = words(&on());
    assert!(says(&shown, "192.168.1.20:31877"));
    assert!(says(&shown, "-LocalPort 31877"));
    assert!(!says(&words(&with_phones()), "New-NetFirewallRule"));

    let shown = words(&blocked());
    assert!(says(&shown, "Use another port"));
    assert!(says(&shown, "the address is gone"));
    assert!(says(&shown, "Gateway needs a sign-in"));
    assert!(says(&words(&unreadable()), "nothing is served"));

    // Nothing can be changed in a second copy of the app.
    let shown = words(&elsewhere());
    assert!(says(&shown, "Local Charts is open twice"));
    assert!(!says(&shown, "Remove") && !says(&shown, "Add phone"));
}

#[test]
fn the_firewall_command_is_for_this_program_port_and_private_networks() {
    let command = firewall_command(r"C:\O'Brien\Local Charts.exe", 31_877);
    // PowerShell takes the curly ones for quotes too.
    let curly = firewall_command("C:\\O\u{2019}Brien\\\u{2018}a\u{201a}\u{201b}.exe", 1);
    assert!(
        curly.contains(
            "O\u{2019}\u{2019}Brien\\\u{2018}\u{2018}a\u{201a}\u{201a}\u{201b}\u{201b}.exe"
        ),
        "{curly}"
    );
    for part in [
        r"-Program 'C:\O''Brien\Local Charts.exe'",
        "-Protocol TCP -LocalPort 31877 -Profile Private",
        "-RemoteAddress LocalSubnet,100.64.0.0/10,fd7a:115c:a1e0::/48",
    ] {
        assert!(command.contains(part), "{command}");
    }
}

/// Removing a phone and making a new identity cannot be undone, so both ask first.
#[test]
fn what_cannot_be_undone_is_asked() {
    let page = with_phones();
    let mut state = LinkState::default();
    assert!(press(&mut state, &page, "Remove").is_empty());
    let asked = state.removing.clone().expect("a question");
    // The dialog has focus on Cancel; its red button says Remove too, and is drawn last.
    let mut screen = Screen::new(Vec2::new(616.0, 1500.0));
    let mut actions = Vec::new();
    for _ in 0..3 {
        screen.run(Vec::new(), |ui| draw(ui, &mut state, &page, &mut actions));
    }
    assert!(actions.is_empty());
    assert!(says(
        &words_with(&mut state, &page),
        &format!("Remove {}?", asked.1)
    ));

    let mut state = LinkState::default();
    assert!(press(&mut state, &page, "Make a new identity…").is_empty());
    assert!(state.renewing);
    assert_eq!(
        press(&mut state, &page, "Make new"),
        [LinkAction::NewIdentity]
    );
    assert!(!state.renewing);
}

fn words_with(state: &mut LinkState, page: &LinkPage) -> Vec<String> {
    let mut screen = Screen::new(Vec2::new(616.0, 1500.0));
    let mut actions = Vec::new();
    screen.run(Vec::new(), |ui| draw(ui, state, page, &mut actions));
    Screen::words(&screen.run(Vec::new(), |ui| draw(ui, state, page, &mut actions)))
}

#[test]
fn the_sheet_follows_the_code() {
    let mut state = LinkState::default();
    let waiting = pairing(CodeState::Waiting { seconds_left: 247 });
    assert!(says(&words(&waiting), "Expires in 4:07"));
    // The secret is only in the picture and on the clipboard.
    assert!(!says(&words(&waiting), "LCP1"));
    assert_eq!(press(&mut state, &waiting, "Done"), [LinkAction::EndCode]);
    let expired = pairing(CodeState::Expired);
    assert_eq!(
        press(&mut state, &expired, "New code"),
        [LinkAction::AddPhone]
    );
    // A phone that used it is let in by the user, who sees the number that phone shows.
    let waits = pairing(asking(None));
    let shown = words(&waits);
    assert!(says(&shown, "Pixel 9 wants to read charts here.") && says(&shown, "479 496"));
    assert!(!says(&shown, "Done"));
    assert_eq!(
        press(&mut state, &waits, "Allow"),
        [LinkAction::Allow("479 496".to_owned())]
    );
    assert_eq!(
        press(&mut state, &waits, "Do not allow"),
        [LinkAction::Deny]
    );
    for over in [CodeState::Denied, CodeState::Contested] {
        assert_eq!(
            press(&mut state, &pairing(over), "New code"),
            [LinkAction::AddPhone]
        );
    }
    assert!(says(
        &words(&pairing(CodeState::Used("Pixel 9".to_owned()))),
        "Pixel 9 is added."
    ));
    assert_eq!(
        press(&mut state, &on(), "Add phone"),
        [LinkAction::AddPhone]
    );
    assert!(press(&mut state, &off(), "Add phone").is_empty());
}

#[test]
fn every_word_is_translated() {
    with_locale(Locale::PSEUDO, || {
        let pages = [
            off(),
            with_phones(),
            blocked(),
            unreadable(),
            LinkPage::default(),
            pairing(CodeState::Waiting { seconds_left: 60 }),
            pairing(CodeState::Expired),
            pairing(CodeState::Denied),
            pairing(CodeState::Contested),
            pairing(asking(Some("disk"))),
            elsewhere(),
        ];
        for page in pages {
            let shown = words(&page);
            let known = [
                "Maple",
                "Cafe",
                "Tailscale",
                "Pixel",
                "Galaxy",
                "address is gone",
                "NetFirewall",
                "Interactive",
            ];
            let loose = Screen::untranslated(&shown, &known);
            assert!(loose.is_empty(), "{loose:?}");
        }
    });
}

#[test]
#[ignore = "writes images for a person to look at"]
fn gallery_of_the_phone_link() {
    if gallery_dir().is_none() {
        return;
    }
    let _theme = crate::ui::theme::RestoreDefaultTheme;
    let tall = |height: f32| Vec2::new(WINDOW_SIZE.x - SIDEBAR_WIDTH, height);
    let scenes = [
        ("off", off(), tall(700.0)),
        ("on", on(), tall(1080.0)),
        ("phones", with_phones(), tall(900.0)),
        ("blocked", blocked(), tall(1080.0)),
        ("unreadable", unreadable(), tall(800.0)),
        (
            "pair",
            pairing(CodeState::Waiting { seconds_left: 247 }),
            tall(WINDOW_SIZE.y),
        ),
        ("expired", pairing(CodeState::Expired), tall(WINDOW_SIZE.y)),
        ("asking", pairing(asking(None)), tall(WINDOW_SIZE.y)),
        (
            "asking-error",
            pairing(asking(Some("the disk is full"))),
            tall(WINDOW_SIZE.y),
        ),
        (
            "contested",
            pairing(CodeState::Contested),
            tall(WINDOW_SIZE.y),
        ),
        ("elsewhere", elsewhere(), tall(WINDOW_SIZE.y)),
        // The narrowest page: the smallest window beside its sidebar.
        ("narrow", with_phones(), Vec2::new(296.0, 1300.0)),
        ("narrow-blocked", blocked(), Vec2::new(296.0, 1300.0)),
    ];
    for (theme_name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for (locale_name, locale) in [("en", Locale::ENGLISH), ("pseudo", Locale::PSEUDO)] {
            with_locale(locale, || {
                for (name, page, size) in &scenes {
                    let mut screen = Screen::new(*size);
                    crate::ui::theme::apply(&screen.ctx, app_theme);
                    let (mut state, mut actions) = (LinkState::default(), Vec::new());
                    let mut output = None;
                    for _ in 0..4 {
                        output = Some(screen.run(Vec::new(), |ui| {
                            ui.painter().rect_filled(ui.max_rect(), 0.0, kit::window());
                            draw(ui, &mut state, page, &mut actions);
                        }));
                    }
                    let name = format!("phone-link-{name}-{theme_name}-{locale_name}");
                    screen.save(&name, output.unwrap());
                }
            });
        }
    }
}
