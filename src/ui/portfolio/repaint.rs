//! A tab can change windows while a worker is running. Always request
//! the frame in whichever window most recently displayed its result.
use eframe::egui::{Context, ViewportId};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub(super) struct Destination(Arc<Mutex<ViewportId>>);

impl Destination {
    pub fn follow(&self, window: ViewportId) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = window;
    }

    pub fn repaint(&self, ctx: &Context) {
        // Release this lock before egui takes its own lock.
        let current = *self.0.lock().unwrap_or_else(|e| e.into_inner());
        ctx.request_repaint_of(current);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_late_answer_follows_a_tab_to_its_new_window() {
        let ctx = Context::default();
        let (send, receive) = std::sync::mpsc::channel();
        ctx.set_repaint_observer(move |request| send.send(request.viewport_id).unwrap());
        let page = Destination::default();
        let worker = page.clone();
        let detached = ViewportId::from_hash_of("detached");
        page.follow(detached);
        worker.repaint(&ctx);
        assert_eq!(receive.try_recv(), Ok(detached));
        page.follow(ViewportId::ROOT);
        worker.repaint(&ctx);
        assert_eq!(receive.try_recv(), Ok(ViewportId::ROOT));
    }
}
