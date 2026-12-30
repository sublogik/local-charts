//! egui's HTTP(S) loader for remote artwork. Disk reads, stale-copy
//! refreshes and downloads all run on the images queue. A miss never
//! waits on the frame thread. An expired disk copy remains useful when
//! the refresh fails. Other schemes belong to egui's own loaders.

use crate::service::cache::disk::{self, DiskCache, Kind, digest_name};
use crate::service::{cache::display, work_queue};
use eframe::egui::{
    self,
    load::{Bytes, BytesLoadResult, BytesLoader, BytesPoll, LoadError},
};
use local_charts_market_core::cache::{Budget, Class, Resident};
use local_charts_market_core::lock::lock;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

const SOFT_TTL: Duration = Duration::from_secs(30 * 86_400);
const FAILURE_RETRY: Duration = Duration::from_secs(180);
const MAX_IMAGE_BYTES: u64 = 1024 * 1024;

type Job = Box<dyn FnOnce() + Send + 'static>;
type Fetch = Box<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;

struct Encoded {
    bytes: Arc<[u8]>,
    mime: &'static str,
}

enum Entry {
    // Distinguish a retry of the very same URI after forget or clear.
    Pending(Arc<display::Delivery>),
    Ready {
        request: std::sync::Weak<display::Delivery>,
        value: Resident<Encoded>,
        size: usize,
    },
    Failed {
        retry_at: Instant,
        message: Resident<String>,
    },
}

impl Entry {
    fn matches(&self, token: &Arc<display::Delivery>) -> bool {
        match self {
            Self::Pending(request) => Arc::ptr_eq(request, token),
            Self::Ready { request, .. } => request.as_ptr() == Arc::as_ptr(token),
            Self::Failed { .. } => false,
        }
    }

    fn keep(&self, now: Instant) -> bool {
        match self {
            Self::Pending(_) => true,
            Self::Ready { value, .. } => value.is_resident(),
            Self::Failed { retry_at, .. } => now < *retry_at,
        }
    }
}

struct Inner {
    disk: &'static DiskCache,
    pool: Budget,
    fetch: Fetch,
    spawn: Box<dyn Fn(Job) + Send + Sync>,
    failure_retry: Duration,
    entries: Mutex<HashMap<String, Entry>>,
    // Serialize publication to disk only, never a download or a frame.
    writing: Mutex<()>,
}

pub struct CachedImageLoader {
    inner: Arc<Inner>,
}

static LIVE: OnceLock<Arc<Inner>> = OnceLock::new();

/// Puts the cached loader in front of egui's own. Call after `install_image_loaders`: egui asks
/// the most recently added loader first.
pub fn install(ctx: &egui::Context) {
    let loader = CachedImageLoader::new(
        disk::global(),
        Box::new(|url| {
            crate::service::net::http::get_bytes(url, MAX_IMAGE_BYTES)
                .map_err(|error| error.to_string())
        }),
        Box::new(|job| work_queue::IMAGES.submit(job)),
    );
    let _ = LIVE.set(Arc::clone(&loader.inner));
    ctx.add_bytes_loader(Arc::new(loader));
}

/// Forgets what the live loader holds in memory, after the disk cache was cleared.
pub fn clear_memory() {
    if let Some(inner) = LIVE.get() {
        inner.forget_all();
    }
}

impl CachedImageLoader {
    pub const ID: &'static str = egui::generate_loader_id!(CachedImageLoader);

    fn new(disk: &'static DiskCache, fetch: Fetch, spawn: Box<dyn Fn(Job) + Send + Sync>) -> Self {
        Self {
            inner: Arc::new(Inner {
                disk,
                fetch,
                spawn,
                failure_retry: FAILURE_RETRY,
                pool: crate::service::cache::memory().clone(),
                entries: Mutex::default(),
                writing: Mutex::default(),
            }),
        }
    }
}

impl BytesLoader for CachedImageLoader {
    fn id(&self) -> &str {
        Self::ID
    }

    fn load(&self, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        if !is_remote(uri) {
            return Err(LoadError::NotSupported);
        }
        self.inner.load(ctx, uri)
    }

    fn forget(&self, uri: &str) {
        lock(&self.inner.entries).remove(uri);
    }

    fn forget_all(&self) {
        self.inner.forget_all();
    }

    fn has_pending(&self) -> bool {
        lock(&self.inner.entries)
            .values()
            .any(|entry| matches!(entry, Entry::Pending(_)))
    }

    fn end_pass(&self, pass: u64) {
        if pass.is_multiple_of(64) {
            let now = Instant::now();
            lock(&self.inner.entries).retain(|_, entry| entry.keep(now));
        }
    }

    fn byte_size(&self) -> usize {
        lock(&self.inner.entries)
            .values()
            .filter_map(|entry| match entry {
                Entry::Ready { value, size, .. } if value.is_resident() => Some(*size),
                _ => None,
            })
            .sum()
    }
}

pub(crate) fn is_remote(uri: &str) -> bool {
    uri.starts_with("https://") || uri.starts_with("http://")
}

impl Inner {
    fn forget_all(&self) {
        lock(&self.entries).clear();
    }

    fn load(self: &Arc<Self>, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        let token;
        {
            let mut entries = lock(&self.entries);
            match entries.get_mut(uri) {
                Some(Entry::Ready { value, .. }) => {
                    if let Some(image) = value.get() {
                        return Ok(BytesPoll::Ready {
                            size: None,
                            bytes: Bytes::Shared(image.bytes.clone()),
                            mime: Some(image.mime.to_owned()),
                        });
                    }
                }
                Some(Entry::Pending(job)) => {
                    job.join();
                    return Ok(BytesPoll::Pending { size: None });
                }
                Some(Entry::Failed { retry_at, message }) if Instant::now() < *retry_at => {
                    return Err(LoadError::Loading(
                        message.get().as_deref().cloned().unwrap_or_default(),
                    ));
                }
                _ => {}
            }
            token = Arc::new(display::requested());
            entries.insert(uri.to_owned(), Entry::Pending(token.clone()));
        }
        let generation = self.disk.generation();
        let viewport = ctx.viewport_id();
        let inner = self.clone();
        let ctx = ctx.clone();
        let uri = uri.to_owned();
        (self.spawn)(Box::new(move || {
            let wake = || {
                if !token.wake() {
                    ctx.request_repaint_of(viewport);
                }
            };
            inner.read(&uri, &token, generation, &wake);
            wake();
        }));
        Ok(BytesPoll::Pending { size: None })
    }

    fn current(&self, uri: &str, token: &Arc<display::Delivery>) -> bool {
        lock(&self.entries)
            .get(uri)
            .is_some_and(|entry| entry.matches(token))
    }

    fn read(&self, uri: &str, token: &Arc<display::Delivery>, generation: u64, wake: &dyn Fn()) {
        let name = digest_name(uri);
        let mut refresh = false;
        if let Some(stored) = self.disk.read_bounded(Kind::Images, &name, MAX_IMAGE_BYTES)
            && let Some(mime) = sniff_mime(&stored.bytes)
        {
            refresh = stored.age(SystemTime::now()) > SOFT_TTL;
            self.publish(uri, token, stored.bytes, mime);
            if !refresh {
                return;
            }
            wake();
        }
        if !self.current(uri, token) {
            return;
        }
        let result = (self.fetch)(uri).and_then(|bytes| {
            sniff_mime(&bytes)
                .filter(|_| bytes.len() as u64 <= MAX_IMAGE_BYTES)
                .map(|mime| (bytes, mime))
                .ok_or_else(|| "not an image".to_owned())
        });
        match result {
            Ok((bytes, mime)) => {
                {
                    let _writing = lock(&self.writing);
                    if !self.current(uri, token) {
                        return;
                    }
                    self.disk.write(Kind::Images, &name, &bytes, generation);
                }
                if !refresh {
                    self.publish(uri, token, bytes, mime);
                }
            }
            Err(message) if !refresh => {
                let mut entries = lock(&self.entries);
                if let Some(entry) = entries.get_mut(uri)
                    && entry.matches(token)
                {
                    *entry = Entry::Failed {
                        retry_at: Instant::now() + self.failure_retry,
                        message: self.pool.keep(
                            Class::Text,
                            uri.len() + message.capacity() + size_of::<String>(),
                            Arc::new(message),
                        ),
                    };
                }
            }
            Err(_) => {}
        }
    }

    fn publish(
        &self,
        uri: &str,
        token: &Arc<display::Delivery>,
        bytes: Vec<u8>,
        mime: &'static str,
    ) {
        let size = bytes.len();
        let encoded = Arc::new(Encoded {
            bytes: bytes.into(),
            mime,
        });
        let mut entries = lock(&self.entries);
        if let Some(entry) = entries.get_mut(uri)
            && entry.matches(token)
        {
            token.hold(&encoded);
            let value = self.pool.keep(
                Class::Pictures,
                size + uri.len() + size_of::<Encoded>(),
                encoded,
            );
            *entry = Entry::Ready {
                request: Arc::downgrade(token),
                value,
                size,
            };
        }
    }
}

/// The MIME type of an image by its leading bytes, or `None` for anything else — an HTML error
/// page, an empty body, a truncated download.
pub fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if is_svg(bytes) {
        Some("image/svg+xml")
    } else {
        None
    }
}

fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::cache::disk::testing::TempCache;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest-of-file";
    const URL: &str = "https://cdn.example/btc.png?1";

    struct Fixture {
        temp: TempCache,
        fetches: Arc<AtomicUsize>,
        /// What the next download answers with.
        reply: Arc<Mutex<Result<Vec<u8>, String>>>,
        /// Jobs held back, when a test wants to run them later.
        deferred: Arc<Mutex<Vec<Job>>>,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                temp: TempCache::new(),
                fetches: Arc::new(AtomicUsize::new(0)),
                reply: Arc::new(Mutex::new(Ok(PNG.to_vec()))),
                deferred: Arc::new(Mutex::new(Vec::new())),
            }
        }

        /// A loader over the same directory, as a relaunch would build one. Downloads run
        /// inline, unless `defer` holds them for `run_deferred`.
        fn loader(&self, defer: bool) -> CachedImageLoader {
            let disk: &'static DiskCache = Box::leak(Box::new(DiskCache::at(self.temp.path())));
            let (fetches, reply) = (Arc::clone(&self.fetches), Arc::clone(&self.reply));
            let deferred = Arc::clone(&self.deferred);
            let mut loader = CachedImageLoader::new(
                disk,
                Box::new(move |_| {
                    fetches.fetch_add(1, Ordering::SeqCst);
                    reply.lock().unwrap().clone()
                }),
                Box::new(move |job| {
                    if defer {
                        deferred.lock().unwrap().push(job);
                    } else {
                        job();
                    }
                }),
            );
            Arc::get_mut(&mut loader.inner).unwrap().failure_retry = Duration::ZERO;
            loader
        }

        fn run_deferred(&self) {
            let jobs: Vec<Job> = self.deferred.lock().unwrap().drain(..).collect();
            for job in jobs {
                job();
            }
        }

        fn fetches(&self) -> usize {
            self.fetches.load(Ordering::SeqCst)
        }
    }

    fn is_ready(result: &BytesLoadResult) -> bool {
        matches!(result, Ok(BytesPoll::Ready { .. }))
    }

    fn is_pending(result: &BytesLoadResult) -> bool {
        matches!(result, Ok(BytesPoll::Pending { .. }))
    }

    fn age_on_disk(fixture: &Fixture, url: &str, age: Duration) {
        let path = fixture
            .temp
            .path()
            .join("images")
            .join(&digest_name(url)[..2])
            .join(digest_name(url));
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - age)
            .unwrap();
    }

    #[test]
    fn a_miss_downloads_once_then_serves_from_memory_with_its_mime() {
        let fixture = Fixture::new();
        let loader = fixture.loader(false);
        let ctx = egui::Context::default();
        assert!(is_pending(&loader.load(&ctx, URL)));
        let Ok(BytesPoll::Ready { bytes, mime, .. }) = loader.load(&ctx, URL) else {
            panic!("ready after the download");
        };
        assert_eq!(bytes.as_ref(), PNG);
        assert_eq!(mime.as_deref(), Some("image/png"));
        assert!(is_ready(&loader.load(&ctx, URL)));
        assert_eq!(fixture.fetches(), 1);
    }

    #[test]
    fn a_relaunch_reads_from_disk_off_the_frame_without_the_network() {
        let fixture = Fixture::new();
        let ctx = egui::Context::default();
        fixture.loader(false).load(&ctx, URL).ok();

        let relaunched = fixture.loader(true);
        assert!(is_pending(&relaunched.load(&ctx, URL)));
        assert!(is_pending(&relaunched.load(&ctx, URL)));
        assert_eq!(lock(&fixture.deferred).len(), 1);
        fixture.run_deferred();
        assert!(is_ready(&relaunched.load(&ctx, URL)));
        assert_eq!(fixture.fetches(), 1, "no second download");
    }

    #[test]
    fn a_stale_copy_shows_at_once_and_is_renewed_in_the_background() {
        let fixture = Fixture::new();
        let ctx = egui::Context::default();
        fixture.loader(false).load(&ctx, URL).ok();
        age_on_disk(&fixture, URL, Duration::from_secs(40 * 86_400));
        *fixture.reply.lock().unwrap() = Ok(b"GIF89anew".to_vec());

        let relaunched = fixture.loader(false);
        assert!(is_pending(&relaunched.load(&ctx, URL)));
        assert!(is_ready(&relaunched.load(&ctx, URL)));
        assert_eq!(fixture.fetches(), 2, "one refresh");
        // The renewed copy is what the next launch sees.
        let stored = relaunched
            .inner
            .disk
            .read(Kind::Images, &digest_name(URL))
            .unwrap();
        assert_eq!(stored.bytes, b"GIF89anew");
        assert!(stored.age(SystemTime::now()) < Duration::from_secs(60));
    }

    #[test]
    fn a_failed_refresh_keeps_the_stale_copy() {
        let fixture = Fixture::new();
        let ctx = egui::Context::default();
        fixture.loader(false).load(&ctx, URL).ok();
        age_on_disk(&fixture, URL, Duration::from_secs(40 * 86_400));
        *fixture.reply.lock().unwrap() = Err("offline".to_owned());

        let relaunched = fixture.loader(false);
        assert!(is_pending(&relaunched.load(&ctx, URL)));
        assert!(is_ready(&relaunched.load(&ctx, URL)));
        assert!(is_ready(&relaunched.load(&ctx, URL)));
        let stored = relaunched
            .inner
            .disk
            .read(Kind::Images, &digest_name(URL))
            .unwrap();
        assert_eq!(stored.bytes, PNG);
    }

    #[test]
    fn a_failed_download_is_an_error_now_and_retried_later_not_pinned() {
        let fixture = Fixture::new();
        let loader = fixture.loader(false);
        let ctx = egui::Context::default();
        *fixture.reply.lock().unwrap() = Err("offline".to_owned());
        assert!(is_pending(&loader.load(&ctx, URL)));
        // The retry delay has passed (zero in this fixture): the network is asked again.
        *fixture.reply.lock().unwrap() = Ok(PNG.to_vec());
        assert!(is_pending(&loader.load(&ctx, URL)));
        assert!(is_ready(&loader.load(&ctx, URL)));
        assert_eq!(fixture.fetches(), 2);
    }

    #[test]
    fn a_failure_waits_out_its_retry_delay() {
        let fixture = Fixture::new();
        let mut loader = fixture.loader(false);
        Arc::get_mut(&mut loader.inner).unwrap().failure_retry = Duration::from_secs(3_600);
        let ctx = egui::Context::default();
        *fixture.reply.lock().unwrap() = Err("offline".to_owned());
        loader.load(&ctx, URL).ok();
        for _ in 0..3 {
            assert!(matches!(
                loader.load(&ctx, URL),
                Err(LoadError::Loading(message)) if message == "offline"
            ));
        }
        assert_eq!(fixture.fetches(), 1);
    }

    #[test]
    fn a_body_that_is_not_an_image_is_never_cached() {
        let fixture = Fixture::new();
        let mut loader = fixture.loader(false);
        Arc::get_mut(&mut loader.inner).unwrap().failure_retry = Duration::from_secs(3_600);
        let ctx = egui::Context::default();
        *fixture.reply.lock().unwrap() = Ok(b"<!doctype html><title>429</title>".to_vec());
        loader.load(&ctx, URL).ok();
        assert!(loader.load(&ctx, URL).is_err());
        assert!(
            loader
                .inner
                .disk
                .read(Kind::Images, &digest_name(URL))
                .is_none()
        );
    }

    #[test]
    fn other_schemes_are_left_to_the_other_loaders() {
        let fixture = Fixture::new();
        let loader = fixture.loader(false);
        let ctx = egui::Context::default();
        for uri in [
            "file:///tmp/a.png",
            "bytes://logo",
            "ftp://x/a.png",
            "a.png",
        ] {
            assert!(matches!(
                loader.load(&ctx, uri),
                Err(LoadError::NotSupported)
            ));
        }
        assert_eq!(fixture.fetches(), 0);
    }

    #[test]
    fn forgetting_memory_reloads_from_disk_not_the_network() {
        let fixture = Fixture::new();
        let loader = fixture.loader(false);
        let ctx = egui::Context::default();
        loader.load(&ctx, URL).ok();
        assert!(loader.byte_size() > 0);
        loader.forget_all();
        assert_eq!(loader.byte_size(), 0);
        assert!(is_pending(&loader.load(&ctx, URL)));
        assert!(is_ready(&loader.load(&ctx, URL)));
        loader.forget(URL);
        assert!(is_pending(&loader.load(&ctx, URL)));
        assert!(is_ready(&loader.load(&ctx, URL)));
        assert_eq!(fixture.fetches(), 1);
    }

    #[test]
    fn a_download_that_finishes_after_a_clear_leaves_no_trace() {
        let fixture = Fixture::new();
        let loader = fixture.loader(true);
        let ctx = egui::Context::default();
        assert!(is_pending(&loader.load(&ctx, URL)));
        // The user clears the cache while the download is in flight.
        loader.inner.disk.clear(None);
        loader.inner.forget_all();
        fixture.run_deferred();

        assert_eq!(
            fixture.fetches(),
            0,
            "an invalidated job never needs the network"
        );
        assert!(
            loader
                .inner
                .disk
                .read(Kind::Images, &digest_name(URL))
                .is_none()
        );
        assert_eq!(loader.byte_size(), 0);
        // Asking again starts over.
        assert!(is_pending(&loader.load(&ctx, URL)));
    }

    #[test]
    fn mime_types_are_sniffed_from_the_leading_bytes() {
        assert_eq!(sniff_mime(PNG), Some("image/png"));
        assert_eq!(sniff_mime(&[0xFF, 0xD8, 0xFF, 0xE0, 0]), Some("image/jpeg"));
        assert_eq!(sniff_mime(b"GIF89a.."), Some("image/gif"));
        assert_eq!(sniff_mime(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff_mime(b"  <svg xmlns=\"x\"/>"), Some("image/svg+xml"));
        assert_eq!(
            sniff_mime(b"<?xml version=\"1.0\"?>\n<svg/>"),
            Some("image/svg+xml")
        );
        for rejected in [
            &b""[..],
            b"<!doctype html><html><svg></svg></html>",
            b"{\"error\":\"rate limited\"}",
            b"RIFF\0\0\0\0WAVE",
            b"\x89PNG",
        ] {
            assert_eq!(sniff_mime(rejected), None, "{rejected:?}");
        }
    }

    #[test]
    fn memory_eviction_drops_oldest_ready_entries_while_disk_still_serves_them() {
        let fixture = Fixture::new();
        let mut loader = fixture.loader(false);
        Arc::get_mut(&mut loader.inner).unwrap().pool =
            Budget::new((PNG.len() + "https://cdn.example/1.png".len() + size_of::<Encoded>()) * 2);
        let ctx = egui::Context::default();
        let (u1, u2, u3) = (
            "https://cdn.example/1.png",
            "https://cdn.example/2.png",
            "https://cdn.example/3.png",
        );
        for url in [u1, u2, u3] {
            assert!(is_pending(&loader.load(&ctx, url)));
            assert!(is_ready(&loader.load(&ctx, url)));
        }
        assert_eq!(loader.byte_size(), PNG.len() * 2);
        loader.end_pass(0);
        let entries = lock(&loader.inner.entries);
        assert!(!entries.contains_key(u1));
        assert!(entries.contains_key(u2));
        assert!(entries.contains_key(u3));
        drop(entries);

        // Evicted image reloads from disk without another network fetch.
        assert!(is_pending(&loader.load(&ctx, u1)));
        assert!(is_ready(&loader.load(&ctx, u1)));
        assert_eq!(fixture.fetches(), 3);
    }

    /// Use real loaders with a local PNG behind every URI. Repeated symbols
    /// on the chart and watchlist should share both decoded pixels and texture.
    #[test]
    #[ignore = "offline desk benchmark, run with --nocapture --test-threads=1"]
    fn light_bench_logos() {
        use egui::load::{SizeHint, TexturePoll};

        let fixture = Fixture::new();
        *lock(&fixture.reply) =
            Ok(include_bytes!("../../../assets/source_logos/alpaca.png").to_vec());
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        let mut loader = fixture.loader(false);
        Arc::get_mut(&mut loader.inner).unwrap().spawn =
            Box::new(|job| work_queue::IMAGES.submit(job));
        ctx.add_bytes_loader(Arc::new(loader));
        crate::ui::kit::logo_loader::install(&ctx);
        let urls: Vec<_> = (0..60)
            .map(|n| format!("https://example.invalid/{n}.png"))
            .collect();
        let load = |uri: &str| match ctx
            .try_load_texture(uri, egui::TextureOptions::LINEAR, SizeHint::Width(24))
            .unwrap()
        {
            TexturePoll::Pending { .. } => None,
            TexturePoll::Ready { texture } => Some(texture.id),
        };
        let start = Instant::now();
        let mut first = Vec::new();
        for uri in &urls {
            std::hint::black_box(load(uri));
        }
        let first_frame = start.elapsed();
        work_queue::wait_until("logo textures", || {
            first = urls.iter().filter_map(|uri| load(uri)).collect();
            first.len() == urls.len()
        });
        let initial = start.elapsed();
        for _ in 0..100 {
            for (uri, id) in urls.iter().zip(&first) {
                assert_eq!(load(uri), Some(*id));
            }
        }
        assert_eq!(fixture.fetches(), urls.len());
        let loaders = ctx.loaders();
        let bytes = loaders
            .bytes
            .lock()
            .iter()
            .map(|l| l.byte_size())
            .sum::<usize>();
        let images = loaders
            .image
            .lock()
            .iter()
            .map(|l| l.byte_size())
            .sum::<usize>();
        let textures = loaders
            .texture
            .lock()
            .iter()
            .map(|l| l.byte_size())
            .sum::<usize>();
        eprintln!(
            "60 logos: {bytes} encoded, {images} decoded, {textures} texture bytes, submitted {first_frame:?}, all ready {initial:?}"
        );
    }

    #[test]
    fn forgetting_and_reasking_for_the_same_uri_retires_the_old_worker() {
        let fixture = Fixture::new();
        let ctx = egui::Context::default();
        let loader = fixture.loader(true);
        assert!(is_pending(&loader.load(&ctx, URL)));
        let first = lock(&fixture.deferred).pop().unwrap();
        let token = match &lock(&loader.inner.entries)[URL] {
            Entry::Pending(token) => token.clone(),
            _ => panic!("the first read should be pending"),
        };
        loader.forget(URL);
        assert!(is_pending(&loader.load(&ctx, URL)));
        first();
        loader.inner.publish(URL, &token, PNG.to_vec(), "image/png");
        assert_eq!(loader.byte_size(), 0);
        assert!(is_pending(&loader.load(&ctx, URL)));
        *lock(&fixture.reply) = Ok(b"GIF89anew".to_vec());
        fixture.run_deferred();
        let Ok(BytesPoll::Ready { bytes, .. }) = loader.load(&ctx, URL) else {
            panic!("not ready")
        };
        assert_eq!(bytes.as_ref(), b"GIF89anew");
        assert_eq!(fixture.fetches(), 1);
    }

    #[test]
    fn closing_the_first_window_during_a_read_still_serves_the_other_once() {
        let fixture = Fixture::new();
        let mut loader = fixture.loader(true);
        let pool = Budget::new(0);
        Arc::get_mut(&mut loader.inner).unwrap().pool = pool.clone();
        let ctx = egui::Context::default();
        let (wake, calls) = crate::service::notify::counting::counter();
        let mut first = display::Window::default();
        let mut second = display::Window::default();
        for view in [&mut first, &mut second] {
            view.begin(wake.clone());
            assert!(is_pending(&loader.load(&ctx, URL)));
            view.end();
        }
        drop(first);
        fixture.run_deferred();
        pool.trim();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        second.begin(wake);
        assert!(is_ready(&loader.load(&ctx, URL)));
        second.end();
        pool.trim();
        assert_eq!(loader.byte_size(), 0);
        assert_eq!(fixture.fetches(), 1);
    }
}
