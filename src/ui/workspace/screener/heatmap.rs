//! A local map of the very same rows, in table order. Lay out only visible
//! pages so a long daily file never needs a tile or galley per symbol.
use super::{Action, Preferences, Row, View, kit, ma, table, theme};
use crate::i18n::tr;
use crate::model::screener::{TileColor, TileSize};
use eframe::egui::{self, Color32, Rect, Sense, Stroke, Ui, pos2, vec2};
use local_charts_market_core::screener::{Cap, Distance};

impl TileSize {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Equal => tr!("Equal"),
            Self::Volume => tr!("Volume"),
            Self::Turnover => tr!("Price × volume"),
            Self::MarketCap => tr!("Market cap"),
        }
    }

    fn value(self, row: &Row) -> Option<f64> {
        let value = match self {
            Self::Equal => 1.,
            Self::Volume => row.data.volume,
            Self::Turnover => row.data.price * row.data.volume,
            Self::MarketCap => match row.stock.cap {
                Cap::Millions(m) => m * 1_000_000.,
                Cap::AtLeast(_) | Cap::Unknown => return None,
            },
        };
        (value.is_finite() && value > 0.).then_some(value)
    }
}

impl TileColor {
    pub(super) fn title(self, prefs: &Preferences) -> String {
        match self {
            Self::Change => tr!("Change"),
            Self::PreMarket => tr!("Pre-market change"),
            Self::Performance => {
                return format!(
                    "{} {}",
                    tr!("Return"),
                    table::Column::Gain.title(prefs.preset, &prefs.filters())
                );
            }
            Self::Gap => tr!("Gap"),
            Self::RelativeVolume => tr!("Relative volume"),
            Self::ClosestMa => tr!("Closest MA"),
        }
        .to_string()
    }

    // Resolve a level exactly once. Percent drives color across differently
    // priced stocks even when the user ranks the closest levels by dollars.
    fn reading(self, row: &Row, prefs: &Preferences) -> (Option<f64>, Option<Distance>) {
        let m = &row.data;
        let mut average = None;
        let value = match self {
            Self::Change => m.change,
            Self::PreMarket => row.extended.pre_change,
            Self::Performance => m.gain,
            Self::Gap => m.gap,
            Self::RelativeVolume => m.relative,
            Self::ClosestMa => {
                average = m.averages.closest(prefs.selected_mas, prefs.ma_dollars);
                average.map(|d| d.percent)
            }
        };
        (value.filter(|v| v.is_finite()), average)
    }

    fn text(self, value: Option<f64>) -> String {
        match value {
            None => "—".to_string(),
            Some(v) if self == Self::RelativeVolume => format!("{v:.2}×"),
            Some(v) => format!("{}%", ma::signed(v)),
        }
    }

    fn fill(self, value: Option<f64>, alternative: bool) -> Color32 {
        let Some(v) = value else {
            return theme::floating();
        };
        let base = theme::floating().lerp_to_gamma(theme::text_primary(), 0.06);
        let t = match self {
            Self::RelativeVolume => v - 1.,
            Self::Performance => v / 30.,
            _ => v / 5.,
        };
        if t == 0. {
            return base;
        }
        let color = palette(alternative)[usize::from(t > 0.)];
        let strength = (t.abs().min(1.) as f32).sqrt();
        base.lerp_to_gamma(color, 0.10 + strength * theme::pick_value(0.40, 0.30))
    }
}

pub(super) fn palette(alternative: bool) -> [Color32; 2] {
    if alternative {
        [
            Color32::from_rgb(171, 111, 245),
            Color32::from_rgb(230, 174, 55),
        ]
    } else {
        [theme::down(), theme::up()]
    }
}

/// Weight within a page, with a bounded square-root scale to keep outliers
/// legible. If *any* weight is missing, equal areas avoid invented rankings.
fn weights(rows: &[&Row], size: TileSize) -> (Vec<f32>, bool) {
    let Some(values) = rows
        .iter()
        .map(|r| size.value(r))
        .collect::<Option<Vec<_>>>()
    else {
        return (vec![1.; rows.len()], true);
    };
    let max = values.iter().copied().fold(0., f64::max);
    let roots = values.into_iter().map(|v| (v / max).sqrt() as f32);
    let average = roots.clone().sum::<f32>() / rows.len().max(1) as f32;
    (
        roots.map(|v| (v / average).clamp(0.5, 2.2)).collect(),
        false,
    )
}

/// Split contiguous ranked runs on the longer axis, as close as possible
/// to half the weight. The reading order stays independent of tile size.
fn partition(rect: Rect, weights: &[f32], result: &mut Vec<Rect>) {
    if weights.len() <= 1 {
        if !weights.is_empty() {
            result.push(rect);
        }
        return;
    }
    let total: f32 = weights.iter().sum();
    let mut n = 1;
    let mut sum = weights[0];
    while n + 1 < weights.len() && sum + weights[n] * 0.5 < total * 0.5 {
        sum += weights[n];
        n += 1;
    }
    let (a, b) = if rect.width() >= rect.height() {
        rect.split_left_right_at_fraction(sum / total)
    } else {
        rect.split_top_bottom_at_fraction(sum / total)
    };
    partition(a, &weights[..n], result);
    partition(b, &weights[n..], result);
}

fn centered(ui: &Ui, r: Rect, y: f32, value: &str, size: f32, weight: f32, ink: Color32) {
    let galley = kit::galley(ui, value, size, weight, ink, (r.width() - 6.).max(1.));
    let at = pos2(
        r.center().x - galley.size().x * 0.5,
        y - galley.size().y * 0.5,
    );
    ui.painter().with_clip_rect(r).galley(at, galley, ink);
}

fn tile(
    ui: &Ui,
    r: Rect,
    row: &Row,
    prefs: &Preferences,
    selected: bool,
    caption: &str,
) -> egui::Response {
    let ticker = &row.stock.ticker;
    let map = &prefs.heatmap;
    let (value, average) = map.color.reading(row, prefs);
    let text = map.color.text(value);
    let id = ui.scope_id().with(("stock-tile", ticker));
    let hit = ui
        .interact(r, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    hit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, ticker));
    let fg = theme::text_primary();
    let bg = map.color.fill(value, map.alternative_palette);
    ui.painter().rect_filled(r, 3., bg);
    if selected || hit.hovered() || hit.has_focus() || value.is_none() {
        let stroke = if selected {
            Stroke::new(2., fg)
        } else if hit.hovered() || hit.has_focus() {
            Stroke::new(1., fg)
        } else {
            Stroke::new(1., theme::ink(28))
        };
        ui.painter()
            .rect_stroke(r, 3., stroke, egui::StrokeKind::Inside);
    }
    let height = r.height();
    let large = height >= 94. && r.width() >= 100.;
    let middle = r.center().y;
    let offset = if large {
        20.
    } else if height >= 38. {
        9.
    } else {
        0.
    };
    centered(
        ui,
        r,
        middle - offset,
        ticker,
        if large { 18. } else { 13. },
        kit::SEMIBOLD,
        fg,
    );
    if height >= 38. {
        centered(
            ui,
            r,
            middle + if large { 2. } else { 9. },
            &text,
            if large { 15. } else { 12. },
            kit::MEDIUM,
            fg,
        );
    }
    if large {
        let detail = match average {
            Some(d) => format!("{} · {}", ma::name(d.index), table::dollar_gap(d)),
            None => format!("USD {}", ma::money(row.data.price)),
        };
        centered(
            ui,
            r,
            middle + 23.,
            &detail,
            12.5,
            kit::MEDIUM,
            fg.lerp_to_gamma(bg, 0.18),
        );
    }
    if !hit.hovered() {
        return hit;
    }
    let mut lines = vec![
        if row.stock.name.is_empty() {
            ticker.clone()
        } else {
            format!("{ticker} · {}", row.stock.name)
        },
        format!("{}  USD {}", tr!("Price"), ma::money(row.data.price)),
        format!(
            "{caption}  {}",
            if value.is_some() {
                text.as_str()
            } else {
                tr!("Unavailable")
            }
        ),
    ];
    if let Some(d) = average {
        lines.push(format!(
            "{} SMA  USD {}  ·  {}",
            ma::name(d.index),
            ma::money(d.level),
            table::dollar_gap(d)
        ));
    }
    if map.size != TileSize::Equal {
        let size = map
            .size
            .value(row)
            .map(table::compact)
            .unwrap_or_else(|| tr!("Unavailable").to_owned());
        lines.push(format!("{}  {size}", map.size.title()));
        lines.push(tr!("Tile sizes use a compressed scale within each page.").into());
    }
    hit.on_hover_text(lines.join("\n"))
}

pub(super) fn show(
    ui: &mut Ui,
    displayed: &[&Row],
    view: &mut View,
    prefs: &Preferences,
    flags: Option<&crate::model::watchlist::layout::Flags>,
    reach: super::table::Reach,
) -> Option<Action> {
    let selection = &mut view.selection;
    let (mut action, scroll_to) = selection.keys(ui, displayed, reach);
    let height = ui.available_height().max(140.);
    let page_size = ((ui.available_width() / 104.).floor().max(2.) as usize)
        .saturating_mul((height / 84.).floor().max(1.) as usize)
        .clamp(2, 300);
    let caption = prefs.heatmap.color.title(prefs);
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    egui::ScrollArea::vertical()
        .id_salt("stock-heatmap")
        .auto_shrink([false, false])
        .show_rows(
            ui,
            height,
            displayed.len().div_ceil(page_size),
            |ui, range| {
                if let Some(i) = scroll_to {
                    let top =
                        ui.cursor().top() + ((i / page_size) as f32 - range.start as f32) * height;
                    ui.scroll_to_rect(
                        Rect::from_min_size(pos2(ui.cursor().left(), top), vec2(1., height)),
                        None,
                    );
                }
                for page in range {
                    let rows =
                        &displayed[page * page_size..((page + 1) * page_size).min(displayed.len())];
                    let (weights, missing) = weights(rows, prefs.heatmap.size);
                    let (bounds, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
                    let mut bounds = bounds.shrink2(vec2(8., 6.));
                    if missing {
                        let note =
                            tr!("Some sizes are unavailable. Tiles on this page use equal areas.");
                        let text = kit::galley(
                            ui,
                            note,
                            12.,
                            kit::MEDIUM,
                            theme::text_secondary(),
                            bounds.width(),
                        );
                        let gap = text.size().y + 7.;
                        ui.painter()
                            .galley(bounds.min, text, theme::text_secondary());
                        bounds.min.y += gap;
                    }
                    let mut rects = Vec::with_capacity(rows.len());
                    partition(bounds, &weights, &mut rects);
                    for (r, &row) in rects.into_iter().zip(rows) {
                        let r = r.shrink(1.5);
                        if !ui.is_rect_visible(r) {
                            continue;
                        }
                        let ticker = &row.stock.ticker;
                        selection.seen.push(ticker.clone());
                        let hit = tile(ui, r, row, prefs, selection.contains(ticker), &caption);
                        if let Some(chosen) = selection.click(ui, &hit, ticker, reach) {
                            action = Some(chosen);
                        }
                        if let Some(chosen) = selection.menu(ui, &hit, ticker, displayed, reach.add)
                        {
                            action = Some(chosen);
                        }
                        if let Some(flags) = flags
                            && !flags.is_empty()
                            && let Some(flag) = flags.get(
                                &local_charts_market_core::InstrumentId::new(prefs.source, ticker)
                                    .key(),
                            )
                        {
                            crate::ui::watchlist::style::paint_flag(
                                ui.painter(),
                                r.left(),
                                r.center().y,
                                *flag,
                            );
                        }
                    }
                }
            },
        );
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weights_never_substitute_provider_floors_and_missing_readings_stay_unknown() {
        let mut rows = super::super::tests::sample_rows();
        rows[0].stock.cap = Cap::Millions(20.);
        assert_eq!(
            weights(&rows.iter().collect::<Vec<_>>(), TileSize::MarketCap),
            (vec![1., 1.], true)
        );
        rows[1].stock.cap = Cap::Millions(100.);
        let (values, missing) = weights(&rows.iter().collect::<Vec<_>>(), TileSize::MarketCap);
        assert!(!missing);
        assert!(values[1] > values[0]);
        let mut prefs = Preferences {
            selected_mas: 0,
            ..Default::default()
        };
        assert_eq!(TileColor::ClosestMa.reading(&rows[0], &prefs), (None, None));
        assert_eq!(TileColor::PreMarket.reading(&rows[0], &prefs), (None, None));

        // At $100 the $90 average is closer in dollars, the $111 one in percent.
        prefs.selected_mas = (1 << 3) | (1 << 7);
        rows[0].data.averages.close = 100.;
        rows[0].data.averages.levels[3] = Some(90.);
        rows[0].data.averages.levels[7] = Some(111.);
        for (dollars, index, gap) in [(true, 3, 10.), (false, 7, -11.)] {
            prefs.ma_dollars = dollars;
            let (pct, level) = TileColor::ClosestMa.reading(&rows[0], &prefs);
            let level = level.unwrap();
            assert_eq!((level.index, level.dollars), (index, gap));
            assert_eq!(pct, Some(level.percent));
        }
        assert_eq!(TileColor::RelativeVolume.text(None), "—");
        assert_ne!(TileColor::RelativeVolume.text(Some(0.)), "—");
    }
}
