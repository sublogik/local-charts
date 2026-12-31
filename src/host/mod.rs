pub mod account;
pub mod alert;
pub mod app_theme;
pub mod benchmarks;
pub mod broker;
pub mod calendar;
pub mod custom;
pub mod depth;
pub mod doji;
pub mod editor_theme;
pub mod fundamentals;
pub mod language;
pub mod lease_map;
pub mod link;
pub mod liquidation;
pub mod mcp;
pub mod memo;
pub mod news;
pub mod options;
pub mod paper;
pub mod pine;
pub mod portfolio;
pub mod settings;
pub mod setup;
pub(crate) mod sidebar;
pub mod snapshot;
pub mod sync;
pub mod tab;
pub mod taker_flow;
pub mod trading;
pub mod tradingview;
pub mod update;

use crate::service::notify::Notify;
use eframe::egui;
use local_charts_market_core::lock::lock;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, RwLock};

type LiveViewports = Arc<RwLock<Option<HashSet<egui::ViewportId>>>>;

fn live_viewports_id() -> egui::Id {
    egui::Id::unique("host.live_viewports")
}

fn get_live_viewports(ctx: &egui::Context) -> Option<LiveViewports> {
    ctx.data(|data| data.get_temp::<LiveViewports>(live_viewports_id()))
}

fn live_viewports_of(ctx: &egui::Context) -> LiveViewports {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_insert_with(live_viewports_id(), || Arc::new(RwLock::new(None)))
            .clone()
    })
}

/// Records the currently open viewports on `ctx` so background wakes never resurrect a closed one.
pub(crate) fn publish_live_viewports(ctx: &egui::Context, viewports: HashSet<egui::ViewportId>) {
    let slot = live_viewports_of(ctx);
    if slot
        .read()
        .ok()
        .is_some_and(|live| live.as_ref() == Some(&viewports))
    {
        return;
    }
    if let Ok(mut live) = slot.write() {
        *live = Some(viewports);
    }
}

fn target_viewport(
    live: Option<&HashSet<egui::ViewportId>>,
    viewport: egui::ViewportId,
) -> egui::ViewportId {
    if live.is_some_and(|set| !set.contains(&viewport)) {
        egui::ViewportId::ROOT
    } else {
        viewport
    }
}

/// Requests a repaint of `viewport` when it is still live (or before the app publishes its live
/// set on `ctx`), falling back to `ViewportId::ROOT` so closed viewports are never resurrected.
pub(crate) fn repaint_live(ctx: &egui::Context, viewport: egui::ViewportId) {
    let target = get_live_viewports(ctx)
        .and_then(|slot| {
            slot.read()
                .ok()
                .map(|live| target_viewport(live.as_ref(), viewport))
        })
        .unwrap_or(viewport);
    ctx.request_repaint_of(target);
}

/// Viewports waiting on a shared feed; drained on wake and routed through [`repaint_live`].
#[derive(Clone, Default)]
pub(crate) struct Watchers(Arc<Mutex<HashSet<egui::ViewportId>>>);

impl Watchers {
    pub(crate) fn add(&self, ctx: &egui::Context) {
        lock(&self.0).insert(ctx.viewport_id());
    }

    pub(crate) fn notify(&self, ctx: &egui::Context) -> Notify {
        let ctx = ctx.clone();
        let viewports = Arc::clone(&self.0);
        Notify::new(move || {
            let targets: Vec<_> = lock(&viewports).drain().collect();
            for viewport in targets {
                repaint_live(&ctx, viewport);
            }
        })
    }
}

/// What a feed or a job calls when it has something to show: asks `ctx` for another frame.
impl From<&egui::Context> for Notify {
    fn from(ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        let viewport = ctx.viewport_id();
        Notify::new(move || repaint_live(&ctx, viewport))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_notify_built_from_a_context_asks_it_for_a_frame_from_a_job_thread() {
        let ctx = egui::Context::default();
        let child = egui::ViewportId::from_hash_of("child tab");
        let repaints = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(std::sync::Mutex::new(None));
        let counter = Arc::clone(&repaints);
        let seen_out = Arc::clone(&seen);
        ctx.set_request_repaint_callback(move |info| {
            *seen_out.lock().unwrap() = Some(info.viewport_id);
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let notify = std::cell::RefCell::new(None);
        let frame = || {
            let mut raw = egui::RawInput::default();
            raw.viewport_id = child;
            raw.viewports.insert(child, egui::ViewportInfo::default());
            let mut out = ctx.run_ui(raw, |ui| {
                *notify.borrow_mut() = Some(Notify::from(ui.ctx()));
            });
            out.textures_delta.clear();
            out.viewport_output
                .get(&child)
                .map(|o| o.repaint_delay)
                .unwrap_or(std::time::Duration::MAX)
        };
        // Settle the new viewport so its creation repaint does not coalesce with Notify's call.
        for _ in 0..6 {
            if frame() > std::time::Duration::from_secs(1) {
                break;
            }
        }
        let notify = notify.into_inner().unwrap();
        let before = repaints.load(Ordering::SeqCst);
        *seen.lock().unwrap() = None;
        std::thread::spawn(move || notify.notify())
            .join()
            .expect("the job ends");
        assert_eq!(repaints.load(Ordering::SeqCst), before + 1);
        assert_eq!(*seen.lock().unwrap(), Some(child));
    }

    #[test]
    fn closed_viewports_fall_back_to_root_instead_of_resurrecting() {
        let root = egui::ViewportId::ROOT;
        let a = egui::ViewportId::from_hash_of("closed A");
        let b = egui::ViewportId::from_hash_of("live B");
        let live: HashSet<_> = [root, b].into_iter().collect();
        assert_eq!(target_viewport(None, a), a);
        assert_eq!(target_viewport(Some(&live), b), b);
        assert_eq!(target_viewport(Some(&live), a), root);
    }

    #[test]
    fn watchers_fan_out_and_drain_all_requesting_viewports() {
        let ctx = egui::Context::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let out = Arc::clone(&seen);
        ctx.set_request_repaint_callback(move |info| {
            lock(&out).push(info.viewport_id);
        });
        let watchers = Watchers::default();
        let a = egui::ViewportId::from_hash_of("panel A");
        let b = egui::ViewportId::from_hash_of("panel B");
        for id in [a, b] {
            for _ in 0..6 {
                let mut raw = egui::RawInput::default();
                raw.viewport_id = id;
                raw.viewports.insert(id, egui::ViewportInfo::default());
                let mut output = ctx.run_ui(raw, |ui| watchers.add(ui.ctx()));
                output.textures_delta.clear();
                let delay = output
                    .viewport_output
                    .get(&id)
                    .map(|o| o.repaint_delay)
                    .unwrap_or(std::time::Duration::MAX);
                if delay > std::time::Duration::from_secs(1) {
                    break;
                }
            }
        }
        lock(&seen).clear();
        watchers.notify(&ctx).notify();
        let woke = lock(&seen).clone();
        assert!(woke.contains(&a) && woke.contains(&b), "{woke:?}");
        lock(&seen).clear();
        watchers.notify(&ctx).notify();
        assert!(
            lock(&seen).is_empty(),
            "drained watchers should not fire twice"
        );
    }
}
