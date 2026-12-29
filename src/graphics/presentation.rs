//! Evidence that frames reach the screen, which is what tells a graphics start from a blank window.
//!
//! Building the UI proves nothing: egui-wgpu skips a frame when the surface cannot be acquired
//! (lost, outdated, occluded) and eframe keeps running the UI regardless. Two things do prove it,
//! both of a **probe** each window paints until the renderer is confirmed:
//!
//! - an **echo**: a few bytes copied on the GPU by the commands of a frame, and read back. A frame
//!   whose surface was not acquired is never submitted, so its echo comes back empty; one of a lost
//!   device comes back as an error. The right bytes mean the GPU ran the frame. A finished
//!   submission alone would not (`on_submitted_work_done` also fires for a device that was
//!   removed), and a screenshot, which shows the same, needs memory for a whole window's pixels.
//! - its **paint** runs inside the render pass. Frames painted continuously for `HEALTHY_AFTER`, and
//!   still painting, mean the renderer works where nothing can be read back (virtual GPUs).
//!
//! While egui takes a screenshot it renders without a surface, and a probe in such a frame proves
//! less. Nothing asks for one by itself: it takes a click in a window that shows something.
//!
//! `observe` reports each milestone once; what a milestone is worth is for the caller to decide.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui;
use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, ScreenDescriptor};
use eframe::wgpu;
use local_charts_market_core::lock::lock;

/// How long frames must keep reaching the surface before the renderer counts as working.
const HEALTHY_AFTER: Duration = Duration::from_secs(10);
/// The latest painted frame must be this recent: frames that stopped are no evidence of now.
const FRESH: Duration = Duration::from_secs(2);
/// While nothing is confirmed, a window asks to be drawn again this often, so frames keep coming.
const REPAINT_EVERY: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Milestone {
    /// A window built its UI for the first time.
    Drawn,
    /// The echo of a frame came back: the frame was submitted and the GPU ran it.
    Presented,
    /// Enough evidence that the renderer works.
    Healthy,
}

/// What one pass of a window shows.
struct Pass {
    /// Time since the process started.
    now: Duration,
    /// The echo of a painted frame has come back.
    answered: bool,
    /// When the first and the latest painted frame happened.
    painted: Option<(Duration, Duration)>,
}

/// Which milestones were reached. Pure: `observe` feeds it what the window shows.
struct Tracker {
    drawn: bool,
    presented: bool,
    healthy: bool,
}

impl Tracker {
    const fn new() -> Self {
        Self {
            drawn: false,
            presented: false,
            healthy: false,
        }
    }

    /// Nothing more to learn: later passes add no probe and ask for no repaint.
    fn finished(&self) -> bool {
        self.healthy
    }

    fn on_pass(&mut self, pass: &Pass) -> Vec<Milestone> {
        let mut reached = Vec::new();
        if !self.drawn {
            self.drawn = true;
            reached.push(Milestone::Drawn);
        }
        if pass.answered && !self.presented {
            self.presented = true;
            reached.push(Milestone::Presented);
        }
        let painted_long_enough = pass.painted.is_some_and(|(first, last)| {
            last.saturating_sub(first) >= HEALTHY_AFTER && pass.now.saturating_sub(last) <= FRESH
        });
        if !self.healthy && (self.presented || painted_long_enough) {
            self.healthy = true;
            reached.push(Milestone::Healthy);
        }
        reached
    }
}

/// When frames were painted, written from the render pass (no lock there) and read by `observe`.
struct Paints {
    /// Milliseconds since the process started, plus one; zero means none yet.
    first: AtomicU64,
    last: AtomicU64,
}

impl Paints {
    const fn new() -> Self {
        Self {
            first: AtomicU64::new(0),
            last: AtomicU64::new(0),
        }
    }

    fn record(&self, now: Duration) {
        let stamp = now.as_millis() as u64 + 1;
        let _ = self
            .first
            .compare_exchange(0, stamp, Ordering::Relaxed, Ordering::Relaxed);
        self.last.store(stamp, Ordering::Relaxed);
    }

    fn snapshot(&self) -> Option<(Duration, Duration)> {
        let first = self.first.load(Ordering::Relaxed);
        let last = self.last.load(Ordering::Relaxed);
        (first != 0).then(|| {
            (
                Duration::from_millis(first - 1),
                Duration::from_millis(last.saturating_sub(1)),
            )
        })
    }
}

static PAINTS: Paints = Paints::new();
static ECHO: Mutex<Echo> = Mutex::new(Echo::Unsent);

fn since_start() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// What an echo carries: a value memory nobody wrote does not hold.
const WORDS: [u8; 256] = [0xA5; 256];

/// The size of the buffer an echo comes back in. Only its first bytes are used. Larger than the
/// blocks wgpu sets aside for read-backs (64 MB), it has memory of its own that goes with it; a small
/// one would set a whole block aside, which the allocator keeps for as long as the app runs.
const RETURN_SIZE: u64 = (64 << 20) + WORDS.len() as u64;

/// What became of the echo.
enum Reply {
    Waiting,
    Arrived,
    Failed,
}

/// The echo, step by step, one step a frame.
enum Echo {
    Unsent,
    /// The copy is among a frame's commands. It is asked for on the next frame, when these are
    /// submitted, if they ever are.
    Sent(wgpu::Buffer),
    Asked(wgpu::Buffer, Arc<Mutex<Reply>>),
    /// The GPU ran a frame.
    Heard,
    /// The GPU gives nothing back: the paints have to do.
    Silent,
}

impl Echo {
    fn step(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        *self = match std::mem::replace(self, Self::Silent) {
            Self::Unsent => Self::Sent(send(device, encoder)),
            Self::Sent(buffer) => {
                let reply = Arc::new(Mutex::new(Reply::Waiting));
                let answer = Arc::clone(&reply);
                buffer.map_async(wgpu::MapMode::Read, ..WORDS.len() as u64, move |mapped| {
                    *lock(&answer) = match mapped {
                        Ok(()) => Reply::Arrived,
                        Err(_) => Reply::Failed,
                    };
                });
                Self::Asked(buffer, reply)
            }
            Self::Asked(buffer, reply) => {
                let step = match *lock(&reply) {
                    Reply::Waiting => None,
                    Reply::Failed => Some(Self::Silent),
                    Reply::Arrived => Some(match buffer.get_mapped_range(..WORDS.len() as u64) {
                        Ok(words) if words[..] == WORDS => Self::Heard,
                        // The frame was dropped before it was submitted: the next one may not be.
                        Ok(_) => Self::Unsent,
                        Err(_) => Self::Silent,
                    }),
                };
                step.unwrap_or(Self::Asked(buffer, reply))
            }
            settled => settled,
        };
    }

    /// Whatever came of it, nothing asks any more: a buffer still waiting for its answer goes.
    fn drop_unanswered(&mut self) {
        if self.is_under_way() {
            *self = Self::Silent;
        }
    }

    /// Whether another frame brings it further.
    fn is_under_way(&self) -> bool {
        !matches!(self, Self::Heard | Self::Silent)
    }
}

/// Adds a copy of `WORDS` to the commands of a frame and returns where it goes.
fn send(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) -> wgpu::Buffer {
    let buffer = |size, usage, mapped_at_creation| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("graphics echo"),
            size,
            usage,
            mapped_at_creation,
        })
    };
    let from = buffer(WORDS.len() as u64, wgpu::BufferUsages::COPY_SRC, true);
    if let Ok(mut words) = from.get_mapped_range_mut(..) {
        words.copy_from_slice(&WORDS);
    }
    from.unmap();
    let to = buffer(
        RETURN_SIZE,
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        false,
    );
    encoder.copy_buffer_to_buffer(&from, 0, &to, 0, WORDS.len() as u64);
    to
}

/// Draws nothing; its `paint` running means a frame reached an acquired surface.
struct Probe;

impl CallbackTrait for Probe {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        _resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        lock(&ECHO).step(device, encoder);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        _render_pass: &mut wgpu::RenderPass<'static>,
        _resources: &CallbackResources,
    ) {
        PAINTS.record(since_start());
    }
}

static TRACKER: Mutex<Tracker> = Mutex::new(Tracker::new());

/// Whether no window has built its UI though the app has been up for a while.
pub fn unseen_for_long() -> bool {
    since_start() >= HEALTHY_AFTER && !lock(&TRACKER).drawn
}

/// Called by every window while it builds its UI. Until the renderer is confirmed, each adds the
/// probe and keeps itself drawing: they share the renderer, so any of them can confirm it, whichever
/// closes or is minimized first. `reached` is called for each milestone, once.
pub fn observe(ctx: &egui::Context, mut reached: impl FnMut(Milestone)) {
    let (milestones, finished) = {
        let mut tracker = lock(&TRACKER);
        if tracker.finished() {
            return;
        }
        let painted = PAINTS.snapshot();
        let milestones = tracker.on_pass(&Pass {
            now: since_start(),
            answered: painted.is_some() && matches!(*lock(&ECHO), Echo::Heard),
            painted,
        });
        (milestones, tracker.finished())
    };
    if finished {
        lock(&ECHO).drop_unanswered();
    } else {
        add_probe(ctx);
        if lock(&ECHO).is_under_way() && since_start() < HEALTHY_AFTER {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(REPAINT_EVERY);
        }
    }
    for milestone in milestones {
        reached(milestone);
    }
}

fn add_probe(ctx: &egui::Context) {
    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::unique("graphics-probe"));
    // A few points, inside the window: a callback with no area is not painted.
    let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(4.0, 4.0));
    ctx.layer_painter(layer)
        .add(egui_wgpu::Callback::new_paint_callback(area, Probe));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn pass(now: u64, answered: bool, painted: Option<(u64, u64)>) -> Pass {
        Pass {
            now: secs(now),
            answered,
            painted: painted.map(|(first, last)| (secs(first), secs(last))),
        }
    }

    #[test]
    fn the_first_pass_is_the_first_window_drawn() {
        let mut tracker = Tracker::new();
        assert_eq!(tracker.on_pass(&pass(1, false, None)), [Milestone::Drawn]);
        assert!(tracker.on_pass(&pass(2, false, None)).is_empty());
    }

    #[test]
    fn ui_passes_without_painted_frames_never_make_the_renderer_healthy() {
        let mut tracker = Tracker::new();
        for now in 1..120 {
            tracker.on_pass(&pass(now, false, None));
        }
        assert!(!tracker.finished());
    }

    #[test]
    fn frames_painted_for_long_enough_and_still_painting_are_healthy() {
        let mut tracker = Tracker::new();
        tracker.on_pass(&pass(1, false, Some((1, 1))));
        assert!(tracker.on_pass(&pass(9, false, Some((1, 9)))).is_empty());
        assert_eq!(
            tracker.on_pass(&pass(11, false, Some((1, 11)))),
            [Milestone::Healthy]
        );
        assert!(tracker.finished());
    }

    #[test]
    fn frames_that_stopped_are_no_evidence_of_now() {
        let mut tracker = Tracker::new();
        tracker.on_pass(&pass(1, false, Some((1, 1))));
        // Painted from 1 s to 12 s, then nothing for 5 s while the UI kept running.
        assert!(tracker.on_pass(&pass(17, false, Some((1, 12)))).is_empty());
        assert!(!tracker.finished());
    }

    #[test]
    fn the_echo_is_presented_and_healthy_at_once() {
        let mut tracker = Tracker::new();
        assert_eq!(
            tracker.on_pass(&pass(1, true, None)),
            [Milestone::Drawn, Milestone::Presented, Milestone::Healthy]
        );
        assert!(tracker.finished());
    }

    #[test]
    fn each_milestone_is_reached_once() {
        let mut tracker = Tracker::new();
        tracker.on_pass(&pass(1, false, None));
        assert_eq!(
            tracker.on_pass(&pass(2, true, None)),
            [Milestone::Presented, Milestone::Healthy]
        );
        assert!(tracker.on_pass(&pass(3, true, Some((1, 3)))).is_empty());
    }

    /// What a future of wgpu's gives: outside a browser they are ready at once.
    fn now<T>(future: impl Future<Output = T>) -> T {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match std::pin::pin!(future).poll(&mut context) {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("not ready at once"),
        }
    }

    /// A device of the first adapter there is, software ones included; none where there is no
    /// graphics at all.
    fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::default();
        let adapter = now(instance.request_adapter(&Default::default())).ok()?;
        now(adapter.request_device(&Default::default())).ok()
    }

    /// Steps `echo` through a frame, whose commands are submitted or dropped.
    fn frame(echo: &mut Echo, device: &wgpu::Device, queue: &wgpu::Queue, submitted: bool) {
        let mut encoder = device.create_command_encoder(&Default::default());
        echo.step(device, &mut encoder);
        if submitted {
            queue.submit([encoder.finish()]);
        }
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    }

    #[test]
    fn a_frame_the_gpu_ran_is_heard() {
        let Some((device, queue)) = device() else {
            return;
        };
        let mut echo = Echo::Unsent;
        for _ in 0..3 {
            assert!(echo.is_under_way());
            frame(&mut echo, &device, &queue, true);
        }
        assert!(matches!(echo, Echo::Heard));
    }

    #[test]
    fn a_frame_never_submitted_is_not_heard_and_the_next_one_is_tried() {
        let Some((device, queue)) = device() else {
            return;
        };
        let mut echo = Echo::Unsent;
        for _ in 0..4 {
            for _ in 0..3 {
                frame(&mut echo, &device, &queue, false);
            }
            assert!(matches!(echo, Echo::Unsent));
        }
        for _ in 0..3 {
            frame(&mut echo, &device, &queue, true);
        }
        assert!(matches!(echo, Echo::Heard));
    }

    #[test]
    fn a_frame_of_a_lost_device_is_not_heard() {
        let Some((device, queue)) = device() else {
            return;
        };
        device.on_uncaptured_error(Arc::new(|_| {}));
        let mut echo = Echo::Unsent;
        frame(&mut echo, &device, &queue, true);
        device.destroy();
        for _ in 0..3 {
            let mut encoder = device.create_command_encoder(&Default::default());
            echo.step(&device, &mut encoder);
            let _ = device.poll(wgpu::PollType::Poll);
        }
        assert!(matches!(echo, Echo::Silent));
    }

    /// A virtual GPU may never answer; once the paints have confirmed it nobody asks again.
    #[test]
    fn an_echo_that_never_answers_lets_its_buffer_go() {
        let Some((device, queue)) = device() else {
            return;
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let buffer = send(&device, &mut encoder);
        queue.submit([encoder.finish()]);
        let reply = Arc::new(Mutex::new(Reply::Waiting));
        let mut echo = Echo::Asked(buffer, reply);
        for _ in 0..3 {
            frame(&mut echo, &device, &queue, true);
            assert!(matches!(echo, Echo::Asked(..)));
        }
        echo.drop_unanswered();
        assert!(matches!(echo, Echo::Silent));
        let mut heard = Echo::Heard;
        heard.drop_unanswered();
        assert!(matches!(heard, Echo::Heard));
    }

    #[test]
    fn paints_remember_the_first_and_the_latest_frame() {
        let paints = Paints::new();
        assert_eq!(paints.snapshot(), None);
        paints.record(Duration::from_millis(0));
        paints.record(Duration::from_millis(4_000));
        paints.record(Duration::from_millis(9_500));
        assert_eq!(
            paints.snapshot(),
            Some((Duration::from_millis(0), Duration::from_millis(9_500)))
        );
    }
}
