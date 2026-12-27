//! External clipboard content becomes ordinary local drawings with selection,
//! persistence and undo. No pasted text is executed or opened.
use super::*;
use crate::model::Geometry;
use crate::model::annotation::table::TableData;

pub(super) fn range_error() -> &'static str {
    tr!(
        "This range does not fit. Use up to 30 rows, 12 columns and 500 characters per cell, or use Copy as Picture."
    )
}

fn is_oauth_callback(text: &str) -> bool {
    let Ok(url) = url::Url::parse(text) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let is_loopback = match url.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    is_loopback
        && url
            .query_pairs()
            .any(|(k, _)| k.eq_ignore_ascii_case("code"))
}

impl ChartWorkspace {
    pub(in crate::workspace) fn paste_chart(&self) -> Option<u64> {
        let id = self
            .context
            .hover
            .map(|(id, _)| id)
            .filter(|id| self.chart_index(*id).is_some())
            .or_else(|| self.resolved_focused_id())?;
        let chart = &self.charts[self.chart_index(id)?];
        (chart.is_market() && !chart.candles.is_empty()).then_some(id)
    }

    pub(super) fn paste_annotation(&mut self, text: &str, grid: bool) {
        if text.trim().is_empty() {
            return;
        }
        let Some(chart_id) = self.paste_chart() else {
            self.say(tr!("Load a chart with data first."), true);
            return;
        };
        let Some(index) = self.chart_index(chart_id) else {
            return;
        };
        let tool = if grid { Tool::Table } else { Tool::Text };
        let mut style = style_for(tool, self.drawing_templates().defaults());
        let chart = &self.charts[index];
        let Some(bar) = chart.candles.last() else {
            return;
        };
        let fallback = Anchor {
            time_ms: bar.open_time,
            price: bar.close,
        };
        let map = self.plot_map(chart);
        let plot = map
            .as_ref()
            .map_or(Vec2::new(680.0, 480.0), PlotMap::plot_size);
        let mut table = None;
        let extent = if grid {
            let Some(mut range) = TableData::from_range(fallback, text) else {
                self.say(range_error(), true);
                return;
            };
            let factor = (0.90 * plot.x / range.size().0).min(1.0);
            for column in &mut range.columns {
                *column = (*column * factor).max(44.0);
            }
            let (w, h) = range.size();
            table = Some(range);
            Vec2::new(w, h)
        } else {
            let trimmed = text.trim();
            // An accidentally pasted broker callback must not become a permanent
            // drawing or appear in a shared screenshot.
            if is_oauth_callback(trimmed) {
                self.say(
                    tr!("Paste this sign-in link in Market Data. It was not added to the chart."),
                    true,
                );
                return;
            }
            if text.chars().nth(tool.max_text()).is_some() {
                self.say(
                    tr!("A chart note holds 2,000 characters. Paste a shorter selection."),
                    true,
                );
                return;
            }
            if style == tool.default_style() {
                style.fill.enabled = true;
                style.fill.color = [31, 37, 48, 238];
                style.border.enabled = true;
                style.border.color = [101, 117, 144, 235];
                style.text.color = [235, 240, 249, 255];
                style.wrap = true;
                style.box_width = (plot.x * 0.7).clamp(90.0, 300.0);
            }
            let width = style.box_width.max(80.0);
            let lines = text
                .lines()
                .map(|line| (line.chars().count() as f32 * 8.0 / width).ceil().max(1.0))
                .sum::<f32>();
            Vec2::new(width, lines * 18.0 + 12.0)
        };
        let at = map.map_or(fallback, |projection| {
            let offset = (Vec2::splat(1.0) - extent / plot.max(Vec2::splat(1.0))) * 0.5;
            Anchor {
                time_ms: projection.time_at(offset.x.max(0.03)),
                price: projection.price_at(offset.y.max(0.03), 0.0),
            }
        });
        let id = chart.drawings.next_id();
        let Some(mut drawing) = Drawing::build(tool, id, &[at], style) else {
            return;
        };
        if let Some(mut range) = table {
            range.at = at;
            let Some(Geometry::Table(destination)) = drawing.geometry_mut() else {
                return;
            };
            *destination = range;
        } else {
            drawing.set_text(&text.replace("\r\n", "\n").replace('\r', "\n"));
        }
        self.charts[index].drawings.reserve_ids(id + 1);
        self.tools.reveal_all();
        self.apply_drawing_commands(chart_id, vec![DrawingCommand::Add(drawing)]);
        self.tools.select(chart_id, vec![id]);
    }
}
