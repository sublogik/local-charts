//! The pictures drawings show, loaded for painting.
//!
//! A drawing names its picture by hash; this holds the decoded pixels of the ones in view. A
//! picture is read from the store and decoded once, on a worker (never while painting), and kept
//! until it is not asked for. One that is not in the store (it may be on its way from another Mac)
//! is asked for again a little later, so it appears by itself when it arrives. One whose bytes are
//! not what its name says is marked damaged and left alone.
//!
//! The host lives in the egui context, so painting reaches it from wherever it has the context,
//! and a snapshot (which paints in a context of its own) finds the pictures it was handed instead.

use super::ingest;
use crate::service::{
    cache::{self, display},
    work_queue,
};
use crate::store::SharedStore;
use eframe::egui::{self, ColorImage};
use local_charts_market_core::{
    cache::{Budget, Class, Resident},
    lock::lock,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a picture that was not in the store waits before the store is looked in again.
const RETRY_AFTER: Duration = Duration::from_secs(2);

/// What a picture is, as far as painting is concerned.
#[derive(Clone)]
pub enum AssetImage {
    /// Being read from the store and decoded.
    Loading,
    /// Not in the store (yet).
    Missing,
    /// In the store but not a picture it can show.
    Corrupt,
    Ready(Arc<ColorImage>),
}

enum Slot {
    Loading(Arc<display::Delivery>),
    Missing(Instant),
    Corrupt,
    Ready(Resident<ColorImage>),
}

impl Slot {
    fn read(&self) -> Option<AssetImage> {
        match self {
            Self::Loading(job) => {
                job.join();
                Some(AssetImage::Loading)
            }
            Self::Missing(since) if since.elapsed() < RETRY_AFTER => Some(AssetImage::Missing),
            Self::Missing(_) => None,
            Self::Corrupt => Some(AssetImage::Corrupt),
            Self::Ready(value) => value.get().map(AssetImage::Ready),
        }
    }
}

pub struct AssetHost {
    store: SharedStore,
    slots: Mutex<HashMap<String, Slot>>,
    pool: Budget,
}

impl AssetHost {
    pub fn new(store: SharedStore) -> Arc<Self> {
        Arc::new(Self {
            store,
            slots: Mutex::default(),
            pool: cache::memory().clone(),
        })
    }

    /// The picture named by id. A cold or evicted picture starts one
    /// background read, even if many windows are asking at once.
    pub fn image(self: &Arc<Self>, id: &str, ctx: &egui::Context) -> AssetImage {
        let mut slots = lock(&self.slots);
        let image = if let Some(image) = slots.get(id).and_then(Slot::read) {
            image
        } else {
            if slots.len() >= 128 && slots.len().is_multiple_of(64) {
                slots.retain(|_, slot| match slot {
                    Slot::Ready(pixels) => pixels.is_resident(),
                    Slot::Missing(at) => at.elapsed() < RETRY_AFTER,
                    _ => true,
                });
            }
            let token = Arc::new(display::requested());
            slots.insert(id.to_owned(), Slot::Loading(token.clone()));
            let (host, ctx, id) = (self.clone(), ctx.clone(), id.to_owned());
            let viewport = ctx.viewport_id();
            work_queue::ASSETS.submit(move || {
                host.load(&id, &token);
                if !token.wake() {
                    ctx.request_repaint_of(viewport);
                }
            });
            AssetImage::Loading
        };
        drop(slots);
        if let AssetImage::Ready(pixels) = &image {
            display::show(pixels);
        }
        if matches!(image, AssetImage::Loading | AssetImage::Missing) {
            ctx.request_repaint_after(RETRY_AFTER);
        }
        image
    }

    pub fn ready(&self, id: &str) -> Option<Arc<ColorImage>> {
        match lock(&self.slots).get(id)? {
            Slot::Ready(image) => image.get(),
            _ => None,
        }
    }

    /// The caller has stored the picture. Keep the pixels through the
    /// next paint, then only as long as a view or the budget keeps them.
    pub fn insert_ready(&self, id: &str, image: ColorImage) {
        let image = Arc::new(image);
        display::show(&image);
        lock(&self.slots).insert(id.to_owned(), self.charge(id, image));
    }

    fn charge(&self, id: &str, image: Arc<ColorImage>) -> Slot {
        let bytes = image.pixels.capacity() * size_of::<egui::Color32>()
            + id.len()
            + size_of::<ColorImage>();
        Slot::Ready(self.pool.keep(Class::Pictures, bytes, image))
    }

    fn load(&self, id: &str, token: &Arc<display::Delivery>) {
        let found = self
            .store
            .lock()
            .ok()
            .and_then(|store| store.asset(id).ok())
            .flatten();
        let decoded = match found {
            None => Err(Slot::Missing(Instant::now())),
            Some(asset) => ingest::verified_bytes(&asset)
                .and_then(|bytes| ingest::pixels(&bytes))
                .ok_or(Slot::Corrupt),
        };
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.get_mut(id)
            && matches!(slot, Slot::Loading(active) if Arc::ptr_eq(active, token))
        {
            *slot = match decoded {
                Ok(pixels) => {
                    let image = Arc::new(pixels);
                    token.hold(&image);
                    self.charge(id, image)
                }
                Err(state) => state,
            };
        }
    }
}

/// The picture a snapshot was handed: decoded pixels frozen on the UI thread, so painting it
/// needs no store and no worker.
#[derive(Clone, Default)]
pub struct FrozenAssets(pub Arc<HashMap<String, Arc<ColorImage>>>);

const HOST_ID: &str = "asset-host";
const FROZEN_ID: &str = "frozen-assets";

/// Puts the host in the context, for painting to find.
pub fn install(ctx: &egui::Context, host: Arc<AssetHost>) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(HOST_ID), host));
}

/// The host in the context, if there is one.
pub fn host(ctx: &egui::Context) -> Option<Arc<AssetHost>> {
    ctx.data(|data| data.get_temp::<Arc<AssetHost>>(egui::Id::unique(HOST_ID)))
}

/// Gives a context (a snapshot's) the pictures to paint instead of a host.
pub fn freeze(ctx: &egui::Context, frozen: FrozenAssets) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique(FROZEN_ID), frozen));
}

/// The picture named `id` as the context shows it: from what it was handed, else from the host,
/// else missing.
pub fn lookup(ctx: &egui::Context, id: &str) -> AssetImage {
    if let Some(frozen) =
        ctx.data(|data| data.get_temp::<FrozenAssets>(egui::Id::unique(FROZEN_ID)))
    {
        return frozen.0.get(id).map_or(AssetImage::Missing, |image| {
            AssetImage::Ready(Arc::clone(image))
        });
    }
    host(ctx).map_or(AssetImage::Missing, |host| host.image(id, ctx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::annotation::asset::StoredAsset;
    use crate::service::work_queue::wait_until;
    use crate::store::Store;

    fn shared() -> SharedStore {
        Arc::new(Mutex::new(Store::open_in_memory().unwrap()))
    }

    fn stored(seed: u8) -> StoredAsset {
        let image =
            image::RgbaImage::from_fn(12, 8, |x, y| image::Rgba([seed, x as u8, y as u8, 255]));
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            image.as_raw(),
            12,
            8,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        ingest::ingest(&png).unwrap().stored()
    }

    fn wait(host: &Arc<AssetHost>, ctx: &egui::Context, id: &str) -> AssetImage {
        let mut loaded = None;
        wait_until("the picture never loaded", || {
            let image = host.image(id, ctx);
            if !matches!(image, AssetImage::Loading) {
                loaded = Some(image);
            }
            loaded.is_some()
        });
        loaded.expect("loaded")
    }

    #[test]
    fn a_stored_picture_loads_off_the_calling_thread_and_is_kept_decoded() {
        let store = shared();
        let asset = stored(1);
        store.lock().unwrap().put_asset(&asset).unwrap();
        let host = AssetHost::new(store);
        let ctx = egui::Context::default();
        assert!(matches!(host.image(&asset.id, &ctx), AssetImage::Loading));
        let AssetImage::Ready(pixels) = wait(&host, &ctx, &asset.id) else {
            panic!("not ready");
        };
        assert_eq!(pixels.size, [12, 8]);
        assert!(Arc::ptr_eq(&pixels, &host.ready(&asset.id).unwrap()));
        // Asked again, it is the same decode.
        let AssetImage::Ready(again) = host.image(&asset.id, &ctx) else {
            panic!();
        };
        assert!(Arc::ptr_eq(&pixels, &again));
    }

    #[test]
    fn a_picture_not_stored_is_missing_and_appears_once_it_arrives() {
        let store = shared();
        let asset = stored(2);
        let host = AssetHost::new(store.clone());
        let ctx = egui::Context::default();
        assert!(matches!(wait(&host, &ctx, &asset.id), AssetImage::Missing));
        store.lock().unwrap().put_asset_from_cloud(&asset).unwrap();
        // It is looked for again after a moment, not on every frame.
        assert!(matches!(host.image(&asset.id, &ctx), AssetImage::Missing));
        std::thread::sleep(RETRY_AFTER + Duration::from_millis(100));
        let _ = host.image(&asset.id, &ctx);
        assert!(matches!(wait(&host, &ctx, &asset.id), AssetImage::Ready(_)));
    }

    #[test]
    fn a_stored_row_that_is_not_its_name_is_damaged_not_shown() {
        let store = shared();
        let mut asset = stored(3);
        let real = asset.id.clone();
        // A row whose bytes do not hash to its id (as damage on disk would leave it).
        asset.data = stored(4).data;
        store.lock().unwrap().put_asset_from_cloud(&asset).unwrap();
        let host = AssetHost::new(store);
        let ctx = egui::Context::default();
        assert!(matches!(wait(&host, &ctx, &real), AssetImage::Corrupt));
        assert!(host.ready(&real).is_none());
    }

    #[test]
    fn a_just_added_picture_needs_no_read() {
        let host = AssetHost::new(shared());
        host.insert_ready("x", ColorImage::example());
        assert!(host.ready("x").is_some());
        assert!(host.ready("y").is_none());
    }

    #[test]
    fn a_context_with_frozen_pictures_never_asks_the_host() {
        let ctx = egui::Context::default();
        assert!(
            matches!(lookup(&ctx, "a"), AssetImage::Missing),
            "no host, no pictures"
        );
        let host = AssetHost::new(shared());
        install(&ctx, host);
        let picture = Arc::new(ColorImage::example());
        freeze(
            &ctx,
            FrozenAssets(Arc::new(HashMap::from([("a".to_owned(), picture)]))),
        );
        assert!(matches!(lookup(&ctx, "a"), AssetImage::Ready(_)));
        assert!(matches!(lookup(&ctx, "b"), AssetImage::Missing));
    }

    #[test]
    fn an_older_read_cannot_hide_a_newly_inserted_picture() {
        let host = AssetHost::new(shared());
        let first = Arc::new(display::requested());
        lock(&host.slots).insert("x".to_owned(), Slot::Loading(first.clone()));
        let (wake, count) = crate::service::notify::counting::counter();
        let mut window = display::Window::default();
        window.begin(wake);
        assert!(matches!(
            host.image("x", &egui::Context::default()),
            AssetImage::Loading
        ));
        window.end();
        first.wake();
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        host.insert_ready("x", ColorImage::example());
        let held = host.ready("x").unwrap();
        host.load("x", &first);
        assert!(Arc::ptr_eq(&held, &host.ready("x").unwrap()));
    }

    #[test]
    fn a_frozen_picture_survives_pressure_then_the_host_reads_the_original_again() {
        let store = shared();
        let asset = stored(9);
        store.lock().unwrap().put_asset(&asset).unwrap();
        let mut host = AssetHost::new(store);
        Arc::get_mut(&mut host).unwrap().pool = Budget::new(0);
        let ctx = egui::Context::default();
        cache::control::track_windows(&ctx);
        ctx.run_ui(Default::default(), |_| {
            assert!(matches!(host.image(&asset.id, &ctx), AssetImage::Loading));
        })
        .textures_delta
        .clear();
        wait_until("picture delivery", || host.ready(&asset.id).is_some());
        host.pool.trim();
        let frozen = FrozenAssets(Arc::new(HashMap::from([(
            asset.id.clone(),
            host.ready(&asset.id).unwrap(),
        )])));
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        host.pool.trim();
        assert!(Arc::ptr_eq(
            &frozen.0[&asset.id],
            &host.ready(&asset.id).unwrap()
        ));
        drop(frozen);
        host.pool.trim();
        assert!(host.ready(&asset.id).is_none());
        ctx.run_ui(Default::default(), |_| {
            assert!(matches!(host.image(&asset.id, &ctx), AssetImage::Loading));
        })
        .textures_delta
        .clear();
        wait_until("reread stored picture", || host.ready(&asset.id).is_some());
    }
}
