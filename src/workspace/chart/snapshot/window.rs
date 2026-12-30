//! Local, viewport-only clipboard capture. Never read the desktop or offer this image for upload.
//! Defer one frame so the popup is gone. A tab change must not capture the next tab instead.

use super::*;

pub(super) struct WindowCopy {
    viewport: egui::ViewportId,
    area: Area,
    crop: Option<Crop>,
    frame: u64,
    started: Instant,
    reply: Option<Receiver<Arc<egui::ColorImage>>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Area {
    Window,
    WithoutSidebar,
    Sidebar,
}

/// Capture boundaries are measured again on the clean frame, after all docked panels have drawn.
/// Round toward the inside of the requested side. A divider must never leak a private column.
#[derive(Clone, Copy)]
struct Crop {
    viewport: egui::Rect,
    sidebar: Option<egui::Rect>,
    scale: f32,
}

impl Crop {
    fn apply(self, area: Area, image: Arc<egui::ColorImage>) -> Option<egui::ColorImage> {
        let [w, h] = image.size;
        if !valid_pixels(w, h) {
            return None;
        }
        let expected = self.viewport.size() * self.scale;
        if (expected.x - w as f32).abs() > 1.0 || (expected.y - h as f32).abs() > 1.0 {
            return None;
        }
        if area == Area::Window || (area == Area::WithoutSidebar && self.sidebar.is_none()) {
            return Some(Arc::unwrap_or_clone(image));
        }
        let side = self.sidebar?.intersect(self.viewport);
        let start = (side.min - self.viewport.min) * self.scale;
        let end = (side.max - self.viewport.min) * self.scale;
        let (origin, size) = if area == Area::Sidebar {
            let x = start.x.ceil() as usize;
            let y = start.y.ceil() as usize;
            (
                [x, y],
                [
                    (end.x.floor() as usize).min(w).checked_sub(x)?,
                    (end.y.floor() as usize).min(h).checked_sub(y)?,
                ],
            )
        } else {
            ([0, 0], [(start.x.floor() as usize).min(w), h])
        };
        valid_pixels(size[0], size[1]).then(|| image.region_by_pixels(origin, size))
    }
}

fn valid_pixels(width: usize, height: usize) -> bool {
    width != 0
        && height != 0
        && width <= snapshot::MAX_SIDE_PX as usize
        && height <= snapshot::MAX_SIDE_PX as usize
        && width * height <= snapshot::MAX_PIXELS as usize
}

impl ChartWorkspace {
    pub(in crate::workspace) fn remember_sidebar(&mut self, before: egui::Rect, after: egui::Rect) {
        // Right panels can stack. The outer edge of the grid, not a stored watchlist width,
        // separates all of them from the charts, including resized or collapsed sections.
        let side = egui::Rect::from_min_max(egui::pos2(after.right(), before.top()), before.max);
        self.snapshot.sidebar = side.is_positive().then_some(side);
    }

    pub(in crate::workspace) fn include_snapshot_sidebar(&self) -> bool {
        self.snapshots
            .as_ref()
            .is_some_and(|host| host.include_sidebar())
    }

    pub(in crate::workspace) fn set_snapshot_sidebar(&mut self, include: bool) {
        if let Some(host) = &self.snapshots
            && let Err(error) = host.update(None, |prefs| prefs.include_sidebar = include)
        {
            self.say(error, true);
        }
    }

    pub(in crate::workspace) fn copy_window(&mut self, ctx: &Context, sidebar_only: bool) {
        if self.snapshot_busy() {
            self.say(tr!("A snapshot is already being made."), true);
            return;
        }
        self.context.notice = None;
        self.snapshot.window = Some(WindowCopy {
            viewport: ctx.viewport_id(),
            area: if sidebar_only {
                Area::Sidebar
            } else if self.include_snapshot_sidebar() {
                Area::Window
            } else {
                Area::WithoutSidebar
            },
            crop: None,
            frame: ctx.cumulative_frame_nr(),
            started: Instant::now(),
            reply: None,
        });
        ctx.request_repaint();
    }

    /// Unlike a chart export, a viewport already contains every open panel. Respect the
    /// trading privacy switch even if a position appeared after opening the camera menu.
    fn window_has_trading_data(&self, area: Area) -> bool {
        if area == Area::Sidebar {
            return self.trade.is_sheet_open();
        }
        self.trade.is_panel_open()
            || (area == Area::Window && self.trade.is_sheet_open())
            || self.charts.iter().any(|chart| {
                let card = &chart.chart;
                !chart.is_market()
                    || (card.live.show_lines && !card.live.lines.is_empty())
                    || (card.paper.show_markers
                        && (!card.paper.orders.is_empty() || !card.paper.positions.is_empty()))
            })
    }

    pub(super) fn poll_window_copy(&mut self, ctx: &Context) {
        let Some(mut copy) = self.snapshot.window.take() else {
            return;
        };
        let frame = ctx.cumulative_frame_nr();
        let failed = tr!("Could not copy this window. Try again with the chart tab active.");
        if ctx.viewport_id() != copy.viewport
            || frame > copy.frame.saturating_add(1)
            || copy.started.elapsed() > Duration::from_secs(5)
            || !ctx.input(|i| i.focused)
        {
            self.say(failed, true);
            return;
        }
        if let Some(reply) = &copy.reply {
            match reply.try_recv() {
                Ok(image) => {
                    if let Some(cropped) = copy.crop.and_then(|crop| crop.apply(copy.area, image)) {
                        ctx.copy_image(cropped);
                        self.say(
                            if copy.area == Area::Sidebar {
                                tr!("Sidebar copied")
                            } else {
                                tr!("Window copied")
                            },
                            false,
                        );
                    } else {
                        self.say(failed, true);
                    }
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.say(failed, true);
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        } else if frame > copy.frame {
            if self.sheet_over_charts()
                || self.covered_for_keys(ctx)
                || self.symbol_picker.is_open()
                || self.indicator_picker.is_open()
            {
                self.say(failed, true);
                return;
            }
            if copy.area == Area::Sidebar && self.snapshot.sidebar.is_none() {
                self.say(tr!("Open a sidebar first."), true);
                return;
            }
            if !self.snapshot_prefs().options().include_trading
                && self.window_has_trading_data(copy.area)
            {
                self.say(tr!("Trading details are hidden in snapshots. Copy the charts or change your snapshot settings."), true);
                return;
            }
            let pixels = ctx.viewport_rect().size() * ctx.pixels_per_point();
            if !valid_pixels(pixels.x.round() as usize, pixels.y.round() as usize) {
                self.say(
                    tr!("The window is too large to copy. Make it smaller and try again."),
                    true,
                );
                return;
            }
            copy.crop = Some(Crop {
                viewport: ctx.viewport_rect(),
                sidebar: self.snapshot.sidebar,
                scale: ctx.pixels_per_point(),
            });
            let (send, receive) = mpsc::channel();
            let repaint = ctx.clone();
            let viewport = copy.viewport;
            ctx.request_screenshot(move |image| {
                if send.send(image).is_ok() {
                    crate::host::repaint_live(&repaint, viewport);
                }
            });
            copy.reply = Some(receive);
        }
        copy.frame = frame;
        self.snapshot.window = Some(copy);
        // egui collects the answer on a later pass, including for an otherwise idle window.
        ctx.request_repaint_after(Duration::from_millis(32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::test_support::empty_workspace;
    use egui::{Color32, ColorImage, Rect, pos2, vec2};

    #[test]
    fn a_fractional_divider_never_leaks_the_other_sides_pixels() {
        let mut image = ColorImage::new([10, 6], vec![Color32::BLACK; 60]);
        for y in 0..6 {
            for x in 0..10 {
                image[(x, y)] = if x < 5 {
                    Color32::GREEN
                } else if x == 5 {
                    Color32::RED
                } else {
                    Color32::YELLOW
                };
            }
        }
        let image = Arc::new(image);
        let crop = Crop {
            viewport: Rect::from_min_size(pos2(11.0, 3.0), vec2(5.0, 3.0)),
            sidebar: Some(Rect::from_min_max(pos2(13.75, 4.0), pos2(16.0, 6.0))),
            scale: 2.0,
        };
        let body = crop.apply(Area::WithoutSidebar, image.clone()).unwrap();
        assert_eq!(body.size, [5, 6]);
        assert!(body.pixels.iter().all(|c| *c == Color32::GREEN));
        let side = crop.apply(Area::Sidebar, image.clone()).unwrap();
        assert_eq!(side.size, [4, 4]);
        assert!(side.pixels.iter().all(|c| *c == Color32::YELLOW));
        assert_eq!(crop.apply(Area::Window, image.clone()).unwrap(), *image);
        let closed = Crop {
            sidebar: None,
            ..crop
        };
        assert!(closed.apply(Area::Sidebar, image.clone()).is_none());
        assert_eq!(
            closed.apply(Area::WithoutSidebar, image.clone()).unwrap(),
            *image
        );
        let resized = Crop { scale: 1.0, ..crop };
        assert!(resized.apply(Area::Sidebar, image).is_none());
    }

    #[test]
    fn a_reassigned_snapshot_key_follows_the_saved_sidebar_choice_across_restarts() {
        use crate::host::snapshot::SnapshotHost;
        use crate::ui::shortcut::{custom, is_mac};
        use crate::workspace::chart::snapshot::select_tests::Rig;
        use egui::{Event, Key, Modifiers};

        let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT"]);
        let db = Arc::new(std::sync::Mutex::new(
            crate::store::Store::open_in_memory().unwrap(),
        ));
        let desk = &mut rig.workspace;
        desk.snapshots = Some(SnapshotHost::load(db.clone()));
        assert!(!desk.include_snapshot_sidebar());
        let mods = Modifiers::COMMAND
            | Modifiers::SHIFT
            | if is_mac() {
                Modifiers::MAC_CMD
            } else {
                Modifiers::CTRL
            };
        let row = |id: &str| {
            custom::entries()
                .into_iter()
                .find(|e| e.id() == id)
                .unwrap()
        };
        let old = custom::current();
        let change = row("COPY_WINDOW").record(Key::S, mods).unwrap();
        assert_eq!(change.conflict.unwrap().id(), "SNAPSHOT_COPY_IMAGE");
        assert!(custom::install(change.bindings));
        assert!(custom::install(
            row("COPY_SIDEBAR")
                .record(Key::F8, Modifiers::NONE)
                .unwrap()
                .bindings
        ));
        let press = |desk: &mut ChartWorkspace, key, modifiers| {
            let _ = rig.ctx.run_ui(
                egui::RawInput {
                    events: [true, false]
                        .map(|pressed| Event::Key {
                            key,
                            physical_key: Some(key),
                            pressed,
                            repeat: false,
                            modifiers,
                        })
                        .to_vec(),
                    focused: true,
                    ..Default::default()
                },
                |ui| desk.handle_keyboard(ui),
            );
            desk.snapshot
                .window
                .take()
                .expect("one window capture")
                .area
        };
        for (include, area) in [
            (false, Area::WithoutSidebar),
            (true, Area::Window),
            (false, Area::WithoutSidebar),
        ] {
            desk.set_snapshot_sidebar(include);
            desk.snapshots = Some(SnapshotHost::load(db.clone()));
            assert_eq!(press(desk, Key::S, mods), area);
            assert_eq!(press(desk, Key::F8, Modifiers::NONE), Area::Sidebar);
            assert!(!desk.snapshot_busy(), "the old action did not fire too");
        }
        assert!(custom::install(old));
    }

    #[test]
    fn copies_use_the_clean_frame_and_a_tab_change_cancels_the_request() {
        let mut desk = empty_workspace(1);
        let ctx = Context::default();
        let bounds = Rect::from_min_size(egui::Pos2::ZERO, vec2(320.0, 200.0));
        let frame = |desk: &mut ChartWorkspace, start: Option<bool>, visible: bool| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(bounds),
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    if !visible {
                        return;
                    }
                    let before = ui.available_rect_before_wrap();
                    egui::Panel::right("stock sidebar")
                        .exact_size(100.0)
                        .show(ui, |_| {});
                    let after = ui.available_rect_before_wrap();
                    desk.remember_sidebar(before, after);
                    assert!(desk.snapshot.sidebar.is_some());
                    if let Some(only) = start {
                        desk.copy_window(&ctx, only);
                    }
                    desk.poll_snapshot(&ctx);
                },
            );
            output.textures_delta.clear();
            output
        };
        let take = |output: egui::FullOutput| {
            output
                .viewport_output
                .values()
                .flat_map(|v| &v.commands)
                .find_map(|command| {
                    if let egui::ViewportCommand::Screenshot(callback) = command {
                        Some(callback.clone())
                    } else {
                        None
                    }
                })
        };
        frame(&mut desk, None, true);
        for (only, width) in [(false, 220), (true, 100)] {
            assert!(take(frame(&mut desk, Some(only), true)).is_none());
            assert!(desk.snapshot_busy());
            let request = take(frame(&mut desk, None, true)).expect("after the menu closes");
            request.complete(Arc::new(ColorImage::filled([320, 200], Color32::WHITE)));
            let out = frame(&mut desk, None, true);
            assert!(out.platform_output.commands.iter().any(|command| {
                matches!(command, egui::OutputCommand::CopyImage(img) if img.width().abs_diff(width) <= 1)
            }));
            assert!(!desk.snapshot_busy());
        }
        frame(&mut desk, Some(false), true);
        frame(&mut desk, None, false);
        assert!(take(frame(&mut desk, None, true)).is_none());
        assert!(!desk.snapshot_busy());
    }
}
