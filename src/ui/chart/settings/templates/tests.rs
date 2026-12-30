use super::*;
use crate::model::chart::canvas::BackgroundMode;
use crate::model::chart::kind::ChartType;
use crate::model::chart::template::BUILT_INS;
use crate::store::Store;
use eframe::egui::Rect;
use std::sync::{Arc, Mutex};

fn shared() -> SharedStore {
    Arc::new(Mutex::new(Store::open_in_memory().expect("open")))
}

fn press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Runs the dialogs for a few frames, pressing `key` on the second.
fn run(
    state: &mut TemplateState,
    store: &SharedStore,
    card: &mut ChartCard,
    key: Option<egui::Key>,
) -> Option<TemplateAction> {
    let ctx = egui::Context::default();
    let mut result = None;
    for frame in 0..4 {
        let events = match key {
            Some(key) if frame == 2 => vec![press(key)],
            _ => Vec::new(),
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 800.0))),
            time: Some(f64::from(frame) * 0.1),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            if let Some(action) = dialogs(ui.ctx(), state, store, card, Preview::default()) {
                result = Some(action);
            }
        });
        output.textures_delta.clear();
    }
    result
}

fn styled_card() -> ChartCard {
    let mut card = ChartCard::default();
    let appearance = card.appearance_mut();
    appearance.bullish = Some([10, 20, 30]);
    appearance.canvas.background.mode = BackgroundMode::Gradient;
    appearance.canvas.margins.right = 33;
    card.set_chart_type(ChartType::Bars);
    card
}

fn open_save(state: &mut TemplateState, name: &str) {
    state.dialog = Some(Dialog::Save {
        name: name.to_owned(),
        description: String::new(),
        focus: false,
        error: None,
    });
}

#[test]
fn saving_a_template_snapshots_the_chart_and_closes_the_dialog() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    open_save(&mut state, "My Dark Theme");
    assert!(state.has_dialog());
    run(&mut state, &store, &mut card, Some(egui::Key::Enter));
    assert!(!state.has_dialog(), "saved and closed");
    let saved = ChartTemplateStore::new(store.clone());
    assert_eq!(saved.book().saved().len(), 1);
    assert_eq!(saved.book().saved()[0].name, "My Dark Theme");
    assert_eq!(saved.book().saved()[0].appearance, card.appearance());
    // The chart changing afterwards does not touch what was saved.
    card.appearance_mut().bullish = Some([1, 1, 1]);
    assert_eq!(
        ChartTemplateStore::new(store).book().saved()[0]
            .appearance
            .bullish,
        Some([10, 20, 30])
    );
    assert!(
        state
            .notice
            .as_ref()
            .is_some_and(|n| !n.error && n.text.contains("Saved"))
    );
}

#[test]
fn a_duplicate_or_empty_name_keeps_the_dialog_open_with_the_reason() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    open_save(&mut state, "Same");
    run(&mut state, &store, &mut card, Some(egui::Key::Enter));
    open_save(&mut state, "same");
    run(&mut state, &store, &mut card, Some(egui::Key::Enter));
    assert!(state.has_dialog(), "refused, so the user can fix it");
    let Some(Dialog::Save {
        error: Some(error), ..
    }) = &state.dialog
    else {
        panic!("the reason is shown");
    };
    assert!(error.contains("already exists"), "{error}");
    assert_eq!(
        ChartTemplateStore::new(store.clone()).book().saved().len(),
        1
    );
    // A blank name cannot even be confirmed.
    open_save(&mut state, "   ");
    run(&mut state, &store, &mut card, Some(egui::Key::Enter));
    assert!(state.has_dialog());
    assert_eq!(ChartTemplateStore::new(store).book().saved().len(), 1);
}

#[test]
fn a_covered_template_dialog_keeps_its_draft() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    for (name, dialog) in [
        ("min-templates", Dialog::Manage(Manage::default())),
        (
            "min-save-template",
            Dialog::Save {
                name: "My chart".into(),
                description: String::new(),
                focus: false,
                error: None,
            },
        ),
    ] {
        state.dialog = Some(dialog);
        sheet::under_another_sheet(name, vec2(960.0, 620.0), |ctx| {
            dialogs(ctx, &mut state, &store, &mut card, Preview::default());
            assert!(state.has_dialog());
        });
    }
}

#[test]
fn escape_closes_a_dialog_and_changes_nothing() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    let before = card.appearance();
    for dialog in [
        Dialog::ResetAppearance,
        Dialog::ApplyToAll,
        Dialog::Manage(Manage::default()),
        Dialog::Save {
            name: "x".into(),
            description: String::new(),
            focus: false,
            error: None,
        },
    ] {
        state.dialog = Some(dialog);
        assert!(run(&mut state, &store, &mut card, Some(egui::Key::Escape)).is_none());
        assert!(!state.has_dialog());
    }
    assert_eq!(card.appearance(), before);
    assert!(ChartTemplateStore::new(store).book().saved().is_empty());
}

#[test]
fn every_dialog_draws() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    let id = state
        .templates(&store)
        .save("Kept", "a description", &card.appearance())
        .expect("saved");
    for dialog in [
        Dialog::Save {
            name: String::new(),
            description: String::new(),
            focus: true,
            error: Some("A template with that name already exists.".into()),
        },
        Dialog::Manage(Manage::default()),
        Dialog::Manage(Manage {
            renaming: Some(Renaming {
                id,
                name: "Kept".into(),
                description: String::new(),
                focus: true,
            }),
            error: Some("nope".into()),
            selected: Some(id),
            reveal: true,
        }),
        Dialog::Update(id),
        Dialog::Delete(id),
        Dialog::ApplyToAll,
        Dialog::ResetAppearance,
    ] {
        state.dialog = Some(dialog);
        run(&mut state, &store, &mut card, None);
        assert!(state.has_dialog(), "still waiting for an answer");
    }
}

#[test]
fn resetting_the_appearance_restyles_the_chart_and_keeps_its_scripts() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    card.add_pine_instance(None, "RSI", "//@version=6\nindicator(\"x\")\nplot(close)\n");
    card.appearance_mut().axis_decimals = Some(5);
    state.dialog = Some(Dialog::ResetAppearance);
    run(&mut state, &store, &mut card, Some(egui::Key::Enter));
    let after = card.appearance();
    assert_eq!(after.bullish, ChartAppearance::default().bullish);
    assert_eq!(after.canvas, ChartAppearance::default().canvas);
    assert_eq!(after.style.chart_type, ChartType::Candles);
    assert_eq!(after.axis_decimals, Some(5), "the market's precision stays");
    assert_eq!(card.pine_instances().len(), 1);
}

#[test]
fn apply_to_all_asks_the_workspace_with_the_chart_s_look_and_the_chosen_scope() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    state.scope = ApplyScope::ColorsAndCanvas;
    state.dialog = Some(Dialog::ApplyToAll);
    let action = run(&mut state, &store, &mut card, Some(egui::Key::Enter));
    assert_eq!(
        action,
        Some(TemplateAction::ApplyToAll(ApplyScope::ColorsAndCanvas))
    );
    assert!(!state.has_dialog());
    // Nothing was applied to this chart itself, and nothing was saved.
    assert_eq!(card.appearance().style.chart_type, ChartType::Bars);
}

#[test]
fn updating_replaces_the_saved_look_only_after_confirming() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    let id = state
        .templates(&store)
        .save("Look", "", &card.appearance())
        .expect("saved");
    card.appearance_mut().canvas.margins.top = 40;
    state.dialog = Some(Dialog::Update(id));
    run(&mut state, &store, &mut card, Some(egui::Key::Escape));
    assert_eq!(
        ChartTemplateStore::new(store.clone()).book().saved()[0]
            .appearance
            .canvas
            .margins
            .top,
        10
    );
    state.dialog = Some(Dialog::Update(id));
    run(&mut state, &store, &mut card, Some(egui::Key::Enter));
    let updated = ChartTemplateStore::new(store).book().saved()[0].clone();
    assert_eq!(updated.appearance.canvas.margins.top, 40);
    assert_eq!(updated.name, "Look");
}

#[test]
fn deleting_a_vanished_template_just_closes_the_dialog() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    state.dialog = Some(Dialog::Delete(424_242));
    run(&mut state, &store, &mut card, None);
    assert!(!state.has_dialog());
    state.dialog = Some(Dialog::Update(424_242));
    run(&mut state, &store, &mut card, None);
    assert!(!state.has_dialog());
}

#[test]
fn the_save_dialog_suggests_a_free_name() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    state
        .templates(&store)
        .save("My Template", "", &card.appearance())
        .expect("saved");
    state.dialog = Some(Dialog::Save {
        name: String::new(),
        description: String::new(),
        focus: true,
        error: None,
    });
    run(&mut state, &store, &mut card, None);
    let Some(Dialog::Save { name, .. }) = &state.dialog else {
        panic!("still open");
    };
    assert_eq!(name, "My Template 2");
}

#[test]
fn the_menu_and_the_notice_draw_with_and_without_templates() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    let ctx = egui::Context::default();
    for round in 0..2 {
        if round == 1 {
            state
                .templates(&store)
                .save("Mine", "", &card.appearance())
                .expect("saved");
            state.say("Applied “Mine”.");
        }
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                menu(ui, &mut state, &store, &mut card);
                notice(ui, &mut state);
            });
            output.textures_delta.clear();
        }
    }
    assert!(state.notice.is_some());
    // A notice lapses on its own.
    state.notice.as_mut().expect("notice").at =
        Instant::now() - NOTICE_LIFETIME - Duration::from_secs(1);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| notice(ui, &mut state));
    output.textures_delta.clear();
    assert!(state.notice.is_none());
}

#[test]
fn a_preset_applies_without_any_saved_template() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    let entries = state.templates(&store).book().entries();
    assert_eq!(entries.len(), BUILT_INS.len());
    card.apply_template(&entries[0].appearance, state.scope);
    assert_eq!(card.appearance().canvas, entries[0].appearance.canvas);
    assert_eq!(card.appearance().style.chart_type, ChartType::Candles);
}

#[test]
fn the_manager_draws_with_a_template_chosen_for_new_charts() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    let id = state
        .templates(&store)
        .save("Kept", "", &card.appearance())
        .expect("saved");
    state
        .templates(&store)
        .set_default(Some(id))
        .expect("chosen");
    state.dialog = Some(Dialog::Manage(Manage::default()));
    run(&mut state, &store, &mut card, None);
    assert!(state.has_dialog());
}

#[test]
fn manager_previews_without_applying_until_enter() {
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    let before = card.appearance();
    let presets = state.entries(&store);
    state.open_manage();
    run(&mut state, &store, &mut card, Some(egui::Key::ArrowDown));
    assert_eq!(card.appearance(), before);
    assert!(state.applied.is_none());
    run(&mut state, &store, &mut card, Some(egui::Key::Enter));
    assert_eq!(state.applied, Some(state.scope));
    assert_eq!(
        card.appearance(),
        state.scope.merge(&before, &presets[1].appearance)
    );
    assert!(!state.has_dialog());
}

#[test]
#[ignore = "offline pictures"]
fn template_gallery() {
    use crate::ui::render_tests::Screen;
    let (store, mut state, mut card) = (shared(), TemplateState::default(), ChartCard::default());
    state
        .templates(&store)
        .save("Afternoon tape", "Fine grid", &card.appearance())
        .unwrap();
    let _restore = theme::RestoreDefaultTheme;
    let candles = super::super::style_preview::sample_candles();
    let preview = Preview::new(
        "TEST",
        local_charts_market_core::Timeframe::HOUR_1,
        &candles,
    );
    for (look, palette) in [
        ("dark", theme::AppTheme::Dark),
        ("light", theme::AppTheme::Light),
    ] {
        for (width, height) in [(1536., 832.), (760., 520.)] {
            for scale in [1., 1.5] {
                let mut screen = Screen::new(vec2(width, height));
                screen.run(vec![], |_| {});
                screen.ctx.set_pixels_per_point(scale);
                theme::apply(&screen.ctx, palette);
                for name in ["manage", "save"] {
                    if name == "save" {
                        state.open_save()
                    } else {
                        state.open_manage()
                    }
                    let mut draw = |ui: &mut Ui| {
                        dialogs(ui.ctx(), &mut state, &store, &mut card, preview);
                    };
                    for _ in 0..4 {
                        screen.run(vec![], &mut draw);
                    }
                    let frame = screen.run(vec![], &mut draw);
                    screen.save(&format!("templates-{name}-{width}-{look}-{scale}"), frame);
                }
            }
        }
    }
}

#[test]
fn clicking_a_preview_does_not_change_the_chart_and_scope_applies_to_the_selection() {
    use crate::ui::render_tests::Clicker;
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    let before = card.appearance();
    let presets = state.entries(&store);
    let target = &presets[1];
    state.open_manage();
    let mut screen = Clicker::new(vec2(1100., 720.));
    let mut draw = |ui: &mut Ui| {
        dialogs(ui.ctx(), &mut state, &store, &mut card, Preview::default());
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text(&target.name, &mut draw);
    screen.click_text(ApplyScope::ColorsAndCanvas.label(), &mut draw);
    screen.click_text("Cancel", &mut draw);
    drop(draw);
    assert!(!state.has_dialog());
    assert_eq!(card.appearance(), before);
    assert_eq!(state.scope, ApplyScope::ColorsAndCanvas);
    state.open_manage();
    let mut draw = |ui: &mut Ui| {
        dialogs(ui.ctx(), &mut state, &store, &mut card, Preview::default());
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text(&target.name, &mut draw);
    screen.click_top_text("Apply", &mut draw);
    drop(draw);
    assert_eq!(
        card.appearance(),
        state.scope.merge(&before, &target.appearance)
    );
    assert_eq!(card.appearance().style.chart_type, ChartType::Bars);
    assert!(!state.has_dialog());
}

#[test]
fn a_template_preview_reads_the_last_source_price_and_no_future_bar() {
    use crate::ui::render_tests::Screen;
    let bars = super::super::style_preview::sample_candles();
    let mut screen = Screen::new(vec2(600., 280.));
    let look = ChartAppearance::default();
    let preview = Preview::new(
        "TEST",
        local_charts_market_core::Timeframe::HOUR_1,
        &bars[..20],
    );
    let output = screen.run(vec![], |ui| preview.show(ui, &look, 220.));
    let words = Screen::words(&output);
    assert!(
        words.contains(&look.price_format().format(bars[19].close)),
        "{words:?}"
    );
    assert!(!words.contains(&look.price_format().format(bars[25].close)));
}

#[test]
fn saving_a_look_without_bars_does_not_suggest_market_data() {
    use crate::ui::render_tests::Screen;
    let (store, mut state, mut card) = (shared(), TemplateState::default(), styled_card());
    state.open_save();
    let mut screen = Screen::new(vec2(720., 540.));
    let mut draw = |ui: &mut Ui| {
        dialogs(ui.ctx(), &mut state, &store, &mut card, Preview::default());
    };
    for _ in 0..3 {
        screen.run(vec![], &mut draw);
    }
    let words = Screen::words(&screen.run(vec![], &mut draw));
    assert!(
        words.iter().any(|word| word == "No bars on the chart yet"),
        "{words:?}"
    );
    screen.run(vec![egui::Event::Text("Evening".into())], &mut draw);
    screen.run(vec![press(egui::Key::Enter)], &mut draw);
    assert_eq!(state.templates(&store).book().saved()[0].name, "Evening");
}
