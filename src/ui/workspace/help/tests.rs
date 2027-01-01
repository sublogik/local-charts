use super::*;
use crate::ui::render_tests::Clicker;

#[test]
fn f1_does_not_cover_a_modal_and_help_spends_its_own_escape() {
    use crate::ui::kit::focus::testing::key;
    let mut screen = Clicker::new(vec2(960.0, 620.0));
    let mut help = Help::default();
    let mut frame = |covered: bool, press: Option<Key>| {
        let events = press
            .map(|k| key(k, egui::Modifiers::NONE))
            .into_iter()
            .collect();
        screen.frame(events, &mut |ui| {
            if covered {
                kit::sheet::show(ui.ctx(), Id::unique("other"), 400.0, |_| ());
            }
            help.show(ui.ctx(), None);
            assert!(!ui.input(|i| i.key_pressed(Key::Escape)));
        });
        help.is_open()
    };
    frame(true, None);
    assert!(!frame(true, Some(Key::F1)));
    frame(false, None);
    assert!(frame(false, Some(Key::F1)));
    frame(false, None);
    // Opening Help focuses the search field.
    assert!(frame(false, Some(Key::Escape)));
    assert!(!frame(false, Some(Key::Escape)));
    help.open();
    let mut draw = |ui: &mut Ui| {
        help.show(ui.ctx(), None);
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.save("min-help", &mut draw);
}

#[test]
fn all_five_sources_have_guides_and_aliases_find_the_intended_instructions() {
    for &source in crate::model::screener::SOURCES {
        let topic = Topic::provider(source);
        assert_ne!(topic, Topic::Feeds);
        assert_eq!(Topic::find(source.display_name())[0], topic);
        if source != DataSource::Yahoo {
            assert_eq!(topic.article(None).2, Action::Settings(source));
        }
    }
    for (query, topic) in [
        ("ibkr", Topic::Ibkr),
        ("MES futures", Topic::Ibkr),
        ("MESH7", Topic::Ibkr),
        ("market session", Topic::Sessions),
        ("hide feeds", Topic::Feeds),
        ("schwabs", Topic::Schwab),
        ("CALLBACK", Topic::Schwab),
        ("Polygon.io", Topic::Massive),
        ("overnight", Topic::Sessions),
        ("8 charts", Topic::Layout),
        ("restore tabs", Topic::Layout),
        ("Alt+V", Topic::Shortcuts),
        ("horizontal line", Topic::Shortcuts),
        ("exit windows", Topic::Layout),
        ("candle colors", Topic::Templates),
        ("volume profile", Topic::Studies),
        ("save templates", Topic::Templates),
        ("local keys", Topic::Privacy),
        ("API approval", Topic::Schwab),
        ("KK_6M", Topic::Scan),
        ("Excel cells", Topic::Paste),
        ("tweet", Topic::Paste),
        ("paste screenshot", Topic::Paste),
        ("copy window", Topic::Capture),
        ("KRX", Topic::Feeds),
        ("numpad", Topic::Feeds),
        ("MA alerts", Topic::Studies),
        ("calendar reminders", Topic::Calendar),
        ("CPI", Topic::Calendar),
        ("NFP", Topic::Calendar),
        ("jobless claims", Topic::Calendar),
        ("number pad", Topic::Feeds),
        ("Ctrl+Shift+S", Topic::Shortcuts),
        ("IBKR requests", Topic::Diagnostics),
        ("cpu", Topic::Diagnostics),
        ("memory", Topic::Diagnostics),
    ] {
        assert_eq!(Topic::find(query).first(), Some(&topic), "{query}");
    }
    for query in ["Android", "sync laptop", "pair code"] {
        let results = Topic::find(query);
        if crate::platform::has_device_sync() {
            assert_eq!(results.first(), Some(&Topic::DeviceSync), "{query}");
            assert_eq!(results[0].article(None).2, Action::DeviceSync);
        } else {
            assert!(!results.contains(&Topic::DeviceSync));
        }
    }
    let screenshots = Topic::find("screenshot");
    assert!(screenshots.contains(&Topic::Paste) && screenshots.contains(&Topic::Shortcuts));
    assert!(Topic::find("no-such-article").is_empty());
}

#[test]
fn the_gateway_meter_and_paste_help_are_accessible_in_a_short_window() {
    for (topic, expected, image) in [
        (Topic::Ibkr, "How do I connect IB Gateway?", "ibkr-guide"),
        (Topic::Diagnostics, "Gateway activity", "ibkr-activity"),
        (Topic::Paste, "What can I paste onto a chart?", "paste-help"),
        #[cfg(any(windows, target_os = "linux"))]
        (
            Topic::DeviceSync,
            "How do I sync my Android phone with my PC?",
            "device-help",
        ),
        (Topic::Shortcuts, "Vertical line", "drawing-keys"),
        (
            Topic::Capture,
            "What will appear in my screenshot?",
            "capture-help",
        ),
        (
            Topic::Calendar,
            "How do I follow specific reports?",
            "calendar-help",
        ),
    ] {
        let mut screen = Clicker::new(vec2(930.0, 745.0));
        egui_extras::install_image_loaders(&screen.context());
        let mut help = Help {
            chosen: topic,
            ..Default::default()
        };
        help.open();
        let mut picked = None;
        let mut body = |ui: &mut Ui| {
            if let Some(action) = help.show(ui.ctx(), Some(DataSource::Ibkr)) {
                picked = Some(action);
            }
        };
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut body);
        }
        assert!(screen.words().iter().any(|line| line == expected));
        screen.save(image, &mut body);
        if matches!(topic, Topic::Capture | Topic::Shortcuts) {
            screen.click_text("Edit shortcuts", &mut body);
            assert_eq!(picked, Some(Action::Shortcuts));
        } else if topic == Topic::Calendar {
            // This is the article's action, distinct from the "Economic calendar" topic.
            screen.click("Open calendar", &mut body);
            assert_eq!(picked, Some(Action::Calendar));
        }
    }
}

#[test]
fn the_calendar_article_has_a_distinct_keyboard_action() {
    let mut screen = Clicker::new(vec2(930.0, 745.0));
    let ctx = screen.context();
    egui_extras::install_image_loaders(&ctx);
    let mut help = Help::default();
    help.open();
    let mut result = None;
    let mut body = |ui: &mut Ui| {
        if let Some(action) = help.show(ui.ctx(), None) {
            result = Some(action);
        }
    };
    for _ in 0..4 {
        screen.frame(vec![], &mut body);
    }
    screen.click("Economic calendar", &mut body);
    let mut press = |screen: &mut Clicker, key| {
        for pressed in [true, false] {
            screen.frame(
                vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                &mut body,
            );
        }
    };
    let on_action = |screen: &Clicker| {
        let button = screen.rect_of("Open calendar");
        ctx.memory(|memory| memory.focused())
            .and_then(|id| ctx.read_response(id))
            .is_some_and(|focused| focused.rect.contains(button.center()))
    };
    for _ in 0..50 {
        if on_action(&screen) {
            break;
        }
        press(&mut screen, Key::Tab);
    }
    assert!(on_action(&screen), "Tab must reach the calendar button");
    press(&mut screen, Key::Enter);
    assert_eq!(result, Some(Action::Calendar));
    assert!(!help.open);
}

#[test]
fn a_setup_question_leads_to_diagnostics_and_back_to_another_guide() {
    for width in [396.0, 996.0] {
        let mut screen = Clicker::new(vec2(width, 720.0));
        egui_extras::install_image_loaders(&screen.context());
        let mut help = Help::default();
        help.for_provider(DataSource::Ibkr);
        let mut body = |ui: &mut Ui| {
            help.show(ui.ctx(), Some(DataSource::Ibkr));
        };
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut body);
        }
        let words = screen.words();
        assert!(words.iter().any(|w| w == "How do I connect IB Gateway?"));
        assert!(!words.iter().any(|w| w.starts_with("Bar streams")));
        screen.save(&format!("connect-{width}"), &mut body);
        if width < 500.0 {
            screen.click("Back", &mut body);
            for _ in 0..3 {
                screen.frame(Vec::new(), &mut body);
            }
            screen.save("help-contents", &mut body);
            screen.click_text("Trading hours", &mut body);
        } else {
            screen.click_text("Gateway activity", &mut body);
            for _ in 0..3 {
                screen.frame(Vec::new(), &mut body);
            }
            assert!(screen.words().iter().any(|w| w.starts_with("Bar streams")));
            screen.click_text("Trading hours", &mut body);
        }
        for _ in 0..2 {
            screen.frame(Vec::new(), &mut body);
        }
        assert!(
            screen
                .words()
                .iter()
                .any(|w| w == "Where are the overnight candles?")
        );
    }
}

#[test]
fn f1_searches_and_opens_the_right_settings_even_on_a_small_screen() {
    for width in [480.0, 1120.0] {
        let mut screen = Clicker::new(vec2(width, 677.0));
        egui_extras::install_image_loaders(&screen.context());
        let mut help = Help::default();
        let mut actions = Vec::new();
        let mut body = |ui: &mut Ui| {
            if let Some(action) = help.show(ui.ctx(), Some(DataSource::Ibkr)) {
                actions.push(action);
            }
        };
        let key = egui::Event::Key {
            key: Key::F1,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        screen.frame(vec![key], &mut body);
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut body);
        }
        assert!(screen.words().iter().any(|w| w == "Help & FAQ"));
        screen.save(&format!("help-{width}"), &mut body);
        screen.frame(vec![egui::Event::Text("Schwab".into())], &mut body);
        for _ in 0..5 {
            screen.frame(Vec::new(), &mut body);
        }
        let words = screen.words();
        assert!(
            words.iter().any(|w| w == "How do I connect Schwab?"),
            "{words:?}"
        );
        assert!(
            words
                .iter()
                .any(|w| w == crate::service::equity_access::REDIRECT)
        );
        screen.save(&format!("schwab-help-{width}"), &mut body);
        screen.click_text("Open Settings", &mut body);
        assert_eq!(actions, [Action::Settings(DataSource::Schwab)]);
    }
}

#[test]
fn a_provider_help_link_opens_the_article_even_after_an_unrelated_search() {
    let mut screen = Clicker::new(vec2(950.0, 660.0));
    let mut help = Help {
        query: "overnight".into(),
        ..Help::default()
    };
    help.for_provider(DataSource::Schwab);
    let mut body = |ui: &mut Ui| {
        help.show(ui.ctx(), Some(DataSource::Schwab));
    };
    for _ in 0..4 {
        screen.frame(Vec::new(), &mut body);
    }
    assert!(
        screen
            .words()
            .iter()
            .any(|w| w == "How do I connect Schwab?")
    );
    screen.click_text("Stock screener", &mut body);
    assert!(
        screen
            .words()
            .iter()
            .any(|w| w == "How do I run a stock screen?")
    );
    screen.click("Close", &mut body);
    assert!(!help.open);
}
