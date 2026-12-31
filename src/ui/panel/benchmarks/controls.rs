//! Header controls, Industry/Commodity filter bar, Manage Hidden Items drawer, and Optional Local
//! API Keys drawer. Flat monochrome style, zero blue, every pull-down via `kit::fitted_menu`.

use super::{BenchmarksEvent, BenchmarksView};
use crate::i18n::{tr, tr_n};
use crate::model::panel::benchmarks::{
    BenchmarksSnapshot, CATALOG, CommodityGroup, Industry, OptionalProvider, SectionTab, ViewMode,
    catalog::categories_for,
};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::theme;
use eframe::egui::{self, Align, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

pub(super) fn show_header(
    ui: &mut Ui,
    view: &mut BenchmarksView,
    snapshot: &BenchmarksSnapshot,
    commodities_only: bool,
    events: &mut Vec<BenchmarksEvent>,
) {
    let width = ui.available_width();
    let narrow = width < 520.0;

    // Row 1: Section tab (Benchmarks | Commodities) + 3-mode switcher (Table | Split | Graph) +
    // Search box + utility buttons (Hidden count, Optional keys, Refresh).
    // Uses pure flowing `horizontal_wrapped` (never nested `right_to_left`) so narrow & medium
    // widths wrap cleanly onto a second row with zero overlap.
    egui::Frame::new()
        .inner_margin(Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);

                if !commodities_only {
                    let prev_section = view.section;
                    kit::segmented(
                        ui,
                        ui.scope_id().with("benchmarks-section-tab"),
                        &[
                            (SectionTab::Benchmarks, SectionTab::Benchmarks.label()),
                            (SectionTab::Commodities, SectionTab::Commodities.label()),
                        ],
                        &mut view.section,
                    );
                    if view.section != prev_section {
                        view.selected_id = super::first_visible_or_default(
                            snapshot,
                            view.section == SectionTab::Commodities,
                        );
                    }
                }

                // 3-Mode View Switcher: Table | Split | Graph
                kit::segmented(
                    ui,
                    ui.scope_id().with("benchmarks-view-mode"),
                    &[
                        (ViewMode::Table, ViewMode::Table.label()),
                        (ViewMode::Split, ViewMode::Split.label()),
                        (ViewMode::Graph, ViewMode::Graph.label()),
                    ],
                    &mut view.mode,
                );

                // Compact search input sized to match the 24pt controls beside it.
                let search_w: f32 = if narrow { 132.0 } else { 172.0 };
                let search_id = ui.scope_id().with("benchmarks-search");
                let focused = ui.memory(|m| m.has_focus(search_id));
                egui::Frame::new()
                    .fill(theme::card_fill(focused))
                    .stroke(Stroke::new(1.0, theme::card_border(focused)))
                    .corner_radius(6)
                    .inner_margin(Margin::symmetric(7, 2))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
                            let (icon_rect, _) =
                                ui.allocate_exact_size(vec2(13.0, 18.0), Sense::hover());
                            icons::paint(
                                ui.painter(),
                                Rect::from_center_size(icon_rect.center(), Vec2::splat(12.5)),
                                Icon::Magnifier,
                                theme::text_secondary(),
                            );
                            ui.add(
                                kit::TextEdit::singleline(&mut view.search)
                                    .id(search_id)
                                    .frame(egui::Frame::NONE)
                                    .hint_text(kit::text(
                                        tr!("Filter series…"),
                                        size::CAPTION + 0.5,
                                        REGULAR,
                                        theme::text_tertiary(),
                                    ))
                                    .font(egui::FontId::proportional(size::CAPTION + 0.5))
                                    .text_color(theme::text_primary())
                                    .desired_width((search_w - 30.0).max(76.0)),
                            );
                        });
                    });

                // Manage hidden items toggle
                let hidden_n = if commodities_only || view.section == SectionTab::Commodities {
                    snapshot.prefs.hidden_commodities_count(CATALOG)
                } else {
                    snapshot.prefs.hidden_series_count(CATALOG)
                };
                let hidden_label = if hidden_n > 0 {
                    tr!("Hidden ({count})", count = hidden_n)
                } else {
                    tr!("Manage items").to_owned()
                };
                if pill_toggle(
                    ui,
                    "benchmarks-hidden-btn",
                    Icon::EyeSlash,
                    &hidden_label,
                    view.show_hidden_drawer,
                )
                .clicked()
                {
                    view.show_hidden_drawer = !view.show_hidden_drawer;
                    if view.show_hidden_drawer {
                        view.show_keys_drawer = false;
                    }
                }

                // Optional local API Keys drawer toggle
                let configured_count = OptionalProvider::ALL
                    .iter()
                    .filter(|&&p| snapshot.keys.is_configured(p))
                    .count();
                let keys_label = if configured_count > 0 {
                    tr!("Keys ({count})", count = configured_count)
                } else {
                    tr!("API keys").to_owned()
                };
                if pill_toggle(
                    ui,
                    "benchmarks-keys-btn",
                    Icon::Key,
                    &keys_label,
                    view.show_keys_drawer,
                )
                .clicked()
                {
                    view.show_keys_drawer = !view.show_keys_drawer;
                    if view.show_keys_drawer {
                        view.show_hidden_drawer = false;
                    }
                }

                // Refresh button
                let refresh_btn = icons::button(
                    ui,
                    Icon::ResetView,
                    24.0,
                    theme::text_secondary(),
                    tr!("Refresh benchmarks"),
                );
                if refresh_btn.clicked() {
                    let ids = view.active_fetch_ids(snapshot, commodities_only);
                    events.push(BenchmarksEvent::Refresh(ids));
                }
            });
        });

    kit::divider(ui);

    // Row 2: Industry → Category pills (or Commodity Group pills in Commodities view).
    egui::Frame::new()
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            let effective_commodities =
                commodities_only || view.section == SectionTab::Commodities;
            if effective_commodities {
                show_commodity_filters(ui, view, width < 680.0);
            } else {
                show_industry_filters(ui, view, snapshot, width < 780.0);
            }
        });

    kit::divider(ui);
}

fn show_industry_filters(
    ui: &mut Ui,
    view: &mut BenchmarksView,
    snapshot: &BenchmarksSnapshot,
    use_menu: bool,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
        if use_menu {
            let current = view
                .industry
                .map_or(tr!("All industries"), Industry::title);
            let mut labels: Vec<&str> = Vec::with_capacity(Industry::ALL.len() + 1);
            labels.push(tr!("All industries"));
            for ind in Industry::ALL {
                labels.push(ind.title());
            }
            let btn = picker_chip(ui, "industry-picker", current, view.industry.is_some());
            kit::fitted_menu(ui, &btn, egui::RectAlign::BOTTOM_START, &labels, |ui| {
                if kit::menu_item_marked(ui, Icon::Check, tr!("All industries"), view.industry.is_none()) {
                    view.industry = None;
                    view.category = None;
                    ui.close();
                }
                kit::menu_separator(ui);
                for ind in Industry::ALL {
                    if snapshot.prefs.is_industry_hidden(ind) {
                        continue;
                    }
                    if kit::menu_item_marked(ui, Icon::Check, ind.title(), view.industry == Some(ind)) {
                        view.industry = Some(ind);
                        view.category = None;
                        ui.close();
                    }
                }
            });
        } else {
            if filter_chip(ui, "ind-all", tr!("All"), view.industry.is_none()).clicked() {
                view.industry = None;
                view.category = None;
            }
            for ind in Industry::ALL {
                if snapshot.prefs.is_industry_hidden(ind) {
                    continue;
                }
                if filter_chip(ui, ind.key(), ind.short_title(), view.industry == Some(ind))
                    .clicked()
                {
                    if view.industry == Some(ind) {
                        view.industry = None;
                        view.category = None;
                    } else {
                        view.industry = Some(ind);
                        view.category = None;
                    }
                }
            }
        }

        // Nested Category pull-down when a specific industry is active.
        if let Some(ind) = view.industry {
            let cats = categories_for(ind);
            let all_cats = tr!("All categories");
            let current = view.category.as_deref().unwrap_or(all_cats);
            let mut labels: Vec<&str> = Vec::with_capacity(cats.len() + 1);
            labels.push(all_cats);
            labels.extend(cats.iter().copied());
            let btn = picker_chip(ui, "category-picker", current, view.category.is_some());
            kit::fitted_menu(ui, &btn, egui::RectAlign::BOTTOM_START, &labels, |ui| {
                if kit::menu_item_marked(ui, Icon::Check, all_cats, view.category.is_none()) {
                    view.category = None;
                    ui.close();
                }
                kit::menu_separator(ui);
                for cat in &cats {
                    if kit::menu_item_marked(
                        ui,
                        Icon::Check,
                        cat,
                        view.category.as_deref() == Some(*cat),
                    ) {
                        view.category = Some((*cat).to_owned());
                        ui.close();
                    }
                }
            });
        }

        // Subtle live loading count indicator on the right
        if snapshot.loading_count > 0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = tr_n!(
                    snapshot.loading_count,
                    "Updating {count} series…",
                    "Updating {count} series…"
                );
                ui.label(kit::text(&text, size::CAPTION, REGULAR, theme::text_tertiary()));
            });
        }
    });
}

fn show_commodity_filters(ui: &mut Ui, view: &mut BenchmarksView, use_menu: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
        if use_menu {
            let all_label = tr!("All commodities");
            let current = view
                .commodity_group
                .map_or(all_label, CommodityGroup::title);
            let mut labels: Vec<&str> = Vec::with_capacity(CommodityGroup::ALL.len() + 1);
            labels.push(all_label);
            for g in CommodityGroup::ALL {
                labels.push(g.title());
            }
            let btn = picker_chip(
                ui,
                "commodity-group-picker",
                current,
                view.commodity_group.is_some(),
            );
            kit::fitted_menu(ui, &btn, egui::RectAlign::BOTTOM_START, &labels, |ui| {
                if kit::menu_item_marked(ui, Icon::Check, all_label, view.commodity_group.is_none())
                {
                    view.commodity_group = None;
                    ui.close();
                }
                kit::menu_separator(ui);
                for g in CommodityGroup::ALL {
                    if kit::menu_item_marked(
                        ui,
                        Icon::Check,
                        g.title(),
                        view.commodity_group == Some(g),
                    ) {
                        view.commodity_group = Some(g);
                        ui.close();
                    }
                }
            });
        } else {
            if filter_chip(ui, "comm-all", tr!("All"), view.commodity_group.is_none()).clicked() {
                view.commodity_group = None;
            }
            for g in CommodityGroup::ALL {
                if filter_chip(
                    ui,
                    g.key(),
                    g.title(),
                    view.commodity_group == Some(g),
                )
                .clicked()
                {
                    if view.commodity_group == Some(g) {
                        view.commodity_group = None;
                    } else {
                        view.commodity_group = Some(g);
                    }
                }
            }
        }
    });
}

pub(super) fn show_hidden_drawer(
    ui: &mut Ui,
    view: &mut BenchmarksView,
    snapshot: &BenchmarksSnapshot,
    commodities_only: bool,
    events: &mut Vec<BenchmarksEvent>,
) {
    let prefs = &snapshot.prefs;
    egui::Frame::new()
        .fill(theme::card_fill(false))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(kit::text(
                    tr!("Manage visible items & categories"),
                    size::BODY,
                    SEMIBOLD,
                    theme::text_primary(),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::button(
                        ui,
                        Icon::Xmark,
                        20.0,
                        theme::text_secondary(),
                        tr!("Close"),
                    )
                    .clicked()
                    {
                        view.show_hidden_drawer = false;
                    }
                    let total_hidden = prefs.hidden_series_count(CATALOG);
                    if total_hidden > 0
                        && kit::sheet_button(ui, tr!("Restore all"), false, true).clicked()
                    {
                        events.push(BenchmarksEvent::RestoreAllHidden);
                    }
                });
            });
            ui.add_space(6.0);

            if !commodities_only && view.section == SectionTab::Benchmarks {
                ui.label(kit::text(
                    tr!("Industries (click to hide or show an entire industry)"),
                    size::CAPTION,
                    MEDIUM,
                    theme::text_secondary(),
                ));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    for ind in Industry::ALL {
                        let hidden = prefs.is_industry_hidden(ind);
                        let resp = toggle_visibility_chip(ui, ind.key(), ind.short_title(), !hidden);
                        if resp.clicked() {
                            if hidden {
                                events.push(BenchmarksEvent::ShowIndustry(ind));
                            } else {
                                events.push(BenchmarksEvent::HideIndustry(ind));
                            }
                        }
                    }
                });
                ui.add_space(8.0);
            }

            // Hidden categories
            if !prefs.hidden_categories.is_empty() {
                ui.label(kit::text(
                    tr!("Hidden categories"),
                    size::CAPTION,
                    MEDIUM,
                    theme::text_secondary(),
                ));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    for ind in Industry::ALL {
                        for cat in categories_for(ind) {
                            if prefs
                                .hidden_categories
                                .contains(&crate::model::panel::benchmarks::category_key(ind, cat))
                            {
                                let label = format!("{} · {}", ind.short_title(), cat);
                                if restore_chip(ui, ("cat", ind.key(), cat), &label).clicked() {
                                    events.push(BenchmarksEvent::ShowCategory(ind, cat));
                                }
                            }
                        }
                    }
                });
                ui.add_space(8.0);
            }

            // Hidden individual series
            let hidden_items: Vec<_> = CATALOG
                .iter()
                .filter(|s| prefs.hidden_series.contains(s.id))
                .collect();
            if hidden_items.is_empty() && prefs.hidden_categories.is_empty() && prefs.hidden_industries.is_empty() {
                ui.label(kit::text(
                    tr!("All series and categories are visible. Right-click any row or click its eye icon to hide it."),
                    size::CAPTION + 0.5,
                    REGULAR,
                    theme::text_secondary(),
                ));
            } else if !hidden_items.is_empty() {
                ui.label(kit::text(
                    tr!("Hidden series (click to restore)"),
                    size::CAPTION,
                    MEDIUM,
                    theme::text_secondary(),
                ));
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                    for s in hidden_items {
                        let label = format!("{} ({})", s.name, s.short_code);
                        if restore_chip(ui, ("ser", s.id), &label).clicked() {
                            events.push(BenchmarksEvent::ShowSeries(s.id));
                        }
                    }
                });
            }
        });
    kit::divider(ui);
}

pub(super) fn show_keys_drawer(
    ui: &mut Ui,
    view: &mut BenchmarksView,
    snapshot: &BenchmarksSnapshot,
    events: &mut Vec<BenchmarksEvent>,
) {
    egui::Frame::new()
        .fill(theme::card_fill(false))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(kit::text(
                    tr!("Optional local API keys"),
                    size::BODY,
                    SEMIBOLD,
                    theme::text_primary(),
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::button(
                        ui,
                        Icon::Xmark,
                        20.0,
                        theme::text_secondary(),
                        tr!("Close"),
                    )
                    .clicked()
                    {
                        view.show_keys_drawer = false;
                    }
                });
            });
            ui.add_space(3.0);
            ui.label(kit::text(
                tr!("Stored strictly locally in your OS credential store, never synced, and sent only to each provider's own endpoint."),
                size::CAPTION,
                REGULAR,
                theme::text_secondary(),
            ));
            ui.add_space(8.0);

            egui::ScrollArea::vertical()
                .id_salt("benchmarks-keys-scroll")
                .max_height(240.0)
                .show(ui, |ui| {
                    for (idx, provider) in OptionalProvider::ALL.into_iter().enumerate() {
                        let configured = snapshot.keys.is_configured(provider);
                        egui::Frame::new()
                            .fill(theme::background())
                            .stroke(Stroke::new(1.0, theme::card_border(false)))
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(kit::text(
                                        provider.name(),
                                        size::BODY,
                                        SEMIBOLD,
                                        theme::text_primary(),
                                    ));
                                    ui.add_space(6.0);
                                    if configured {
                                        kit::status_badge(ui, tr!("Configured"), Tone::Good);
                                    } else {
                                        kit::status_badge(ui, tr!("Key optional"), Tone::Neutral);
                                    }
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(kit::text(
                                            provider.host(),
                                            size::CAPTION,
                                            REGULAR,
                                            theme::text_tertiary(),
                                        ));
                                    });
                                });
                                ui.add_space(2.0);
                                ui.label(kit::text(
                                    provider.description(),
                                    size::CAPTION,
                                    REGULAR,
                                    theme::text_secondary(),
                                ));
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                                    let field_id = ui.scope_id().with(("opt-key", provider.key()));
                                    let focused = ui.memory(|m| m.has_focus(field_id));
                                    let field_w = (ui.available_width() - 150.0).max(120.0);
                                    kit::field_frame(focused).show(ui, |ui| {
                                        ui.add(
                                            kit::TextEdit::singleline(&mut view.key_drafts[idx])
                                                .id(field_id)
                                                .password(true)
                                                .frame(egui::Frame::NONE)
                                                .hint_text(kit::text(
                                                    if configured {
                                                        tr!("Enter new key to replace…")
                                                    } else {
                                                        tr!("Paste local API key…")
                                                    },
                                                    size::CAPTION + 1.0,
                                                    REGULAR,
                                                    theme::text_tertiary(),
                                                ))
                                                .font(egui::FontId::proportional(size::CAPTION + 1.0))
                                                .text_color(theme::text_primary())
                                                .desired_width(field_w),
                                        );
                                    });
                                    let can_save = !view.key_drafts[idx].trim().is_empty();
                                    if kit::sheet_button(ui, tr!("Save"), true, can_save).clicked() {
                                        let key = std::mem::take(&mut view.key_drafts[idx]);
                                        events.push(BenchmarksEvent::SaveOptionalKey(provider, key));
                                    }
                                    if configured
                                        && kit::sheet_button(ui, tr!("Remove"), false, true).clicked()
                                    {
                                        view.key_drafts[idx].clear();
                                        events.push(BenchmarksEvent::SaveOptionalKey(
                                            provider,
                                            String::new(),
                                        ));
                                    }
                                });
                                if let Some((fb_p, msg, is_err)) = &view.key_feedback
                                    && *fb_p == provider
                                {
                                    ui.add_space(4.0);
                                    ui.label(kit::text(
                                        msg,
                                        size::CAPTION,
                                        MEDIUM,
                                        if *is_err { theme::down() } else { theme::up() },
                                    ));
                                }
                            });
                        ui.add_space(6.0);
                    }
                });
        });
    kit::divider(ui);
}

fn pill_toggle(ui: &mut Ui, id_salt: &str, icon: Icon, label: &str, active: bool) -> egui::Response {
    let galley = kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        if active { SEMIBOLD } else { MEDIUM },
        if active {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
        f32::INFINITY,
    );
    let w = galley.size().x + 30.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    let resp = crate::ui::accessibility::button(resp, label, true)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = resp.hovered();
    let fill = if active {
        theme::selected_tint(true)
    } else if hovered {
        theme::card_fill(true)
    } else {
        theme::card_fill(false)
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    ui.painter().rect_stroke(
        rect,
        6.0,
        Stroke::new(1.0, theme::card_border(active || hovered)),
        StrokeKind::Inside,
    );
    let fg = if active || hovered {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), Vec2::splat(12.5)),
        icon,
        fg,
    );
    ui.painter().galley(
        pos2(rect.left() + 22.0, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    let _ = id_salt;
    resp
}

fn filter_chip(ui: &mut Ui, id_salt: &str, label: &str, active: bool) -> egui::Response {
    let fg = if active {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let galley = kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        if active { SEMIBOLD } else { MEDIUM },
        fg,
        f32::INFINITY,
    );
    let w = galley.size().x + 18.0;
    let (rect, _resp) = ui.allocate_exact_size(vec2(w, 23.0), Sense::click());
    let resp = ui
        .interact(rect, ui.scope_id().with(("chip", id_salt)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = crate::ui::accessibility::button(resp, label, true);
    let hovered = resp.hovered();
    let fill = if active {
        theme::selected_tint(true)
    } else if hovered {
        theme::ink(14)
    } else {
        theme::card_fill(false)
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    ui.painter().rect_stroke(
        rect,
        6.0,
        Stroke::new(
            1.0,
            if active {
                theme::text_secondary()
            } else {
                theme::card_border(hovered)
            },
        ),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        if active || hovered {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    resp
}

fn picker_chip(ui: &mut Ui, id_salt: &str, label: &str, active: bool) -> egui::Response {
    let fg = if active {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let galley = kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        if active { SEMIBOLD } else { MEDIUM },
        fg,
        180.0,
    );
    let w = galley.size().x + 28.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 23.0), Sense::hover());
    let resp = ui
        .interact(rect, ui.scope_id().with(("pick", id_salt)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = crate::ui::accessibility::button(resp, label, true);
    let hovered = resp.hovered();
    ui.painter().rect_filled(
        rect,
        6.0,
        if active {
            theme::selected_tint(true)
        } else {
            theme::card_fill(hovered)
        },
    );
    ui.painter().rect_stroke(
        rect,
        6.0,
        Stroke::new(1.0, theme::card_border(active || hovered)),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(rect.left() + 8.0, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.right() - 10.0, rect.center().y), Vec2::splat(11.0)),
        Icon::ChevronDown,
        theme::text_secondary(),
    );
    resp
}

fn toggle_visibility_chip(
    ui: &mut Ui,
    id_salt: &str,
    label: &str,
    visible: bool,
) -> egui::Response {
    let fg = if visible {
        theme::text_primary()
    } else {
        theme::text_tertiary()
    };
    let galley = kit::galley(ui, label, size::CAPTION, MEDIUM, fg, f32::INFINITY);
    let w = galley.size().x + 28.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    let resp = ui
        .interact(rect, ui.scope_id().with(("vis", id_salt)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().rect_filled(
        rect,
        5.0,
        if visible {
            theme::background()
        } else {
            theme::ink(10)
        },
    );
    ui.painter().rect_stroke(
        rect,
        5.0,
        Stroke::new(1.0, theme::card_border(resp.hovered())),
        StrokeKind::Inside,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 10.0, rect.center().y), Vec2::splat(11.5)),
        if visible { Icon::Eye } else { Icon::EyeSlash },
        fg,
    );
    ui.painter().galley(
        pos2(rect.left() + 20.0, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    resp
}

fn restore_chip(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
) -> egui::Response {
    let galley = kit::galley(
        ui,
        label,
        size::CAPTION,
        MEDIUM,
        theme::text_primary(),
        220.0,
    );
    let w = galley.size().x + 26.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    let resp = ui
        .interact(rect, ui.scope_id().with(id_salt), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter()
        .rect_filled(rect, 5.0, theme::card_fill(resp.hovered()));
    ui.painter().rect_stroke(
        rect,
        5.0,
        Stroke::new(1.0, theme::card_border(resp.hovered())),
        StrokeKind::Inside,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 10.0, rect.center().y), Vec2::splat(11.0)),
        Icon::Eye,
        theme::text_secondary(),
    );
    ui.painter().galley(
        pos2(rect.left() + 19.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme::text_primary(),
    );
    resp
}
