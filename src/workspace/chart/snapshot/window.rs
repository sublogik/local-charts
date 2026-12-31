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
    GridWithSidebar,
}

/// Capture boundaries are measured again on the clean frame, after all docked panels have drawn.
/// Round toward the inside of the requested side. A divider must never leak a private column.
#[derive(Clone, Copy)]
struct Crop {
    viewport: egui::Rect,
    grid: Option<egui::Rect>,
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
        if area == Area::GridWithSidebar {
            let grid = self
                .grid
                .map(|r| r.intersect(self.viewport))
                .filter(egui::Rect::is_positive);
            let side = self
                .sidebar
                .map(|r| r.intersect(self.viewport))
                .filter(egui::Rect::is_positive);
            let target = match (grid, side) {
                (Some(g), Some(s)) => g.union(s),
                (Some(g), None) => g,
                (None, Some(s)) => s,
                (None, None) => return None,
            };
            let start = (target.min - self.viewport.min) * self.scale;
            let end = (target.max - self.viewport.min) * self.scale;
            let x = start.x.ceil() as usize;
            let y = start.y.ceil() as usize;
            let size = [
                (end.x.floor() as usize).min(w).checked_sub(x)?,
                (end.y.floor() as usize).min(h).checked_sub(y)?,
            ];
            return valid_pixels(size[0], size[1]).then(|| image.region_by_pixels([x, y], size));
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
    pub(in crate::workspace) fn remember_grid(&mut self, rect: egui::Rect) {
        self.snapshot.grid = rect.is_positive().then_some(rect);
    }

    pub(in crate::workspace) fn remember_sidebar(
        &mut self,
        before: egui::Rect,
        after: egui::Rect,
        overlay: Option<egui::Rect>,
    ) {
        // Right panels can stack docked or float as an unpinned overlay (e.g. Economic Calendar).
        // The union of both keeps `Copy sidebar only` and `Copy window` (Include sidebar OFF)
        // accurate regardless of whether a panel is pinned or floating over the chart.
        let docked = egui::Rect::from_min_max(egui::pos2(after.right(), before.top()), before.max);
        let docked = docked.is_positive().then_some(docked);
        let overlay = overlay
            .map(|rect| rect.intersect(before))
            .filter(egui::Rect::is_positive);
        self.snapshot.sidebar = match (docked, overlay) {
            (Some(d), Some(o)) => Some(d.union(o)),
            (Some(d), None) => Some(d),
            (None, Some(o)) => Some(o),
            (None, None) => None,
        };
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
        let area = if sidebar_only {
            Area::Sidebar
        } else if self.include_snapshot_sidebar() {
            Area::Window
        } else {
            Area::WithoutSidebar
        };
        self.start_viewport_copy(ctx, area);
    }

    pub(in crate::workspace) fn copy_grid_with_sidebar(&mut self, ctx: &Context) {
        self.start_viewport_copy(ctx, Area::GridWithSidebar);
    }

    fn start_viewport_copy(&mut self, ctx: &Context, area: Area) {
        if self.snapshot_busy() {
            self.say(tr!("A snapshot is already being made."), true);
            return;
        }
        self.context.notice = None;
        self.snapshot.window = Some(WindowCopy {
            viewport: ctx.viewport_id(),
            area,
            crop: None,
            frame: ctx.cumulative_frame_nr(),
            started: Instant::now(),
            reply: None,
        });
        ctx.request_repaint();
    }

    /// Whether any visible grid slot currently displays a trading panel (`OrderChains`,
    /// `Positions`, `Orders`, `Trades`, or `Balances`).
    fn has_visible_trading_panel(&self) -> bool {
        use crate::model::panel::{PanelKind, slot::Content};
        self.columns
            .iter()
            .flat_map(|col| col.chart_ids())
            .any(|&place| {
                matches!(
                    self.panels.slots.shown_at(place),
                    Content::Panel(panel)
                        if matches!(
                            panel.kind,
                            PanelKind::OrderChains
                                | PanelKind::Positions
                                | PanelKind::Orders
                                | PanelKind::Trades
                                | PanelKind::Balances
                        )
                )
            })
    }

    /// Unlike a chart export, a viewport already contains every open panel. Respect the
    /// trading privacy switch even if a position appeared after opening the camera menu.
    fn window_has_trading_data(&self, area: Area) -> bool {
        // Fail closed on store lock contention: if privacy mode cannot be confirmed ON, treat
        // Order Chains and trading grid panels as unmasked trading data so private figures never
        // leak.
        let masked = self
            .store
            .try_lock()
            .is_ok_and(|db| db.privacy_mode())
            || self
                .ibkr
                .as_ref()
                .is_some_and(|host| host.view().choices.hides_amounts);
        let unmasked_side_chains = !masked && self.order_chains_panel.is_some();
        let unmasked_grid_trading = !masked && self.has_visible_trading_panel();
        if area == Area::Sidebar {
            return self.trade.is_sheet_open() || unmasked_side_chains;
        }
        self.trade.is_panel_open()
            || (matches!(area, Area::Window | Area::GridWithSidebar)
                && (self.trade.is_sheet_open() || unmasked_side_chains))
            || unmasked_grid_trading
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
                            match copy.area {
                                Area::Sidebar => tr!("Sidebar copied"),
                                Area::GridWithSidebar => tr!("Charts and sidebar copied"),
                                Area::Window | Area::WithoutSidebar => tr!("Window copied"),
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
                grid: self.snapshot.grid,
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
            grid: None,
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
                    desk.remember_sidebar(before, after, None);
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

    #[test]
    fn docked_and_overlay_economic_calendar_are_both_tracked_for_sidebar_and_window_copies() {
        use crate::host::snapshot::SnapshotHost;
        use crate::ui::render_tests::Clicker;

        let mut desk = empty_workspace(1);
        desk.calendar = Some(crate::host::calendar::CalendarHost::default());
        let db = Arc::new(std::sync::Mutex::new(
            crate::store::Store::open_in_memory().unwrap(),
        ));
        desk.snapshots = Some(SnapshotHost::load(db));
        desk.toggle_calendar();
        assert!(desk.calendar_panel.is_some());

        let bounds = Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0));
        let mut clicker = Clicker::new(bounds.size());

        let draw_calendar = |desk: &mut ChartWorkspace, ui: &mut egui::Ui| {
            let before = ui.available_rect_before_wrap();
            crate::ui::watchlist::frame::reset_overlay_rect(ui.ctx());
            desk.show_calendar_panel(ui);
            let after = ui.available_rect_before_wrap();
            desk.remember_sidebar(
                before,
                after,
                crate::ui::watchlist::frame::overlay_rect(ui.ctx()),
            );
        };

        // 1. Docked Economic Calendar: shrinks available rect and populates snapshot.sidebar.
        for _ in 0..3 {
            clicker.frame(vec![], &mut |ui| draw_calendar(&mut desk, ui));
        }
        let docked_side = desk
            .snapshot
            .sidebar
            .expect("docked calendar must populate sidebar rect");
        assert!(
            docked_side.width() >= 300.0 && docked_side.width() < bounds.width(),
            "unexpected docked calendar width: {docked_side:?}"
        );

        let full_img = Arc::new(ColorImage::filled([900, 600], Color32::WHITE));
        let docked_crop = Crop {
            viewport: bounds,
            grid: Some(Rect::from_min_max(
                pos2(44.0, 44.0),
                pos2(docked_side.left(), bounds.bottom()),
            )),
            sidebar: Some(docked_side),
            scale: 1.0,
        };
        let side_only = docked_crop.apply(Area::Sidebar, full_img.clone()).unwrap();
        assert!(side_only.width().abs_diff(docked_side.width().round() as usize) <= 2);
        let win_with = docked_crop.apply(Area::Window, full_img.clone()).unwrap();
        assert_eq!(win_with.width(), 900);
        let win_without = docked_crop
            .apply(Area::WithoutSidebar, full_img.clone())
            .unwrap();
        assert!(
            win_without
                .width()
                .abs_diff((900.0 - docked_side.width()).round() as usize)
                <= 2
        );

        // 2. Unpin Economic Calendar into Place::Overlay ("Show over chart").
        clicker.click("Show over chart", &mut |ui| draw_calendar(&mut desk, ui));
        for _ in 0..2 {
            clicker.frame(vec![], &mut |ui| draw_calendar(&mut desk, ui));
        }
        let overlay_rect = crate::ui::watchlist::frame::overlay_rect(&clicker.context())
            .expect("overlay calendar must record its painted overlay rect");
        let overlay_side = desk
            .snapshot
            .sidebar
            .expect("overlay calendar must still populate snapshot.sidebar");
        assert_eq!(overlay_side, overlay_rect);
        assert!(
            overlay_side.width() >= 300.0 && overlay_side.width() < bounds.width(),
            "unexpected overlay calendar width: {overlay_side:?}"
        );

        let overlay_crop = Crop {
            viewport: bounds,
            grid: Some(Rect::from_min_max(pos2(44.0, 44.0), bounds.max)),
            sidebar: Some(overlay_side),
            scale: 1.0,
        };
        let ov_side_only = overlay_crop
            .apply(Area::Sidebar, full_img.clone())
            .expect("Copy sidebar only must succeed for overlay panel");
        assert!(
            ov_side_only
                .width()
                .abs_diff(overlay_side.width().round() as usize)
                <= 2
        );
        let ov_without = overlay_crop
            .apply(Area::WithoutSidebar, full_img.clone())
            .expect("Copy window (Include sidebar OFF) must crop out overlay panel");
        assert!(
            ov_without
                .width()
                .abs_diff((900.0 - overlay_side.width()).round() as usize)
                <= 2
        );
        let ov_with = overlay_crop
            .apply(Area::Window, full_img)
            .expect("Copy window (Include sidebar ON) includes overlay panel");
        assert_eq!(ov_with.width(), 900);
    }

    #[test]
    fn copy_all_charts_respects_include_sidebar_for_docked_and_overlay_economic_calendar() {
        use crate::host::snapshot::SnapshotHost;
        use crate::ui::render_tests::Clicker;

        let mut desk = empty_workspace(1);
        desk.calendar = Some(crate::host::calendar::CalendarHost::default());
        let db = Arc::new(std::sync::Mutex::new(
            crate::store::Store::open_in_memory().unwrap(),
        ));
        desk.snapshots = Some(SnapshotHost::load(db));
        desk.toggle_calendar();

        let bounds = Rect::from_min_size(egui::Pos2::ZERO, vec2(960.0, 620.0));
        let mut clicker = Clicker::new(bounds.size());
        let toolbar_h = 44.0;
        let left_rail_w = 44.0;
        let right_rail_w = 42.0;

        let draw_frame = |desk: &mut ChartWorkspace, ui: &mut egui::Ui| {
            // Simulate top toolbar, left drawing rail, right quick-access rail, sidebar, and grid.
            egui::Panel::top("test_toolbar")
                .exact_size(toolbar_h)
                .show(ui, |_| {});
            egui::Panel::left("test_left_rail")
                .exact_size(left_rail_w)
                .show(ui, |_| {});
            egui::Panel::right("test_right_rail")
                .exact_size(right_rail_w)
                .show(ui, |_| {});

            let before = ui.available_rect_before_wrap();
            crate::ui::watchlist::frame::reset_overlay_rect(ui.ctx());
            desk.show_calendar_panel(ui);
            let after = ui.available_rect_before_wrap();
            desk.remember_sidebar(
                before,
                after,
                crate::ui::watchlist::frame::overlay_rect(ui.ctx()),
            );
            let grid_resp = egui::CentralPanel::default().show(ui, |_| {});
            desk.remember_grid(grid_resp.response.rect);
        };

        // 1. Docked Economic Calendar + Include sidebar ON:
        //    Copy all charts queues Area::GridWithSidebar and crops to grid U sidebar
        //    (excludes top toolbar, left rail, and right quick-access rail).
        desk.set_snapshot_sidebar(true);
        for _ in 0..3 {
            clicker.frame(vec![], &mut |ui| draw_frame(&mut desk, ui));
        }
        let grid_rect = desk.snapshot.grid.expect("grid rect recorded");
        let side_rect = desk.snapshot.sidebar.expect("docked calendar rect recorded");
        assert!((grid_rect.left() - left_rail_w).abs() <= 2.0);
        assert!((grid_rect.top() - toolbar_h).abs() <= 2.0);
        assert!((side_rect.right() - (bounds.width() - right_rail_w)).abs() <= 2.0);

        desk.copy_chart_layout(&clicker.context());
        let queued = desk
            .snapshot
            .window
            .take()
            .expect("Copy all charts with Include sidebar ON must queue GridWithSidebar");
        assert_eq!(queued.area, Area::GridWithSidebar);

        let full_img = Arc::new(ColorImage::filled([960, 620], Color32::WHITE));
        let docked_crop = Crop {
            viewport: bounds,
            grid: Some(grid_rect),
            sidebar: Some(side_rect),
            scale: 1.0,
        };
        let cropped = docked_crop
            .apply(Area::GridWithSidebar, full_img.clone())
            .expect("docked GridWithSidebar crop succeeds");
        let expected_w = (bounds.width() - left_rail_w - right_rail_w).round() as usize;
        let expected_h = (bounds.height() - toolbar_h).round() as usize;
        assert!(
            cropped.width().abs_diff(expected_w) <= 2,
            "expected grid+sidebar width ~{expected_w}, got {}",
            cropped.width()
        );
        assert!(
            cropped.height().abs_diff(expected_h) <= 2,
            "expected grid+sidebar height ~{expected_h}, got {}",
            cropped.height()
        );

        // 2. Unpinned/overlay Economic Calendar + Include sidebar ON:
        //    Copy all charts ALSO queues Area::GridWithSidebar and includes the overlay panel.
        clicker.click("Show over chart", &mut |ui| draw_frame(&mut desk, ui));
        for _ in 0..2 {
            clicker.frame(vec![], &mut |ui| draw_frame(&mut desk, ui));
        }
        let ov_grid = desk.snapshot.grid.expect("overlay grid rect");
        let ov_side = desk.snapshot.sidebar.expect("overlay calendar rect");
        desk.copy_chart_layout(&clicker.context());
        let queued_ov = desk
            .snapshot
            .window
            .take()
            .expect("Copy all charts with overlay sidebar + Include sidebar ON must queue GridWithSidebar");
        assert_eq!(queued_ov.area, Area::GridWithSidebar);

        let ov_crop = Crop {
            viewport: bounds,
            grid: Some(ov_grid),
            sidebar: Some(ov_side),
            scale: 1.0,
        };
        let ov_img = ov_crop
            .apply(Area::GridWithSidebar, full_img)
            .expect("overlay GridWithSidebar crop succeeds");
        assert!(ov_img.width().abs_diff(expected_w) <= 2);
        assert!(ov_img.height().abs_diff(expected_h) <= 2);

        // 3. Include sidebar OFF: Copy all charts does NOT queue a window capture (uses chart renderer).
        desk.set_snapshot_sidebar(false);
        desk.copy_chart_layout(&clicker.context());
        assert!(
            desk.snapshot.window.is_none(),
            "Include sidebar OFF must use chart-only layout path, not window capture"
        );

        // 4. Include sidebar ON but no sidebar open: does NOT queue a window capture.
        desk.set_snapshot_sidebar(true);
        desk.calendar_panel = None;
        for _ in 0..2 {
            clicker.frame(vec![], &mut |ui| draw_frame(&mut desk, ui));
        }
        assert!(desk.snapshot.sidebar.is_none());
        desk.copy_chart_layout(&clicker.context());
        assert!(
            desk.snapshot.window.is_none(),
            "No open sidebar must use chart-only layout path cleanly"
        );
    }

    #[test]
    fn order_chains_respects_trading_privacy_for_snapshots() {
        use crate::model::panel::PanelKind;
        use crate::store::portfolio::PRIVACY_KEY;

        let ctx = Context::default();
        let mut desk = empty_workspace(1);

        // Open Order Chains in the right sidebar with privacy mode OFF.
        desk.toggle_order_chains();
        assert!(desk.window_has_trading_data(Area::Sidebar));
        assert!(desk.window_has_trading_data(Area::Window));
        assert!(desk.window_has_trading_data(Area::GridWithSidebar));
        assert!(!desk.window_has_trading_data(Area::WithoutSidebar));

        // Turning privacy mode ON masks all Order Chains figures so snapshots are allowed.
        desk.store
            .lock()
            .unwrap()
            .set_setting(PRIVACY_KEY, &true)
            .unwrap();
        assert!(!desk.window_has_trading_data(Area::Sidebar));
        assert!(!desk.window_has_trading_data(Area::Window));
        assert!(!desk.window_has_trading_data(Area::GridWithSidebar));

        // Close sidebar, open Order Chains in a grid slot, turn privacy mode back OFF.
        desk.toggle_order_chains();
        desk.store
            .lock()
            .unwrap()
            .set_setting(PRIVACY_KEY, &false)
            .unwrap();
        desk.change_slots(crate::workspace::panel::SlotChange::Add(PanelKind::OrderChains), &ctx);
        assert!(!desk.window_has_trading_data(Area::Sidebar));
        assert!(desk.window_has_trading_data(Area::Window));
        assert!(desk.window_has_trading_data(Area::WithoutSidebar));
        assert!(desk.window_has_trading_data(Area::GridWithSidebar));
    }

    #[test]
    fn trading_desk_grid_panels_respect_snapshot_privacy_and_fail_closed_on_lock_contention() {
        use crate::model::panel::PanelKind;
        use crate::store::portfolio::PRIVACY_KEY;

        let ctx = Context::default();
        for kind in [
            PanelKind::Positions,
            PanelKind::Orders,
            PanelKind::Trades,
            PanelKind::Balances,
        ] {
            let mut desk = empty_workspace(1);
            desk.change_slots(crate::workspace::panel::SlotChange::Add(kind.clone()), &ctx);

            // Privacy Mode OFF -> blocks unmasked snapshots when include_trading == false.
            assert!(
                desk.window_has_trading_data(Area::Window),
                "{kind:?} must flag trading data when unmasked"
            );
            assert!(desk.window_has_trading_data(Area::WithoutSidebar));
            assert!(desk.window_has_trading_data(Area::GridWithSidebar));
            assert!(!desk.window_has_trading_data(Area::Sidebar));

            // Privacy Mode ON -> all figures masked, so snapshot is allowed.
            desk.store
                .lock()
                .unwrap()
                .set_setting(PRIVACY_KEY, &true)
                .unwrap();
            assert!(
                !desk.window_has_trading_data(Area::Window),
                "{kind:?} must allow snapshot when Privacy Mode is ON"
            );

            // Contended store lock while Privacy Mode is ON -> MUST fail closed (treat as unmasked)!
            let _held = desk.store.lock().unwrap();
            assert!(
                desk.window_has_trading_data(Area::Window),
                "{kind:?} must fail closed on store try_lock contention"
            );
        }
    }
}
