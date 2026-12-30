//! Offline, full-window snapshots of the actual tab. A complete local ledger
//! keeps the host from needing to backfill history. Quotes, FX, trends and
//! chart candles are local fixtures, including in the menus and detail sheet.
use super::*;
mod fixtures;
mod interactions;
use crate::i18n::{Locale, with_locale};
use crate::ui::render_tests::{Clicker, gallery_dir};
pub(super) use fixtures::quote;
use fixtures::{page, variant};

fn context_menu(screen: &mut Clicker, ticker: &str, body: &mut impl FnMut(&mut egui::Ui)) {
    let pos = screen.rects_of(ticker)[0].center();
    screen.frame(vec![egui::Event::PointerMoved(pos)], body);
    for pressed in [true, false] {
        screen.frame(
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
            body,
        );
    }
    for _ in 0..2 {
        screen.frame(vec![], body);
    }
}

fn scroll_down(screen: &mut Clicker, point: egui::Pos2, body: &mut impl FnMut(&mut egui::Ui)) {
    screen.frame(
        vec![
            egui::Event::PointerMoved(point),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                delta: egui::vec2(0., -1800.),
                modifiers: Default::default(),
            },
        ],
        body,
    );
    screen.frame(vec![egui::Event::PointerGone], body);
    for _ in 0..35 {
        screen.frame(vec![], body);
    }
}

fn capture(scene: &str, lang: &str, name: &str, look: theme::AppTheme, width: usize, scale: f32) {
    let size = egui::vec2(
        width as f32 / scale,
        (width as f32 * 0.56).clamp(720., 1080.) / scale,
    );
    let mut screen = Clicker::new(size);
    screen.frame(vec![], &mut |_| {});
    let ctx = screen.context();
    theme::apply(&ctx, look);
    egui_extras::install_image_loaders(&ctx);
    ctx.set_pixels_per_point(scale);
    let (mut tab, mut host) = page(&ctx, scene);
    if !host.snapshot().transactions.is_empty() && scene != "archived" {
        wait_until("the offline tab projection", || {
            screen.frame(vec![], &mut |ui| tab.ui(ui, &mut host));
            tab.quote_feed.state().projection.is_some()
        });
    }
    variant(&mut tab, &host, scene);
    if matches!(scene, "edit" | "duplicate") {
        tab.open_editor(
            if scene == "edit" {
                EditorMode::Edit
            } else {
                EditorMode::Duplicate
            },
            host.snapshot().transactions[0].id,
            host.snapshot(),
            &HashMap::new(),
        );
    }
    let store = host.store().clone();
    let mut body = |ui: &mut egui::Ui| tab.ui(ui, &mut host);
    for _ in 0..4 {
        screen.frame(vec![], &mut body);
    }
    assert_eq!(ctx.pixels_per_point(), scale);
    match scene {
        "picker-feeds" | "picker-providers" => {
            let count =
                crate::ui::chart::symbol_picker::feeds::Feeds::load(&store.lock().unwrap(), None)
                    .visible
                    .len();
            screen.click(&tr!("Feeds · {count}", count = count), &mut body);
            assert!(screen.words().iter().any(|s| s == tr!("Search feeds")));
            if scene == "picker-providers" {
                scroll_down(
                    &mut screen,
                    egui::pos2(size.x / 2., size.y * 0.35),
                    &mut body,
                );
            }
        }
        "types" => screen.click(tr!("All Types"), &mut body),
        "assets" => screen.click(tr!("All Assets"), &mut body),
        "page-size" => screen.click(&tr!("{size} per page", size = 100), &mut body),
        "holdings-menu" => context_menu(&mut screen, "ALDR", &mut body),
        "transactions-menu" => context_menu(&mut screen, "BRCH", &mut body),
        "portfolios" => screen.click(tr!("Choose portfolio"), &mut body),
        "currency" => screen.click(tr!("Reporting currency"), &mut body),
        "import" => screen.click(tr!("Import or Export"), &mut body),
        "preview" | "positions" | "metrics" | "matching-fees" => {
            let point = if scene == "matching-fees" {
                egui::pos2(size.x / 2., size.y / 2.)
            } else {
                egui::pos2(6., size.y - 14.)
            };
            scroll_down(&mut screen, point, &mut body);
        }
        _ => {}
    }
    if matches!(
        scene,
        "types"
            | "assets"
            | "page-size"
            | "holdings-menu"
            | "transactions-menu"
            | "portfolios"
            | "currency"
            | "import"
    ) {
        assert!(screen.popup_open(), "{scene} must show its menu");
    }
    assert!(
        !screen
            .words()
            .iter()
            .any(|word| word.contains("First use of ")),
        "duplicate egui IDs in {scene} {lang} {width} {scale}"
    );
    screen.save(
        &format!(
            "portfolio-{scene}-{lang}-{name}-{width}-{}",
            (scale * 100.) as i32
        ),
        &mut body,
    );
}

fn matrix(scenes: &[&str]) {
    if gallery_dir().is_none() {
        return;
    }
    let _theme = theme::RestoreDefaultTheme;
    for lang in ["en", "de", "en-XA"] {
        with_locale(Locale::from_tag(lang).unwrap(), || {
            for (name, look) in [
                ("dark", theme::AppTheme::Dark),
                ("light", theme::AppTheme::Light),
            ] {
                for width in [1280, 620, 960, 1920] {
                    for scale in [1., 1.5, 2.] {
                        if lang != "de" && (width != 1280 || scale != 1.) {
                            continue;
                        }
                        for scene in scenes {
                            capture(scene, lang, name, look, width, scale);
                        }
                    }
                }
            }
        });
    }
}

#[test]
#[ignore = "writes the full Portfolio design matrix; set DEGENVIEW_GALLERY_DIR"]
fn portfolio_design_gallery() {
    matrix(&[
        "overview",
        "holdings",
        "transactions",
        "statistics",
        "hidden-overview",
        "hidden-holdings",
        "hidden-transactions",
        "hidden-statistics",
        "empty-portfolios",
        "empty-overview",
        "empty-holdings",
        "empty-transactions",
        "empty-statistics",
        "positions",
        "preview",
        "metrics",
        "columns",
        "filtered",
        "no-match",
        "no-entries",
        "activity",
        "paged",
        "week",
        "year",
        "all-time",
        "long-name",
    ]);
}

#[test]
#[ignore = "writes the full Portfolio design matrix; set DEGENVIEW_GALLERY_DIR"]
fn portfolio_design_gallery_sheets() {
    matrix(&[
        "asset",
        "manage",
        "create",
        "edit",
        "delete",
        "duplicate",
        "csv",
        "csv-errors",
        "csv-empty",
        "csv-failed",
        "csv-importing",
        "matching",
        "matching-fees",
        "matched",
        "notice",
        "import-notice",
    ]);
}

#[test]
#[ignore = "writes the full Portfolio design matrix; set DEGENVIEW_GALLERY_DIR"]
fn portfolio_design_gallery_menus() {
    matrix(&[
        "portfolios",
        "currency",
        "import",
        "types",
        "assets",
        "page-size",
        "holdings-menu",
        "transactions-menu",
        "picker",
        "picker-stocks",
        "picker-predictions",
        "picker-results",
        "picker-selected",
        "picker-no-results",
        "picker-feeds",
        "picker-providers",
    ]);
}

#[test]
#[ignore = "writes missing prices, intraday, archived and closed Portfolio states"]
fn portfolio_design_gallery_data() {
    matrix(&[
        "all",
        "archived",
        "day",
        "stale",
        "cached",
        "missing-overview",
        "missing-holdings",
        "partial-overview",
        "partial-statistics",
        "no-prices",
        "missing-statistics",
        "no-history",
        "invalid",
        "closed-overview",
        "closed-holdings",
        "closed-statistics",
        "loading-overview",
        "loading-holdings",
        "loading-transactions",
        "loading-statistics",
        "failed-overview",
        "failed-transactions",
    ]);
}
