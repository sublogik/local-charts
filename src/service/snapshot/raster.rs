//! Draws a snapshot's scene, no bigger than a snapshot may be. The drawing itself is
//! `local-charts-raster`, a crate of its own because its loops over every pixel are optimised in
//! development builds too (`Cargo.toml`, `[profile.dev.package.local-charts-raster]`).

use crate::model::chart::snapshot::MAX_PIXELS;
use eframe::egui::ColorImage;
pub use local_charts_raster::{RasterError, Scene};

/// Draws `scene` and returns the image.
pub fn rasterize(scene: &Scene) -> Result<ColorImage, RasterError> {
    local_charts_raster::rasterize(scene, MAX_PIXELS)
}
