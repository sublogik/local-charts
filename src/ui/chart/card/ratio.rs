//! A price/bar lock belongs to a single chart viewport. It fixes the number
//! of instrument price units represented by a square one bar wide on screen.
use super::*;
use crate::model::chart::viewport::VerticalViewport;

impl ChartCard {
    fn ratio_geometry(&self, mode: PriceScaleMode) -> Option<(PriceRange, f32, f32)> {
        let drawn = self.drawn.as_ref()?;
        if mode != PriceScaleMode::Regular
            || drawn.logarithmic
            || self.appearance.style.chart_type == ChartType::VolumeCandles
            || drawn.widths.is_some()
        {
            return None;
        }
        let prices = PriceRange::new(drawn.minimum, drawn.maximum);
        Some((
            prices,
            drawn.slot_width,
            drawn.plot.height() - drawn.top_inset,
        ))
    }

    /// Native price units per horizontal bar at the current scale. A flat,
    /// hidden or not-yet-drawn pane cannot be measured.
    pub fn price_bar_ratio(&self, mode: PriceScaleMode) -> Option<f64> {
        let (range, width, height) = self.ratio_geometry(mode)?;
        let current = range.price_bar_ratio(width, height)?;
        Some(self.viewport.vertical.price_bar_ratio.unwrap_or(current))
    }

    pub fn price_bar_ratio_locked(&self) -> bool {
        self.viewport.vertical.price_bar_ratio.is_some()
    }

    /// Lock at an explicit ratio or release it without refitting the view.
    /// Invalid inputs leave the last usable manual or automatic range intact.
    pub fn set_price_bar_ratio(&mut self, mode: PriceScaleMode, ratio: Option<f64>) -> bool {
        if let Some(wanted) = ratio {
            let Some((range, width, height)) = self.ratio_geometry(mode) else {
                return false;
            };
            let Some(manual) = range.at_price_bar_ratio(wanted, width, height) else {
                return false;
            };
            self.viewport.vertical = VerticalViewport {
                zoom: 1.0,
                manual: Some(manual),
                price_bar_ratio: Some(wanted),
            };
        } else {
            if !self.price_bar_ratio_locked() {
                return false;
            }
            // The full range may have changed since locking, after a resize or
            // wheel zoom. Pin what is actually drawn when unlocking.
            if let Some(drawn) = &self.drawn {
                let range = PriceRange::new(drawn.minimum, drawn.maximum);
                if range.is_valid(false) {
                    self.viewport.vertical.manual = Some(range);
                }
            }
            self.viewport.vertical.price_bar_ratio = None;
        }
        self.wheel_zoom = None;
        self.gesture = None;
        true
    }

    pub fn toggle_price_bar_ratio(&mut self, mode: PriceScaleMode) -> bool {
        if self.price_bar_ratio_locked() {
            self.set_price_bar_ratio(mode, None)
        } else {
            self.price_bar_ratio(mode)
                .is_some_and(|ratio| self.set_price_bar_ratio(mode, Some(ratio)))
        }
    }
}
