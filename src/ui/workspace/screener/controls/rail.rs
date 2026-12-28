//! Presets and the alphabetical catalog share the left rail. Applied conditions
//! stay with the results, even when the catalog or editor is closed.
use super::*;

pub(in super::super) fn layout(
    ui: &mut Ui,
    prefs: &mut Preferences,
    hidden: &mut bool,
    desk: &mut criteria::Desk,
) -> Option<Rect> {
    let frame = ui.available_rect_before_wrap();
    let narrow = frame.width() < 850.0;
    ui.painter().rect_filled(frame, 0.0, theme::background());
    if *hidden {
        return Some(frame);
    }
    let width = if narrow {
        frame.width()
    } else {
        (frame.width() * 0.17).clamp(224.0, 264.0)
    };
    let side = frame.with_max_x(frame.left() + width);
    ui.painter().vline(
        side.right(),
        side.y_range(),
        Stroke::new(1.0, theme::ink(27)),
    );
    let available = frame.right() - side.right();
    if desk.draft.is_some() && (narrow || available < 245.) {
        desk.show_editor(ui, prefs, frame);
        return None;
    }
    let root = ui;
    let ui = &mut root.new_child(egui::UiBuilder::new().max_rect(side));
    ui.set_clip_rect(ui.clip_rect().intersect(side));
    let title = strip(ui, 60.0);
    let y = title.center().y;
    let mut x = title.left() + 20.0;
    // Over the results it is a page of its own, which a back arrow leaves. Beside them it folds.
    let end = at(title.right() - 44.0, y, 30.0, 30.0);
    let (place, glyph, name) = if narrow {
        let back = at(title.left() + 8.0, y, 30.0, 30.0);
        x = back.right() + 6.0;
        (back, Icon::ChevronLeft, tr!("Results"))
    } else {
        (end, Icon::RectLeft, tr!("Filters"))
    };
    let toggle = hit(ui, place, "fold-rail", name).on_hover_text(name);
    hover(ui, &toggle);
    icon(
        ui,
        toggle.rect.center().x,
        y,
        if narrow { 14.0 } else { 17.0 },
        glyph,
        theme::text_secondary(),
    );
    if toggle.clicked() {
        *hidden = true;
        desk.draft = None;
    }
    let fg = theme::text_primary();
    let headline = if desk.browse && narrow {
        let presets = hit(ui, end, "presets-back", tr!("Presets")).on_hover_text(tr!("Presets"));
        hover(ui, &presets);
        icon(
            ui,
            presets.rect.center().x,
            y,
            16.0,
            Icon::List,
            theme::text_secondary(),
        );
        if presets.clicked() {
            desk.switch();
        }
        tr!("All filters")
    } else if desk.browse {
        let back = hit(
            ui,
            at(x - 10., y, (end.left() - x).max(25.), 32.),
            "presets-back",
            tr!("Presets"),
        )
        .on_hover_text(tr!("Presets"));
        icon(
            ui,
            x + 2.,
            y,
            14.,
            Icon::ChevronLeft,
            if back.hovered() {
                fg
            } else {
                theme::text_secondary()
            },
        );
        x += 19.;
        if back.clicked() {
            desk.switch();
        }
        tr!("All filters")
    } else {
        tr!("Stock screener")
    };
    let text = kit::galley_fitted(
        ui,
        headline,
        17.0,
        kit::SEMIBOLD,
        fg,
        (end.left() - x - 6.0).max(1.0),
    );
    ui.painter()
        .galley(pos2(x, y - text.size().y / 2.0), text, fg);
    let compact = frame.height() < 765.0;
    if desk.browse {
        desk.catalog(ui, prefs);
    } else {
        egui::ScrollArea::vertical()
            .id_salt("preset-rail")
            .max_height((ui.available_height() - if desk.collapsed { 50. } else { 198. }).max(72.))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let title = strip(ui, 28.0).shrink2(vec2(12.0, 0.0));
                let toggle = hit(ui, title, "toggle-presets", tr!("Presets"));
                hover(ui, &toggle);
                icon(
                    ui,
                    title.left() + 13.,
                    title.center().y,
                    13.,
                    if desk.presets_hidden {
                        Icon::ChevronRight
                    } else {
                        Icon::ChevronDown
                    },
                    theme::text_secondary(),
                );
                if toggle.clicked() {
                    desk.presets_hidden = !desk.presets_hidden;
                }
                let title = title.with_min_x(title.left() + 26.);
                ma::label(
                    ui,
                    title,
                    tr!("Presets"),
                    false,
                    theme::text_secondary(),
                    12.0,
                    kit::MEDIUM,
                );
                if !desk.presets_hidden {
                    for p in Preset::ALL {
                        if p == Preset::Leaders {
                            ui.add_space(6.0);
                        }
                        let r =
                            strip(ui, if compact { 28.0 } else { 32.0 }).shrink2(vec2(9.0, 1.0));
                        let name = preset_name(p);
                        let star = at(r.right() - 27., r.center().y, 26., r.height());
                        let response = hit(ui, r.with_max_x(star.left()), ("preset-row", p), name);
                        let active = p == prefs.preset;
                        if response.clicked() {
                            prefs.preset = p;
                            desk.draft = None;
                            desk.cancel();
                        }
                        let color = if active || response.hovered() {
                            fg
                        } else {
                            fg.lerp_to_gamma(theme::text_secondary(), 0.45)
                        };
                        if active {
                            ui.painter().rect_filled(r, 5.0, theme::ink(23));
                        } else {
                            hover(ui, &response);
                        }
                        let glyph = match p {
                            Preset::SixMonths | Preset::ThreeMonths | Preset::OneMonth => {
                                Icon::Calendar
                            }
                            Preset::Leaders => Icon::ChartUptrend,
                            Preset::Breakout => Icon::ArrowUpRight,
                            Preset::Gap => Icon::LineDiagonal,
                            Preset::Pullback => Icon::ChartLine,
                            Preset::Tight => Icon::Bands,
                            Preset::Volume => Icon::BarChart,
                            Preset::Oversold => Icon::Gauge,
                            Preset::Liquid => Icon::Waveform,
                        };
                        let y = r.center().y;
                        icon(
                            ui,
                            r.left() + 18.0,
                            y,
                            14.5,
                            glyph,
                            if active { fg } else { theme::text_secondary() },
                        );
                        let label = r
                            .with_min_x(r.left() + 36.0)
                            .with_max_x(r.right() - if active { 46.0 } else { 27.0 });
                        let text = kit::galley(
                            ui,
                            name,
                            13.0,
                            if active { kit::SEMIBOLD } else { kit::MEDIUM },
                            color,
                            label.width(),
                        );
                        if text.elided {
                            response.clone().on_hover_text(name);
                        }
                        ui.painter().galley(
                            pos2(label.left(), y - text.size().y / 2.0),
                            text,
                            color,
                        );
                        if active {
                            icon(ui, r.right() - 37.0, y, 13.0, Icon::Check, fg);
                        }
                        pins::star(
                            ui,
                            prefs,
                            crate::model::screener::PinnedScreen::Preset(p),
                            star,
                            response.hovered(),
                            true,
                        );
                    }
                    ui.add_space(13.0);
                }
            });
        let sep = strip(ui, 1.0).shrink2(vec2(18.0, 0.0));
        rule(ui, sep);
        let heading = strip(ui, 42.0).shrink2(vec2(12.0, 5.0));
        let toggle = hit(
            ui,
            heading.with_max_x(heading.right() - 32.),
            "toggle-catalog",
            tr!("Filters"),
        );
        hover(ui, &toggle);
        if toggle.clicked() {
            desk.collapsed = !desk.collapsed;
        }
        let y = heading.center().y;
        let gray = theme::text_secondary();
        icon(
            ui,
            heading.left() + 13.,
            y,
            13.,
            if desk.collapsed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            gray,
        );
        ma::label(
            ui,
            toggle.rect.with_min_x(heading.left() + 26.),
            tr!("Filters"),
            false,
            gray,
            12.,
            kit::MEDIUM,
        );
        let expand = hit(
            ui,
            at(heading.right() - 30., y, 30., 28.),
            "expand-catalog",
            tr!("All filters"),
        )
        .on_hover_text(tr!("All filters"));
        hover(ui, &expand);
        icon(ui, expand.rect.center().x, y, 14., Icon::ArrowUpRight, gray);
        if expand.clicked() {
            desk.switch();
        }
        if !desk.collapsed {
            desk.catalog(ui, prefs);
        }
    }
    if narrow {
        return None;
    }
    let mut main = frame.with_min_x(side.right() + 1.);
    if desk.draft.is_some() {
        let panel = main.with_max_x(main.left() + 296.0_f32.min(main.width()));
        desk.show_editor(root, prefs, panel);
        main = main.with_min_x(panel.right() + 1.);
        if main.width() < 350. {
            return None;
        }
    }
    Some(main)
}
