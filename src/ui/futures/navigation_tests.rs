//! Exercise the page through egui, including the real menus and text fields.
use super::{
    fixtures::*,
    gallery::{draw, key, press, test_screen},
    *,
};
use crate::{
    model::futures::{Category, Group},
    ui::render_tests::Screen,
};
use egui::{Event, Key, Modifiers};

fn paint(screen: &mut Screen, page: &mut Page, s: &Snapshot<'_>) -> egui::FullOutput {
    draw(screen, page, s, vec![]);
    draw(screen, page, s, vec![]).0
}

fn click(screen: &mut Screen, page: &mut Page, s: &Snapshot<'_>, word: &str) -> Vec<Action> {
    let out = paint(screen, page, s);
    let pos = Screen::rect_of(&out, word)
        .unwrap_or_else(|| panic!("{word} not found in {:?}", Screen::words(&out)))
        .center();
    press(screen, page, s, pos)
}

fn paste(screen: &mut Screen, page: &mut Page, s: &Snapshot<'_>, text: &str) {
    let mut events = key(Key::A);
    if let Event::Key { modifiers, .. } = &mut events[0] {
        *modifiers = Modifiers::COMMAND;
    }
    events.push(Event::Paste(text.to_owned()));
    draw(screen, page, s, events);
}

#[test]
fn group_and_root_menus_change_the_visible_demand_and_expand_a_root() {
    let b = book(6);
    let s = snapshot(&b);
    let mut screen = test_screen(vec2(560.0, 420.0));
    let mut page = Page::default();
    assert!(click(&mut screen, &mut page, &s, tr!("America Index")).is_empty());
    assert!(
        draw(&mut screen, &mut page, &s, key(Key::ArrowDown))
            .1
            .is_empty()
    );
    assert_eq!(
        click(&mut screen, &mut page, &s, tr!("Energy")),
        [Action::SettingsChanged]
    );
    assert_eq!(page.settings().list, List::BuiltIn(Category::Energy));
    assert_eq!(page.settings().mode, Mode::Overview);
    assert!(page.wants().quotes.is_empty());
    assert!(page.wants().details.iter().any(|d| d.root.symbol() == "CL"));
    assert_eq!(
        click(&mut screen, &mut page, &s, "›"),
        [Action::SettingsChanged]
    );
    assert_eq!(page.settings().mode, Mode::Months);
    assert_eq!(page.settings().root.symbol(), "CL");
    assert!(page.wants().details.iter().all(|d| d.root.symbol() == "CL"));
    click(&mut screen, &mut page, &s, "CL · NYMEX");
    assert_eq!(
        click(&mut screen, &mut page, &s, "NG · NYMEX"),
        [Action::SettingsChanged]
    );
    assert_eq!(page.settings().root.symbol(), "NG");
    click(&mut screen, &mut page, &s, "NG · NYMEX");
    assert_eq!(
        click(&mut screen, &mut page, &s, tr!("Expired (2 years)")),
        [Action::SettingsChanged]
    );
    assert!(page.settings().expired && page.wants().details[0].expired);
    assert_eq!(
        click(&mut screen, &mut page, &s, tr!("Calendar spreads")),
        [Action::SettingsChanged]
    );
    assert!(page.settings().mode == Mode::Spreads && !page.wants().details[0].expired);
    assert_eq!(
        click(&mut screen, &mut page, &s, tr!("Months")),
        [Action::SettingsChanged]
    );
    assert!(page.settings().mode == Mode::Months && page.wants().details[0].expired);
}

#[test]
fn invalid_pastes_and_a_cancel_leave_the_whole_group_untouched() {
    let b = book(8);
    let s = snapshot(&b);
    let mut screen = test_screen(vec2(560.0, 460.0));
    let mut page = Page::default();
    click(&mut screen, &mut page, &s, tr!("America Index"));
    click(&mut screen, &mut page, &s, tr!("New group"));
    paint(&mut screen, &mut page, &s);
    assert!(page.editor.is_some() && page.wants().quotes.is_empty());
    draw(
        &mut screen,
        &mut page,
        &s,
        vec![Event::Text("Overnight".into())],
    );
    assert_eq!(
        click(&mut screen, &mut page, &s, tr!("Done")),
        [Action::SettingsChanged]
    );
    assert_eq!(page.settings().groups[0].roots, [es()]);
    let saved = page.settings().clone();
    click(&mut screen, &mut page, &s, "Overnight");
    click(&mut screen, &mut page, &s, tr!("Edit group"));
    click(&mut screen, &mut page, &s, "ES CME USD");
    paste(&mut screen, &mut page, &s, "6E\nEUR CME USD");
    assert!(click(&mut screen, &mut page, &s, tr!("Done")).is_empty());
    assert_eq!(page.settings(), &saved);
    let out = paint(&mut screen, &mut page, &s);
    assert!(
        Screen::words(&out)
            .iter()
            .any(|w| w.contains("Duplicate root"))
    );
    let mut inactive = s.clone();
    inactive.focused = false;
    draw(&mut screen, &mut page, &inactive, key(Key::Escape));
    assert!(page.editor.is_some());
    assert!(click(&mut screen, &mut page, &s, tr!("Cancel")).is_empty());
    assert!(page.editor.is_none());
    assert_eq!(page.settings(), &saved);

    click(&mut screen, &mut page, &s, "Overnight");
    click(&mut screen, &mut page, &s, tr!("Edit group"));
    click(&mut screen, &mut page, &s, "ES CME USD");
    paste(&mut screen, &mut page, &s, "ES\nHSI HKFE HKD");
    assert_eq!(
        click(&mut screen, &mut page, &s, tr!("Done")),
        [Action::SettingsChanged]
    );
    assert_eq!(page.settings().groups[0].roots.len(), 2);
    click(&mut screen, &mut page, &s, "Overnight");
    click(&mut screen, &mut page, &s, tr!("Edit group"));
    assert!(click(&mut screen, &mut page, &s, tr!("Delete")).is_empty());
    assert_eq!(page.settings().groups.len(), 1);
    // The group being edited can go out of view while its confirmation
    // is open. Keep the resolution of the incoming symbol link.
    let cl = Root::parse("CL").unwrap();
    page.follow(cl.clone(), Some(83));
    assert_eq!(
        click(&mut screen, &mut page, &s, tr!("Delete group")),
        [Action::SettingsChanged]
    );
    assert!(page.settings().groups.is_empty());
    assert_eq!(page.settings().root, cl);
    assert_eq!(page.nav.selection, Some(navigation::Selection::Month(83)));
}

#[test]
fn root_search_and_incoming_links_resolve_the_right_group_without_echoes() {
    let b = book(8);
    let s = snapshot(&b);
    let mut screen = test_screen(vec2(560.0, 460.0));
    let mut page = Page::default();
    page.choice(Choice::Search, &s, &mut Vec::new());
    paint(&mut screen, &mut page, &s);
    let too_long = format!("ES{}bad", " ".repeat(Root::MAX_INPUT));
    paste(&mut screen, &mut page, &s, &too_long);
    assert!(click(&mut screen, &mut page, &s, tr!("Search")).is_empty());
    assert!(page.editor.is_some());
    assert_eq!(page.settings(), &Settings::default());
    click(&mut screen, &mut page, &s, tr!("Cancel"));
    page.choice(Choice::Search, &s, &mut Vec::new());
    paint(&mut screen, &mut page, &s);
    draw(
        &mut screen,
        &mut page,
        &s,
        vec![Event::Text("HSI HKFE HKD".into())],
    );
    assert_eq!(
        draw(&mut screen, &mut page, &s, key(Key::Enter)).1,
        [Action::SettingsChanged]
    );
    let hsi = Root::parse("HSI HKFE HKD").unwrap();
    assert_eq!(page.settings().list, List::Search);
    assert_eq!(page.settings().root, hsi);
    assert_eq!(page.nav.roots, [hsi.clone()]);
    page.nav
        .save_group(None, "Own", "HSI HKFE HKD\nES")
        .unwrap();
    page.follow(es(), None);
    assert_eq!(page.settings().list, List::Own(0));
    assert!(draw(&mut screen, &mut page, &s, vec![]).1.is_empty());
    page.follow(Root::parse("CL").unwrap(), None);
    assert_eq!(page.settings().list, List::BuiltIn(Category::Energy));
    assert!(page.wants().quotes.is_empty());
    page.follow(hsi, None);
    assert_eq!(page.settings().list, List::Own(0));
    assert!(draw(&mut screen, &mut page, &s, vec![]).1.is_empty());
    assert_eq!(
        Page::new(page.settings().clone()).unwrap().settings(),
        page.settings()
    );
}

#[test]
fn editor_limits_reject_the_whole_paste_instead_of_saving_a_prefix() {
    let mut page = Page::default();
    page.nav.save_group(None, "Own", "NQ").unwrap();
    let old = page.settings().clone();
    let list = format!("ES\n{}bad", "\n".repeat(Group::MAX_INPUT));
    assert_eq!(
        page.nav.save_group(Some(0), "Own", &list),
        Err(Invalid::InputLength)
    );
    assert_eq!(
        page.nav
            .save_group(Some(0), &format!("Own{}", " ".repeat(36)), "ES"),
        Err(Invalid::Name)
    );
    assert_eq!(page.settings(), &old);
    let b = book(4);
    let s = snapshot(&b);
    let mut screen = test_screen(vec2(320.0, 220.0));
    page.choice(Choice::Edit(0), &s, &mut Vec::new());
    paint(&mut screen, &mut page, &s);
    paste(
        &mut screen,
        &mut page,
        &s,
        &format!("{}+", "A".repeat(Group::MAX_NAME)),
    );
    assert!(click(&mut screen, &mut page, &s, tr!("Done")).is_empty());
    assert_eq!(page.settings(), &old);
    click(&mut screen, &mut page, &s, tr!("Cancel"));
    page.choice(Choice::Edit(0), &s, &mut Vec::new());
    click(&mut screen, &mut page, &s, "NQ CME USD");
    paste(&mut screen, &mut page, &s, &list);
    assert!(click(&mut screen, &mut page, &s, tr!("Done")).is_empty());
    assert_eq!(page.settings(), &old);
    click(&mut screen, &mut page, &s, tr!("Cancel"));

    let roots = (0..=Group::MAX_ROOTS)
        .map(|n| format!("R{n} CME USD"))
        .collect::<Vec<_>>();
    assert_eq!(
        page.nav.save_group(Some(0), "Own", &roots.join("\n")),
        Err(Invalid::Limit)
    );
    assert_eq!(page.settings(), &old);
    page.nav
        .save_group(Some(0), "Own", &roots[..Group::MAX_ROOTS].join("\n"))
        .unwrap();
    assert_eq!(page.settings().groups[0].roots.len(), Group::MAX_ROOTS);
    page.nav.save_group(None, "Next", "HSI HKFE HKD").unwrap();
    page.nav.choose(List::Own(0));
    page.choice(Choice::Edit(0), &s, &mut Vec::new());
    click(&mut screen, &mut page, &s, tr!("Delete"));
    let hsi = Root::parse("HSI HKFE HKD").unwrap();
    page.follow(hsi.clone(), None);
    assert_eq!(page.settings().list, List::Own(1));
    assert_eq!(
        click(&mut screen, &mut page, &s, tr!("Delete group")),
        [Action::SettingsChanged]
    );
    assert_eq!(page.settings().list, List::Own(0));
    assert_eq!(page.nav.roots, [hsi]);
    page.settings().validate().unwrap();

    page.nav
        .save_group(Some(0), "Listings", "ES\nES CME EUR")
        .unwrap();
    click(&mut screen, &mut page, &s, tr!("All roots"));
    assert_eq!(
        click(&mut screen, &mut page, &s, "ES · CME EUR"),
        [Action::SettingsChanged]
    );
    assert_eq!(page.settings().root.currency(), "EUR");
    click(&mut screen, &mut page, &s, "ES · CME EUR");
    assert_eq!(
        click(&mut screen, &mut page, &s, "ES · CME USD"),
        [Action::SettingsChanged]
    );
    assert_eq!(page.settings().root, es());
}

#[test]
fn a_draft_survives_recreation_without_reviving_a_delete_confirmation() {
    let b = book(5);
    let s = snapshot(&b);
    let mut screen = test_screen(vec2(560.0, 360.0));
    let mut page = Page::default();
    page.nav.save_group(None, "Index", "ES").unwrap();
    let original = page.settings().clone();
    paint(&mut screen, &mut page, &s);
    page.choice(Choice::Edit(0), &s, &mut vec![]);
    click(&mut screen, &mut page, &s, "ES CME USD");
    paste(&mut screen, &mut page, &s, "ES\nNQ");
    click(&mut screen, &mut page, &s, tr!("Delete"));
    let kept = page.sleep();
    assert!(kept.bytes() <= Kept::LIMIT);
    assert!(
        kept.rows.is_empty() && kept.spec.is_none() && kept.pin.is_none() && kept.account.is_none()
    );
    assert!(
        kept.bytes() >= size_of::<Kept>() + 96 + size_of::<Root>() + "Index".len() + "ES\nNQ".len()
    );
    assert_eq!(page.settings(), &original);
    let mut page = Page::new(original.clone()).unwrap();
    page.wake(kept);
    let out = paint(&mut screen, &mut page, &s);
    assert!(page.editor.is_some());
    assert!(page.wants().details.is_empty());
    assert!(Screen::rect_of(&out, tr!("Delete group")).is_none());
    assert!(click(&mut screen, &mut page, &s, tr!("Delete")).is_empty());
    assert_eq!(page.settings(), &original);
    let kept = page.sleep();
    let mut restored = Page::new(original.clone()).unwrap();
    restored.wake(kept);
    assert_eq!(
        click(&mut screen, &mut restored, &s, tr!("Done")),
        [Action::SettingsChanged]
    );
    assert_eq!(
        restored.settings().groups[0].roots,
        [es(), Root::parse("NQ").unwrap()]
    );
}
#[test]
fn restoring_an_edit_cannot_overwrite_a_group_that_took_its_place() {
    let b = book(3);
    let s = snapshot(&b);
    let mut page = Page::default();
    let mut screen = test_screen(vec2(560.0, 360.0));
    page.nav.save_group(None, "Index", "ES").unwrap();
    page.choice(Choice::Edit(0), &s, &mut vec![]);
    click(&mut screen, &mut page, &s, "ES CME USD");
    paste(&mut screen, &mut page, &s, "ES\nNQ");
    let kept = page.sleep();
    page.nav.save_group(Some(0), "Other", "ES\nMES").unwrap();
    let other = page.settings().groups[0].clone();
    let mut restored = Page::new(page.settings().clone()).unwrap();
    restored.wake(kept);
    let out = paint(&mut screen, &mut restored, &s);
    assert!(restored.editor.is_some());
    assert!(Screen::rect_of(&out, tr!("Delete")).is_none());
    assert_eq!(
        click(&mut screen, &mut restored, &s, tr!("Done")),
        [Action::SettingsChanged]
    );
    assert_eq!(restored.settings().groups[0], other);
    assert_eq!(
        restored.settings().groups[1].roots,
        [es(), Root::parse("NQ").unwrap()]
    );

    // An identical group that merely moved remains the target.
    restored.choice(Choice::Edit(1), &s, &mut vec![]);
    let kept = restored.sleep();
    let mut config = restored.settings().clone();
    config.groups.swap(0, 1);
    let mut reordered = Page::new(config).unwrap();
    reordered.wake(kept);
    assert!(click(&mut screen, &mut reordered, &s, tr!("Delete")).is_empty());
    assert_eq!(
        click(&mut screen, &mut reordered, &s, tr!("Delete group")),
        [Action::SettingsChanged]
    );
    assert_eq!(reordered.settings().groups, [other]);
}

#[test]
fn a_symbol_link_mid_press_cannot_apply_a_menu_command_to_a_different_list() {
    let b = book(6);
    let s = snapshot(&b);
    for edit in [false, true] {
        let mut page = Page::default();
        let mut screen = test_screen(vec2(560.0, 460.0));
        let link = if edit {
            page.nav.save_group(None, "First", "ES").unwrap();
            page.nav.save_group(None, "Other", "HSI HKFE HKD").unwrap();
            page.nav.choose(List::Own(0));
            click(&mut screen, &mut page, &s, "First");
            Root::parse("HSI HKFE HKD").unwrap()
        } else {
            click(&mut screen, &mut page, &s, "ES · CME");
            Root::parse("CL").unwrap()
        };
        let out = paint(&mut screen, &mut page, &s);
        let word = if edit {
            tr!("Edit group")
        } else {
            "MES · CME"
        };
        let pos = Screen::rect_of(&out, word).unwrap().center();
        draw(&mut screen, &mut page, &s, gallery::edge(pos, true));
        page.follow(link.clone(), None);
        let (_, actions) = draw(&mut screen, &mut page, &s, gallery::edge(pos, false));
        assert!(
            actions.is_empty(),
            "{actions:?} on {}",
            page.settings().root.symbol()
        );
        assert_eq!(page.settings().root, link);
        assert!(page.editor.is_none());
        paint(&mut screen, &mut page, &s);
        assert!(!egui::Popup::is_any_open(&screen.ctx));
        let next = if edit {
            "HSI · HKFE HKD"
        } else {
            "CL · NYMEX"
        };
        click(&mut screen, &mut page, &s, next);
        assert_eq!(
            click(&mut screen, &mut page, &s, tr!("All roots")),
            [Action::SettingsChanged]
        );
        assert_eq!(page.settings().mode, Mode::Overview);
    }
}
