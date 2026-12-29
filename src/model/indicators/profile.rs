//! The built-in visible profile has its own chart inputs, separate from anchored drawings.
use crate::i18n::tr;
use crate::model::Visibility;
use crate::model::chart::kind::{LineDash, Rgba};
use crate::model::forecast::style::{MAX_ROW_TICKS, ProfileOptions, ProfileVolume, RowsLayout};
use crate::model::forecast::volume_profile::{self, MAX_ROWS, Profile, RowSize, VisibleRange};
use local_charts_market_core::{Kline, same_bars};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LevelLine {
    pub visible: bool,
    pub color: Rgba,
    pub width: u8,
    pub dash: LineDash,
}

impl LevelLine {
    fn new(color: Rgba, dash: LineDash) -> Self {
        Self {
            visible: false,
            color,
            width: 1,
            dash,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct VisibleProfile {
    pub layout: RowsLayout,
    pub rows: u32,
    pub ticks: u32,
    pub volume: ProfileVolume,
    pub value_area: u8,
    pub histogram: bool,
    pub width: u8,
    pub right: bool,
    pub values: bool,
    pub text_color: Rgba,
    pub up: Rgba,
    pub down: Rgba,
    /// Until edited, follow the histogram's two colours.
    pub area_up: Option<Rgba>,
    pub area_down: Option<Rgba>,
    /// Older saved profiles applied the transparency multiplier while painting.
    pub up_opacity: Option<u8>,
    pub down_opacity: Option<u8>,
    // Retain the original POC keys on disk.
    pub poc: bool,
    pub poc_color: Rgba,
    pub poc_width: u8,
    pub poc_dash: LineDash,
    pub vah: LevelLine,
    pub val: LevelLine,
    pub developing_poc: LevelLine,
    pub developing_va: LevelLine,
    pub axis_labels: bool,
    pub status_values: bool,
    pub status_inputs: bool,
    pub visibility: Visibility,
}

impl Default for VisibleProfile {
    fn default() -> Self {
        let style = ProfileOptions::default();
        let area = LevelLine::new(style.value_area_color, style.value_area_dash);
        Self {
            layout: style.layout,
            rows: style.rows,
            ticks: style.ticks,
            volume: style.volume,
            width: 28,
            value_area: 70,
            right: false,
            histogram: true,
            values: false,
            text_color: [171, 175, 183, 255],
            up: style.up,
            down: style.down,
            area_up: None,
            area_down: None,
            up_opacity: None,
            down_opacity: None,
            poc: true,
            poc_color: style.poc_color,
            poc_width: 1,
            poc_dash: style.poc_dash,
            vah: area,
            val: area,
            developing_poc: LevelLine::new(style.poc_color, LineDash::Solid),
            developing_va: LevelLine::new(style.value_area_color, LineDash::Solid),
            axis_labels: true,
            status_values: true,
            status_inputs: true,
            visibility: Visibility::ALL,
        }
    }
}

impl VisibleProfile {
    pub(super) fn unchanged(&self) -> bool {
        *self == Self::default()
    }

    pub fn row_size(self) -> u32 {
        match self.layout {
            RowsLayout::Rows => self.rows.clamp(1, MAX_ROWS),
            RowsLayout::Ticks => self.ticks.clamp(1, MAX_ROW_TICKS),
        }
    }

    pub fn legend_inputs(self) -> String {
        if !self.status_inputs {
            return String::new();
        }
        let size = self.row_size();
        let volume = self.volume.label();
        match self.layout {
            RowsLayout::Rows => tr!("Rows {size} · {volume}", size = size, volume = volume),
            RowsLayout::Ticks => tr!(
                "{size} ticks per row · {volume}",
                size = size,
                volume = volume
            ),
        }
    }

    pub fn poc_line(self) -> LevelLine {
        LevelLine {
            visible: self.poc,
            color: self.poc_color,
            width: self.poc_width,
            dash: self.poc_dash,
        }
    }

    pub fn static_lines(self, profile: &Profile) -> [(&'static str, f64, LevelLine); 3] {
        [
            ("POC", profile.poc_price(), self.poc_line()),
            ("VAH", profile.value_area_high(), self.vah),
            ("VAL", profile.value_area_low(), self.val),
        ]
    }

    /// On older profiles the alpha of each fill was multiplied during painting.
    /// Materialise the current area colour only when a user customises it.
    pub fn fill(&self, up: bool, area: bool) -> Rgba {
        let base = if up { self.up } else { self.down };
        let override_color = if up { self.area_up } else { self.area_down };
        if area && let Some(color) = override_color {
            return color;
        }
        let [r, g, b, a] = base;
        if !area
            && let Some(alpha) = if up {
                self.up_opacity
            } else {
                self.down_opacity
            }
        {
            return [r, g, b, alpha];
        }
        [
            r,
            g,
            b,
            (f32::from(a) * if area { 0.52 } else { 0.29 }).round() as u8,
        ]
    }

    pub fn set_fill(&mut self, up: bool, area: bool, color: Rgba) {
        if area {
            if up {
                self.area_up = Some(color);
            } else {
                self.area_down = Some(color);
            }
        } else {
            let [r, g, b, a] = color;
            if up {
                self.up = [r, g, b, self.up[3]];
                self.up_opacity = Some(a);
            } else {
                self.down = [r, g, b, self.down[3]];
                self.down_opacity = Some(a);
            }
        }
    }

    /// Multi-chart edits are field-level. Changing a line colour, for example,
    /// must not also enable the line on a chart where it is intentionally off.
    pub fn apply_changes(&mut self, before: Self, after: Self) {
        macro_rules! edit {
            ($($a:ident $(.$b:ident)?),* $(,)?) => { $(
                if before.$a $(.$b)? != after.$a $(.$b)? {
                    self.$a $(.$b)? = after.$a $(.$b)?;
                }
            )* }
        }
        edit!(
            layout,
            rows,
            ticks,
            volume,
            value_area,
            histogram,
            width,
            right,
            values,
            text_color,
            up,
            down,
            area_up,
            area_down,
            up_opacity,
            down_opacity,
            poc,
            poc_color,
            poc_width,
            poc_dash,
            vah.visible,
            vah.width,
            vah.dash,
            vah.color,
            val.visible,
            val.width,
            val.dash,
            val.color,
            developing_poc.visible,
            developing_poc.width,
            developing_poc.color,
            developing_poc.dash,
            developing_va.visible,
            developing_va.width,
            developing_va.color,
            developing_va.dash,
            axis_labels,
            status_values,
            status_inputs,
            visibility
        );
    }

    fn grid(self, tick: Option<f64>) -> GridOptions {
        let tick = tick.filter(|t| t.is_finite() && *t > 0.);
        let size = match (self.layout, tick) {
            (RowsLayout::Ticks, Some(step)) => RowSize::Height(f64::from(self.row_size()) * step),
            _ => RowSize::Count(self.rows.clamp(1, MAX_ROWS)),
        };
        GridOptions {
            size,
            tick,
            area: self.value_area.min(100),
            track: self.developing_poc.visible || self.developing_va.visible,
        }
    }

    /// The picker preview has no instrument tick information.
    pub fn calculate(self, shown: &[Kline]) -> Option<Profile> {
        self.grid(None).calculate(shown).map(|range| range.profile)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GridOptions {
    size: RowSize,
    tick: Option<f64>,
    area: u8,
    track: bool,
}

impl GridOptions {
    fn calculate(self, bars: &[Kline]) -> Option<VisibleRange> {
        volume_profile::visible_range(
            bars,
            self.size,
            self.tick,
            f64::from(self.area) / 100.,
            self.track,
        )
    }
}

/// Cache the viewport, not the whole history. Restyling, hovering or moving the pointer
/// reuses the distribution. A correction to any candle in the window invalidates it.
#[derive(Debug, Default)]
pub struct Cache {
    bars: Vec<Kline>,
    grid: Option<GridOptions>,
    result: Option<Arc<VisibleRange>>,
}

impl Cache {
    pub fn get(
        &mut self,
        bars: &[Kline],
        style: VisibleProfile,
        tick: Option<f64>,
    ) -> Option<Arc<VisibleRange>> {
        let options = style.grid(tick);
        if self.grid != Some(options) || !same_bars(&self.bars, bars) {
            self.bars.clear();
            self.bars.extend_from_slice(bars);
            self.grid = Some(options);
            self.result = options.calculate(bars).map(Arc::new);
        }
        self.result.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vrvp_cache_tracks_the_replay_window_ticks_and_corrections_but_not_colour() {
        let mut cache = Cache::default();
        let mut style = VisibleProfile {
            layout: RowsLayout::Ticks,
            ticks: 2,
            ..Default::default()
        };
        let mut bars = vec![
            Kline {
                open: 1.,
                high: 2.,
                low: 1.,
                close: 2.,
                open_time: 0,
                close_time: 0,
                volume: 4.
            };
            3
        ];
        let first = cache.get(&bars[..2], style, Some(0.1)).unwrap();
        assert_eq!(first.profile.rows.len(), 5);
        assert_eq!(first.profile.total, 8.);
        style.right = true;
        style.poc_color = [100; 4];
        assert!(Arc::ptr_eq(
            &first,
            &cache.get(&bars[..2], style, Some(0.1)).unwrap()
        ));
        // A bar of unknown volume is no change either.
        bars[2].volume = f64::NAN;
        let unknown = cache.get(&bars, style, Some(0.1)).unwrap();
        assert!(Arc::ptr_eq(
            &unknown,
            &cache.get(&bars, style, Some(0.1)).unwrap()
        ));
        bars[2].volume = 4.;
        assert_eq!(
            cache
                .get(&bars, style, Some(0.05))
                .unwrap()
                .profile
                .rows
                .len(),
            10
        );
        bars[1].volume = 9.;
        assert_eq!(
            cache.get(&bars, style, Some(0.05)).unwrap().profile.total,
            17.
        );
        style.developing_va.visible = true;
        assert_eq!(
            cache
                .get(&bars, style, Some(0.05))
                .unwrap()
                .developing
                .len(),
            3
        );
    }

    #[test]
    fn vrvp_independent_style_and_visibility_changes_survive_layout_round_trips() {
        let original = VisibleProfile::default();
        let mut draft = original;
        draft.val.width = 3;
        draft.developing_va.visible = true;
        draft.area_down = Some([0, 0, 0, 4]);
        draft.visibility = draft
            .visibility
            .with_row(crate::model::VisibilityRow::Hours, false);
        let mut other = VisibleProfile {
            right: true,
            rows: 72,
            ..original
        };
        other.val.visible = true;
        other.apply_changes(original, draft);
        assert!(other.val.visible && other.right && other.developing_va.visible);
        assert_eq!(other.val.width, 3);
        assert_eq!(other.rows, 72);
        assert_eq!(other.fill(false, true), [0, 0, 0, 4]);
        assert!(
            !other
                .visibility
                .shows_row(crate::model::VisibilityRow::Hours)
        );
        assert_eq!(
            other,
            serde_json::from_value(serde_json::to_value(other).unwrap()).unwrap()
        );
    }
}
