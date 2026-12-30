//! The cache's controls: what launch sets up, and what Settings ▸ Storage reads and does.

use super::disk::{self, CacheStats, ClearOutcome, Limits};
use super::{display, lookup};
use crate::service::notify::Notify;
use crate::service::{
    image::{icon, loader},
    wiring, work_queue,
};
use eframe::egui;
use local_charts_market_core::lock::lock;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// How long after launch the folder is pruned, so the sweep never competes with first paint.
const PRUNE_DELAY: Duration = Duration::from_secs(10);

/// Sets the cache up for a launch: images served through it, lookups the first frame needs read
/// from disk, and the folder kept within its age and size limits. Call after
/// `install_image_loaders`.
pub fn launch(ctx: &egui::Context) {
    track_windows(ctx);
    loader::install(ctx);
    work_queue::IMAGES.submit(|| lookup::shared().warm(&icon::NAMESPACES));
    if disk::global().is_enabled() {
        std::thread::spawn(|| {
            std::thread::sleep(PRUNE_DELAY);
            disk::global().prune(SystemTime::now(), Limits::default());
        });
    }
}

/// Keep a window's visible cache entries until its next frame, even
/// while a different window is repainting or navigating through history.
pub(crate) fn track_windows(ctx: &egui::Context) {
    let windows = Arc::new(Mutex::new(
        HashMap::<egui::ViewportId, display::Window>::new(),
    ));
    let start = windows.clone();
    ctx.on_begin_pass(
        "pin displayed data",
        Arc::new(move |ctx| {
            let id = ctx.viewport_id();
            let ctx = ctx.clone();
            let wake = Notify::new(move || ctx.request_repaint_of(id));
            lock(&start).entry(id).or_default().begin(wake);
        }),
    );
    ctx.on_end_pass(
        "release retired frames",
        Arc::new(move |ctx| {
            let id = ctx.viewport_id();
            ctx.input(|input| {
                let mut windows = lock(&windows);
                if let Some(window) = windows.get_mut(&id) {
                    window.end();
                }
                windows.retain(|other, window| {
                    *other == id || window.painting() || input.raw.viewports.contains_key(other)
                });
            });
            super::memory().trim();
        }),
    );
}

/// What is cached and where. Walks the folder: call it off the UI thread.
pub fn stats() -> CacheStats {
    disk::global().stats()
}

/// Deletes everything cached and forgets what is held in memory, so the app starts over from the
/// network. Blocking; user data is not touched. Logos on screen show monograms until they load
/// again.
pub fn clear(ctx: &egui::Context) -> ClearOutcome {
    // A running fundamentals service holds its database open and reopens it as soon as a chart
    // asks again, so it alone deletes it and the sweep leaves its folder.
    let before = disk::global().bytes(disk::Kind::Fundamentals);
    let service = crate::service::fundamentals::clear();
    let mut skip = vec![disk::Kind::Updates];
    if service.is_some() {
        skip.push(disk::Kind::Fundamentals);
    }
    let mut outcome = disk::global().clear_except(&skip);
    if let Some(updates) = crate::service::update::desktop::clear_updates_if_idle(|| {
        disk::global().clear_only(disk::Kind::Updates)
    }) {
        outcome.freed_bytes += updates.freed_bytes;
        outcome.failures += updates.failures;
    }
    if let Some(failed) = service {
        outcome.freed_bytes +=
            before.saturating_sub(disk::global().bytes(disk::Kind::Fundamentals));
        outcome.failures += u64::from(failed);
    }
    clear_memory();
    // egui's own copies: decoded textures and the bytes behind them.
    ctx.forget_all_images();
    ctx.request_repaint();
    outcome
}

/// Empties every in-memory layer in front of the disk cache.
fn clear_memory() {
    super::clear();
    icon::clear_memory();
    // Retire writers before removing the tables they could repopulate.
    wiring::catalogs().clear_memory();
    lookup::shared().clear_memory();
    loader::clear_memory();
}

/// Starts the work on the shared queue and hands back the answer, for callers that must not
/// block the UI.
pub fn clear_in_background(ctx: &egui::Context, done: impl FnOnce(ClearOutcome) + Send + 'static) {
    let ctx = ctx.clone();
    work_queue::submit(move || done(clear(&ctx)));
}

/// `stats`, off the UI thread.
pub fn stats_in_background(done: impl FnOnce(CacheStats) + Send + 'static) {
    work_queue::submit(move || done(stats()));
}
