use super::*;
use egui::load::TextureLoader as _;

const MARK: &[u8] = include_bytes!("../../../../assets/source_logos/alpaca.png");
const URI: &str = "https://example.invalid/mark.png";

fn pixels(pictures: &Pictures, ctx: &egui::Context, size: Size) -> Arc<ColorImage> {
    let mut ready = None;
    work_queue::wait_until("a worker should decode the local mark", || {
        if let ImagePoll::Ready { image } = pictures.pixels(ctx, URI, size).unwrap() {
            ready = Some(image);
        }
        ready.is_some()
    });
    ready.unwrap()
}

#[test]
fn repeated_marks_reuse_one_decode_and_texture_at_the_requested_density() {
    let ctx = egui::Context::default();
    ctx.include_bytes(URI, MARK);
    let pool = Budget::new(30_000);
    let images = Pictures::new(pool.clone());
    let textures = Textures(images.clone());
    let hint = SizeHint::Width(24);
    ctx.add_image_loader(images.clone());
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("shared-logo-pixels"), images.clone()));
    assert!(matches!(
        images.load(&ctx, URI, hint),
        Ok(ImagePoll::Pending { .. })
    ));
    let decoded = pixels(&images, &ctx, Size(24, 24));
    assert_eq!(decoded.size, [24, 24]);
    assert_eq!(decoded.source_size, egui::Vec2::splat(180.0));
    assert!(Arc::ptr_eq(&decoded, &pixels(&images, &ctx, Size(24, 24))));
    let texture = || {
        let TexturePoll::Ready { texture } = textures
            .load(&ctx, URI, egui::TextureOptions::LINEAR, hint)
            .unwrap()
        else {
            panic!("already decoded")
        };
        texture
    };
    let first = texture();
    assert_eq!(first.size, decoded.source_size);
    for _ in 0..50 {
        assert_eq!(texture().id, first.id);
    }
    assert_eq!(images.byte_size(), 24 * 24 * 4);
    assert_eq!(textures.byte_size(), 24 * 24 * 4);
    // A capture taken while a new size is pending still has a mark.
    let Some(image) = snapshot(&ctx, URI, 48) else {
        panic!("snapshot lost the visible image")
    };
    assert!(Arc::ptr_eq(&image, &decoded) || image.size == [48, 48]);
    let larger = pixels(&images, &ctx, Size(48, 48));
    assert_eq!(larger.size, [48, 48]);
    assert_eq!(larger.source_size, decoded.source_size);
    assert_eq!(texture().id, first.id);
    images.forget(URI);
    assert_eq!(images.byte_size(), 0);
    assert_eq!(textures.byte_size(), 0);
    assert!(matches!(
        images.load(&ctx, URI, hint),
        Ok(ImagePoll::Pending { .. })
    ));
    assert!(!Arc::ptr_eq(&pixels(&images, &ctx, Size(24, 24)), &decoded));
}

#[test]
fn pressure_cannot_take_a_mark_from_the_visible_frame() {
    let ctx = egui::Context::default();
    ctx.include_bytes(URI, MARK);
    let pool = Budget::new(0);
    let images = Pictures::new(pool.clone());
    let textures = Textures(images.clone());
    cache::control::track_windows(&ctx);
    let child = egui::ViewportId::from_hash_of("marks");
    let frame = |viewport, shown: bool, paint: &mut dyn FnMut()| {
        let mut input = egui::RawInput {
            viewport_id: viewport,
            ..Default::default()
        };
        if shown {
            input.viewports.entry(child).or_default();
        }
        ctx.run_ui(input, |_| paint()).textures_delta.clear();
        pool.trim();
    };
    frame(child, true, &mut || {
        assert!(matches!(
            images.load(&ctx, URI, SizeHint::Width(24)),
            Ok(ImagePoll::Pending { .. })
        ));
    });
    work_queue::wait_until("finish mark", || !images.has_pending());
    for _ in 0..4 {
        frame(egui::ViewportId::ROOT, true, &mut || {});
    }
    let mut first = None;
    let mut draw = || {
        let TexturePoll::Ready { texture } = textures
            .load(&ctx, URI, egui::TextureOptions::LINEAR, SizeHint::Width(24))
            .unwrap()
        else {
            panic!("visible mark was dropped")
        };
        assert_eq!(*first.get_or_insert(texture.id), texture.id);
    };
    frame(child, true, &mut draw);
    for _ in 0..3 {
        frame(egui::ViewportId::ROOT, true, &mut || {});
    }
    frame(child, true, &mut draw);
    frame(egui::ViewportId::ROOT, false, &mut || {});
    assert_eq!(pool.bytes(), 0);
    assert_eq!(images.byte_size(), 0);
    assert_eq!(textures.byte_size(), 0);
}

#[test]
fn corrupt_or_oversized_marks_do_not_allocate_an_unbounded_raster() {
    assert!(decode::decode(b"\x89PNG\r\n\x1a\ntruncated", Size(24, 24)).is_err());
    let mut bytes = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut bytes),
        &vec![0; 4097 * 4],
        4097,
        1,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    assert!(decode::decode(&bytes, Size(24, 24)).is_err());
    assert!(!decode::supported(b"GIF89aanimation"));
    assert!(!decode::supported(b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\x02"));
    assert!(matches!(
        Size::from_hint(SizeHint::default()),
        Err(LoadError::NotSupported)
    ));
    let image = decode::decode(MARK, Size(512, 512)).unwrap();
    assert_eq!(
        image.size,
        [180, 180],
        "never allocate a larger bitmap than the source"
    );
}

#[test]
fn a_thumbnail_keeps_the_wordmark_ratio_and_filters_premultiplied_pixels() {
    let mut bytes = Vec::new();
    let rgba = [255u8, 0, 0, 0, 0, 0, 255, 255].repeat(4);
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut bytes),
        &rgba,
        8,
        1,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    let image = decode::decode(&bytes, Size(2, 2)).unwrap();
    assert_eq!(image.size, [2, 1]);
    assert_eq!(image.source_size, egui::vec2(8.0, 1.0));
    for pixel in image.pixels {
        assert_eq!(pixel.r(), 0);
        assert_eq!(pixel.b(), pixel.a());
        assert!((127..=128).contains(&pixel.a()));
    }
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50"/></svg>"#;
    let mark = decode::decode(svg, Size(48, 48)).unwrap();
    assert_eq!(mark.size, [48, 24]);
    assert_eq!(mark.source_size, egui::vec2(100., 50.));
}

#[test]
fn a_late_decode_cannot_replace_a_retry_of_the_same_mark() {
    let pool = Budget::new(1_000_000);
    let (notify, calls) = crate::service::notify::counting::counter();
    let mut window = display::Window::default();
    let current = Arc::new(display::Delivery::default());
    let old = Arc::new(display::Delivery::default());
    let mut slot = Entry::Pending(current.clone());
    let decoded = || decode::decode(MARK, Size(32, 32));
    assert!(!slot.complete(&old, decoded(), URI, &pool));
    window.begin(notify);
    assert!(matches!(slot.hit(), Some(Ok(ImagePoll::Pending { .. }))));
    window.end();
    assert!(slot.complete(&current, decoded(), URI, &pool));
    current.wake();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(matches!(slot.hit(), Some(Ok(ImagePoll::Ready { .. }))));
    assert!(!slot.complete(&current, decoded(), URI, &pool));
}
