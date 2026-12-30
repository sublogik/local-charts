//! One remote picture per URL and physical size. Watchlists, charts and
//! frozen captures share the pixels. Texture handles belong to this egui
//! context and stay pinned while any of its viewports paints them.

mod decode;
#[cfg(test)]
mod tests;

use crate::service::{
    cache::{self, display},
    image::loader::is_remote,
    work_queue,
};
use decode::Size;
use eframe::egui::{
    self, ColorImage, TextureHandle, TextureOptions,
    load::{
        BytesPoll, ImageLoadResult, ImageLoader, ImagePoll, LoadError, SizeHint, SizedTexture,
        TextureLoadResult, TextureLoader, TexturePoll,
    },
};
use local_charts_market_core::{
    cache::{Budget, Class, Resident},
    lock::lock,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RETRY: Duration = Duration::from_secs(180);

pub(crate) fn install(ctx: &egui::Context) {
    if ctx.is_loader_installed(egui::generate_loader_id!(Pictures)) {
        return;
    }
    let pictures = Pictures::new(cache::memory().clone());
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("shared-logo-pixels"), pictures.clone()));
    ctx.add_image_loader(pictures.clone());
    ctx.add_texture_loader(Arc::new(Textures(pictures.clone())));
}
/// A frozen capture uses the best copy already on screen if its own
/// higher-resolution pixels are still on the way.
pub(crate) fn snapshot(ctx: &egui::Context, uri: &str, width: u32) -> Option<Arc<ColorImage>> {
    match ctx.try_load_image(uri, SizeHint::Width(width)) {
        Ok(ImagePoll::Ready { image }) => Some(image),
        _ => ctx
            .data(|data| data.get_temp::<Arc<Pictures>>(egui::Id::unique("shared-logo-pixels")))?
            .best(uri),
    }
}

type Entries = HashMap<String, HashMap<Size, Entry>>;

struct Pictures {
    pool: Budget,
    entries: Arc<Mutex<Entries>>,
}

struct Textures(Arc<Pictures>);

enum Entry {
    Pending(Arc<display::Delivery>),
    Ready(Ready),
    Failed(Instant, Resident<String>),
}

struct Ready {
    image: Resident<ColorImage>,
    textures: HashMap<TextureOptions, Resident<TextureHandle>>,
    bytes: usize,
}
impl Entry {
    fn hit(&self) -> Option<ImageLoadResult> {
        match self {
            Self::Ready(ready) => Some(Ok(ImagePoll::Ready {
                image: ready.image.get()?,
            })),
            Self::Pending(request) => {
                request.join();
                Some(Ok(ImagePoll::Pending { size: None }))
            }
            Self::Failed(at, why) if at.elapsed() < RETRY => Some(Err(LoadError::Loading(
                why.get().as_deref().cloned().unwrap_or_default(),
            ))),
            _ => None,
        }
    }

    fn complete(
        &mut self,
        token: &Arc<display::Delivery>,
        result: Result<ColorImage, LoadError>,
        uri: &str,
        pool: &Budget,
    ) -> bool {
        if !matches!(self, Self::Pending(current) if Arc::ptr_eq(current, token)) {
            return false;
        }
        *self = match result {
            Ok(pixels) => {
                let bytes = pixels.pixels.capacity() * size_of::<egui::Color32>();
                let image = Arc::new(pixels);
                token.hold(&image);
                Self::Ready(Ready {
                    image: pool.keep(
                        Class::Pictures,
                        bytes + uri.len() + size_of::<Ready>(),
                        image,
                    ),
                    textures: HashMap::new(),
                    bytes,
                })
            }
            Err(error) => {
                let message = error.to_string();
                Self::Failed(
                    Instant::now(),
                    pool.keep(
                        Class::Text,
                        message.capacity() + uri.len() + size_of::<String>(),
                        Arc::new(message),
                    ),
                )
            }
        };
        true
    }
}

impl Pictures {
    fn new(pool: Budget) -> Arc<Self> {
        Arc::new(Self {
            pool,
            entries: Default::default(),
        })
    }

    fn pixels(&self, ctx: &egui::Context, uri: &str, size: Size) -> ImageLoadResult {
        if !is_remote(uri) {
            return Err(LoadError::NotSupported);
        }
        if let Some(hit) = lock(&self.entries)
            .get(uri)
            .and_then(|sizes| sizes.get(&size))
            .and_then(Entry::hit)
        {
            return hit;
        }
        let BytesPoll::Ready { bytes, .. } = ctx.try_load_bytes(uri)? else {
            return Ok(ImagePoll::Pending { size: None });
        };
        if !decode::supported(bytes.as_ref()) {
            return Err(LoadError::NotSupported);
        }
        let token = Arc::new(display::requested());
        {
            let mut entries = lock(&self.entries);
            let sizes = entries.entry(uri.to_owned()).or_default();
            // A concurrent image or texture request can win during the
            // byte lookup. Never fork a second decode for the same size.
            if let Some(hit) = sizes.get(&size).and_then(Entry::hit) {
                return hit;
            }
            sizes.insert(size, Entry::Pending(token.clone()));
        }
        let entries = self.entries.clone();
        let pool = self.pool.clone();
        let uri = uri.to_owned();
        let viewport = ctx.viewport_id();
        let ctx = ctx.clone();
        work_queue::IMAGES.submit(move || {
            let result = decode::decode(bytes.as_ref(), size);
            {
                let mut entries = lock(&entries);
                let Some(slot) = entries.get_mut(&uri).and_then(|sizes| sizes.get_mut(&size))
                else {
                    return;
                };
                if !slot.complete(&token, result, &uri, &pool) {
                    return;
                }
            }
            if !token.wake() {
                ctx.request_repaint_of(viewport);
            }
        });
        Ok(ImagePoll::Pending { size: None })
    }

    fn best(&self, uri: &str) -> Option<Arc<ColorImage>> {
        lock(&self.entries)
            .get(uri)?
            .values()
            .filter_map(|slot| {
                if let Entry::Ready(ready) = slot {
                    ready.image.get()
                } else {
                    None
                }
            })
            .max_by_key(|image| image.pixels.len())
    }

    fn handle(
        &self,
        ctx: &egui::Context,
        uri: &str,
        size: Size,
        image: &Arc<ColorImage>,
        options: TextureOptions,
    ) -> Option<Arc<TextureHandle>> {
        let mut entries = lock(&self.entries);
        let Entry::Ready(ready) = entries.get_mut(uri)?.get_mut(&size)? else {
            return None;
        };
        if !ready.image.contains(image) {
            return None;
        }
        if let Some(handle) = ready.textures.get(&options).and_then(Resident::get) {
            return Some(handle);
        }
        drop(entries);
        // egui never calls two texture loaders concurrently on a context.
        // Do not call into it with a cache lock held.
        let handle = Arc::new(ctx.load_texture(uri, image.clone(), options));
        let mut entries = lock(&self.entries);
        let Entry::Ready(ready) = entries.get_mut(uri)?.get_mut(&size)? else {
            return None;
        };
        if !ready.image.contains(image) {
            return None;
        }
        ready.textures.insert(
            options,
            self.pool
                .keep(Class::Pictures, handle.byte_size(), handle.clone()),
        );
        Some(handle)
    }
}

impl ImageLoader for Pictures {
    fn id(&self) -> &str {
        egui::generate_loader_id!(Pictures)
    }

    fn load(&self, ctx: &egui::Context, uri: &str, hint: SizeHint) -> ImageLoadResult {
        self.pixels(ctx, uri, Size::from_hint(hint)?)
    }

    fn forget(&self, uri: &str) {
        lock(&self.entries).remove(uri);
    }

    fn forget_all(&self) {
        lock(&self.entries).clear();
    }

    fn has_pending(&self) -> bool {
        lock(&self.entries).values().any(|sizes| {
            sizes
                .values()
                .any(|entry| matches!(entry, Entry::Pending(_)))
        })
    }

    fn end_pass(&self, pass: u64) {
        // Empty keys are cheap. Sweep them occasionally instead of
        // visiting the entire watchlist on every tick.
        if !pass.is_multiple_of(64) {
            return;
        }
        lock(&self.entries).retain(|_, sizes| {
            sizes.retain(|_, entry| match entry {
                Entry::Pending(_) => true,
                Entry::Failed(at, _) => at.elapsed() < RETRY,
                Entry::Ready(ready) => ready.image.is_resident(),
            });
            !sizes.is_empty()
        });
    }

    fn byte_size(&self) -> usize {
        lock(&self.entries)
            .values()
            .flat_map(|sizes| sizes.values())
            .map(|entry| match entry {
                Entry::Ready(r) if r.image.is_resident() => r.bytes,
                _ => 0,
            })
            .sum()
    }
}

impl TextureLoader for Textures {
    fn id(&self) -> &str {
        egui::generate_loader_id!(Textures)
    }

    fn load(
        &self,
        ctx: &egui::Context,
        uri: &str,
        options: TextureOptions,
        hint: SizeHint,
    ) -> TextureLoadResult {
        let size = Size::from_hint(hint)?;
        let ImagePoll::Ready { image } = self.0.pixels(ctx, uri, size)? else {
            return Ok(TexturePoll::Pending { size: None });
        };
        let Some(handle) = self.0.handle(ctx, uri, size, &image, options) else {
            return Ok(TexturePoll::Pending { size: None });
        };
        let texture = SizedTexture::new(handle.id(), image.source_size);
        display::show(&image);
        display::show(&handle);
        Ok(TexturePoll::Ready { texture })
    }

    fn forget(&self, uri: &str) {
        self.0.forget(uri);
    }

    fn forget_all(&self) {
        self.0.forget_all();
    }

    fn byte_size(&self) -> usize {
        lock(&self.0.entries)
            .values()
            .flat_map(|sizes| sizes.values())
            .map(|entry| match entry {
                Entry::Ready(r) => {
                    r.textures.values().filter(|t| t.is_resident()).count() * r.bytes
                }
                _ => 0,
            })
            .sum()
    }
}
