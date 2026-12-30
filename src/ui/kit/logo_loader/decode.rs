//! Rasterize at the requested pixel density and discard the source raster.
//! All decoding, orientation and downsampling happen on an images worker.

use eframe::egui::{
    Color32, ColorImage, Vec2,
    load::{LoadError, SizeHint},
};
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Size(pub u32, pub u32);

impl Size {
    /// Only bounded remote artwork. Scale-only requests (an image at
    /// its intrinsic size) and other media stay with the general loaders.
    pub(super) fn from_hint(hint: SizeHint) -> Result<Self, LoadError> {
        let (width, height) = match hint {
            SizeHint::Width(side) | SizeHint::Height(side) => (side, side),
            SizeHint::Size { width, height, .. } => (width, height),
            SizeHint::Scale(_) => return Err(LoadError::NotSupported),
        };
        if width > 512 || height > 512 {
            return Err(LoadError::NotSupported);
        }
        Ok(Self(width.max(1), height.max(1)))
    }
}

pub(super) fn supported(bytes: &[u8]) -> bool {
    use crate::service::image::loader::sniff_mime;
    match sniff_mime(bytes) {
        Some("image/png" | "image/jpeg" | "image/svg+xml") => true,
        // Leave animation timing and frame URIs with egui_extras.
        Some("image/webp") => {
            !(bytes.get(12..16) == Some(b"VP8X") && bytes.get(20).is_some_and(|b| b & 2 != 0))
        }
        _ => false,
    }
}

pub(super) fn decode(bytes: &[u8], target: Size) -> Result<ColorImage, LoadError> {
    if crate::service::image::loader::sniff_mime(bytes) == Some("image/svg+xml") {
        let hint = SizeHint::Size {
            width: target.0,
            height: target.1,
            maintain_aspect_ratio: true,
        };
        return egui_extras::image::load_svg_bytes_with_size(bytes, hint, &Default::default())
            .map_err(LoadError::Loading);
    }
    let image = raster(bytes).map_err(|e| LoadError::Loading(e.to_string()))?;
    Ok(sample(image, target))
}

fn raster(bytes: &[u8]) -> image::ImageResult<DynamicImage> {
    // Check the decoded dimensions too. A highly compressed body can
    // pass the download limit and still need gigabytes of working space.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 4096 * 1024 {
        return Err(image::ImageError::Limits(
            image::error::LimitError::from_kind(image::error::LimitErrorKind::DimensionError),
        ));
    }
    let orientation = decoder.orientation()?;
    let mut raster = DynamicImage::from_decoder(decoder)?;
    raster.apply_orientation(orientation);
    Ok(raster)
}

/// Use the linear sampler's texel centres, including on translucent
/// edges. Premultiplying before filtering avoids bleeding invisible RGB.
fn sample(image: DynamicImage, target: Size) -> ColorImage {
    let source = image.into_rgba8();
    let (w, h) = source.dimensions();
    let source_size = Vec2::new(w as f32, h as f32);
    let scale = (target.0 as f32 / source_size.x).min(target.1 as f32 / source_size.y);
    if scale >= 1.0 {
        return ColorImage::from_rgba_unmultiplied([w as usize, h as usize], source.as_raw());
    }
    let width = (source_size.x * scale).round().max(1.0) as u32;
    let height = (source_size.y * scale).round().max(1.0) as u32;
    // The sampler visits at most four source pixels per output pixel.
    // Avoid converting a full 180×180 mark to paint a 24×24 one.
    struct Premultiplied(image::RgbaImage);
    impl image::GenericImageView for Premultiplied {
        type Pixel = image::Rgba<u8>;

        fn dimensions(&self) -> (u32, u32) {
            self.0.dimensions()
        }

        fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
            let [r, g, b, a] = self.0.get_pixel(x, y).0;
            image::Rgba(Color32::from_rgba_unmultiplied(r, g, b, a).to_array())
        }
    }
    let source = Premultiplied(source);
    let small = image::RgbaImage::from_fn(width, height, |x, y| {
        let u = (x as f32 + 0.5) / width as f32;
        let v = (y as f32 + 0.5) / height as f32;
        image::imageops::sample_bilinear(&source, u, v)
            .expect("centres are inside a non-empty image")
    });
    let mut image =
        ColorImage::from_rgba_premultiplied([width as usize, height as usize], small.as_raw());
    image.source_size = source_size;
    image
}
