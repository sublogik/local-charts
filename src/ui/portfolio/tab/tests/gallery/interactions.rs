//! Drive the real tab and verify the resulting actions and saved ledger.
use super::*;

#[test]
fn privacy_and_section_buttons_stay_independent_in_both_bar_layouts() {
    for width in [1280., 310.] {
        let mut screen = Clicker::new(egui::vec2(width, 720.));
        let (mut tab, mut host) = page(&screen.context(), "overview");
        let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
        for _ in 0..4 {
            screen.frame(vec![], &mut body);
        }
        assert!(
            !screen
                .words()
                .iter()
                .any(|word| word.contains("First use of "))
        );
        screen.click(tr!("Hide portfolio values"), &mut body);
        assert!(host.privacy_mode());
        screen.click(tr!("Holdings"), &mut |ui| tab.ui(ui, &mut host));
        assert_eq!(tab.section, PortfolioSection::Holdings);
        assert!(tab.privacy);
        screen.click(tr!("Reveal portfolio values"), &mut |ui| {
            tab.ui(ui, &mut host)
        });
        assert!(!host.privacy_mode());
        assert_eq!(tab.section, PortfolioSection::Holdings);
        host.set_privacy_mode(true);
        screen.frame(vec![], &mut |ui| tab.ui(ui, &mut host));
        assert!(tab.privacy, "an already open tab follows the bottom bar");
    }
}

#[test]
fn cancelling_a_sheet_never_changes_the_original_ledger() {
    for scene in [
        "create",
        "manage",
        "asset",
        "csv-errors",
        "matching",
        "edit",
    ] {
        let mut screen = Clicker::new(egui::vec2(310., 360.));
        let ctx = screen.context();
        egui_extras::install_image_loaders(&ctx);
        let (mut tab, mut host) = page(&ctx, scene);
        let original = host.snapshot().clone();
        if scene == "edit" {
            tab.open_editor(
                EditorMode::Edit,
                original.transactions[0].id,
                &original,
                &HashMap::new(),
            );
        }
        let mut draw = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
        for _ in 0..4 {
            screen.frame(vec![], &mut draw);
        }
        let label = if matches!(scene, "manage" | "asset") {
            tr!("Done")
        } else {
            tr!("Cancel")
        };
        screen.click(label, &mut draw);
        assert!(
            tab.create.is_none()
                && tab.manage.is_none()
                && tab.detail_key.is_none()
                && tab.editor.is_none()
                && !tab.import.is_active(),
            "{scene} stayed open"
        );
        assert_eq!(host.snapshot(), &original);
    }
}

#[test]
fn an_open_sheet_owns_the_keys_above_a_selected_transaction() {
    let mut screen = Clicker::new(egui::vec2(1280., 720.));
    let (mut tab, mut host) = page(&screen.context(), "transactions");
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    for _ in 0..4 {
        screen.frame(vec![], &mut body);
    }
    screen.click_text("BRCH", &mut body);
    tab.manage = Some(ManageState::default());
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    screen.frame(vec![], &mut body);
    screen.press_key(egui::Key::Delete, &mut body);
    assert!(tab.pending_delete_transaction.is_none());
    screen.press_key(egui::Key::Enter, &mut |ui| tab.ui(ui, &mut host));
    assert!(tab.editor.is_none());
    assert!(tab.manage.is_some());
    screen.click(tr!("Done"), &mut |ui| tab.ui(ui, &mut host));
    screen.press_key(egui::Key::Enter, &mut |ui| tab.ui(ui, &mut host));
    assert!(
        tab.editor.is_some(),
        "the same row remains active after the sheet closes"
    );
}

#[test]
fn transaction_filters_and_row_actions_use_the_visible_asset() {
    let mut screen = Clicker::new(egui::vec2(1280., 800.));
    let (mut tab, mut host) = page(&screen.context(), "transactions");
    let before = host.snapshot().clone();
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    for _ in 0..4 {
        screen.frame(vec![], &mut body);
    }
    screen.click(tr!("All Types"), &mut body);
    screen.click_top_text(crate::i18n::tr_c!("side", "Sell"), &mut body);
    screen.click(tr!("All Assets"), &mut body);
    screen.click_top_text("BRCH", &mut body);
    assert!(screen.rects_of("ALDR").is_empty());
    assert_eq!(
        screen.rects_of("BRCH").len(),
        2,
        "a filter and a single sale"
    );
    assert_eq!(
        tab.transactions.filters.kind,
        Some(PortfolioTransactionType::Sell)
    );
    let tx = before.transactions.last().unwrap();
    assert_eq!(
        tab.transactions.filters.asset_key.as_deref(),
        Some(tx.asset.key.as_str())
    );
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    let click = screen.rects_of("BRCH").last().unwrap().center();
    screen.click_at(click, &mut body);
    screen.press_key(egui::Key::Delete, &mut body);
    assert_eq!(tab.pending_delete_transaction, Some(tx.id));
    screen.click(tr!("Cancel"), &mut |ui| tab.ui(ui, &mut host));
    assert!(tab.pending_delete_transaction.is_none());
    assert_eq!(&before, host.snapshot());
}

#[test]
fn holdings_menu_opens_the_right_chart_and_history_after_a_row_change() {
    let mut screen = Clicker::new(egui::vec2(1280., 800.));
    let (mut tab, mut host) = page(&screen.context(), "holdings");
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    wait_until("the holdings table", || {
        screen.frame(vec![], &mut body);
        !screen.rects_of("TILA").is_empty()
    });
    context_menu(&mut screen, "TILA", &mut body);
    screen.click_top_text(tr!("Open Chart"), &mut body);
    let chart = tab.take_chart().expect("chart request");
    assert_eq!(chart.instrument.source, DataSource::Yahoo);
    assert_eq!(chart.instrument.symbol, "TILA");
    assert!(tab.take_chart().is_none(), "one click, one chart");
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    context_menu(&mut screen, "ALDR", &mut body);
    screen.click_top_text(tr!("View Transactions"), &mut body);
    assert_eq!(
        tab.detail_key.as_deref(),
        Some(host.snapshot().transactions[0].asset.key.as_str())
    );
}

#[test]
fn overview_and_holdings_agree_and_never_show_an_old_total_while_loading() {
    let mut screen = Clicker::new(egui::vec2(1280., 800.));
    let (mut tab, mut host) = page(&screen.context(), "overview");
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    wait_until("portfolio total", || {
        screen.frame(vec![], &mut body);
        screen.words().iter().any(|s| s.contains("123,370.30"))
    });
    screen.click(tr!("Holdings"), &mut body);
    assert!(screen.words().iter().any(|s| s.contains("123,370.30")));
    screen.click(tr!("Hide portfolio values"), &mut body);
    assert!(!screen.words().iter().any(|s| s.contains("123,370.30")));
    screen.click(tr!("Reveal portfolio values"), &mut body);
    variant(&mut tab, &host, "loading-holdings");
    screen.frame(vec![], &mut |ui| tab.ui(ui, &mut host));
    assert!(
        !screen
            .words()
            .iter()
            .any(|s| s.contains("123,370.30") || s.contains("$0.00"))
    );
    variant(&mut tab, &host, "failed-transactions");
    tab.section = PortfolioSection::Transactions;
    screen.frame(vec![], &mut |ui| tab.ui(ui, &mut host));
    assert!(!screen.rects_of("BRCH").is_empty());
    assert!(
        !screen
            .words()
            .iter()
            .any(|s| s.contains("123.65") || s.contains("$0.00"))
    );
}

#[test]
fn escape_dismisses_only_the_top_sheet_and_never_removes_the_position() {
    let mut screen = Clicker::new(egui::vec2(1280., 800.));
    let (mut tab, mut host) = page(&screen.context(), "asset");
    let before = host.snapshot().clone();
    tab.pending_delete_transaction = Some(before.transactions[0].id);
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    for _ in 0..4 {
        screen.frame(vec![], &mut body);
    }
    screen.press_key(egui::Key::Escape, &mut body);
    assert!(tab.pending_delete_transaction.is_none());
    assert!(tab.detail_key.is_some(), "the detail sheet is still open");
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    screen.frame(vec![], &mut body);
    screen.press_key(egui::Key::Escape, &mut body);
    assert!(tab.detail_key.is_none());
    assert_eq!(host.snapshot(), &before);
}

#[test]
fn missing_prices_are_neither_a_zero_balance_nor_a_total_loss() {
    let mut screen = Clicker::new(egui::vec2(1280., 800.));
    let (mut tab, mut host) = page(&screen.context(), "overview");
    wait_until("local prices", || {
        screen.frame(vec![], &mut |ui| tab.ui(ui, &mut host));
        tab.quote_feed.state().projection.is_some()
    });
    variant(&mut tab, &host, "no-prices");
    for section in [
        PortfolioSection::Overview,
        PortfolioSection::Holdings,
        PortfolioSection::Statistics,
    ] {
        tab.section = section;
        screen.frame(vec![], &mut |ui| tab.ui(ui, &mut host));
        let words = screen.words();
        assert!(
            !words
                .iter()
                .any(|s| s.contains("$0.00") || s.contains("100.00%")),
            "{section:?} {words:?}"
        );
        assert!(
            words.iter().any(|s| s.contains("115,039.39")),
            "the cost basis remains available"
        );
    }
    variant(&mut tab, &host, "closed-overview");
    tab.section = PortfolioSection::Overview;
    screen.frame(vec![], &mut |ui| tab.ui(ui, &mut host));
    assert!(
        !screen.rects_of("$0.00").is_empty(),
        "a fully sold portfolio really can be worth zero"
    );
}

#[test]
fn a_compact_picker_can_reach_and_save_individual_search_feeds() {
    use crate::ui::chart::symbol_picker::feeds::Feeds;
    let mut screen = Clicker::new(egui::vec2(310., 360.));
    let ctx = screen.context();
    egui_extras::install_image_loaders(&ctx);
    let (mut tab, mut host) = page(&ctx, "picker");
    let store = host.store().clone();
    let read = || Feeds::load(&store.lock().unwrap(), None);
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    for _ in 0..4 {
        screen.frame(vec![], &mut body);
    }
    screen.click(
        &tr!("Feeds · {count}", count = read().visible.len()),
        &mut body,
    );
    scroll_down(&mut screen, egui::pos2(146., 112.), &mut body);
    let source = DataSource::Kalshi;
    let before = read().contains(source);
    screen.click(source.display_name(), &mut body);
    assert_ne!(read().contains(source), before);
    screen.press_key(egui::Key::Escape, &mut body);
    assert!(
        tab.picker.is_some(),
        "Escape leaves Feeds and returns to the picker"
    );
}
