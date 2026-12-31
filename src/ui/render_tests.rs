//! Headless screens for tests: one that is clicked ([`Clicker`]), and frames written as PNGs by
//! the tests that are run by hand to look at a screen the way a person would. Those are
//! `#[ignore]`d and only write when `DEGENVIEW_GALLERY_DIR` names a folder, so a normal test run
//! neither needs nor leaves anything.

use crate::service::snapshot::{export, raster};
use crate::ui::accessibility::AccessNodes;
use eframe::egui::{self, TexturesDelta, Vec2};
use std::path::PathBuf;

/// CPU time this thread has used, in milliseconds.
#[cfg(windows)]
pub(crate) fn thread_cpu_ms() -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut born, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the pseudo-handle is always this thread, and the four pointers are distinct live
    // values.
    unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &raw mut born,
            &raw mut ended,
            &raw mut kernel,
            &raw mut user,
        );
    }
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    (ticks(kernel) + ticks(user)) as f64 / 10_000.0
}

#[cfg(not(windows))]
pub(crate) fn thread_cpu_ms() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
        * 1e3
}

/// CPU milliseconds of one `frame`, over a second of this thread's time after a few to settle.
/// Turning the shapes into triangles is not in it.
pub(crate) fn frame_cost(mut frame: impl FnMut(usize) -> egui::FullOutput) -> f64 {
    for warm in 0..5 {
        frame(warm);
    }
    let (mut frames, began) = (0, thread_cpu_ms());
    loop {
        for _ in 0..8 {
            std::hint::black_box(frame(5 + frames));
            frames += 1;
        }
        let spent = thread_cpu_ms() - began;
        if spent >= 1_000.0 {
            return spent / frames as f64;
        }
    }
}

/// Repeatable random numbers.
pub(crate) struct Random(pub(crate) u64);

impl Random {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    pub(crate) fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    pub(crate) fn one_in(&mut self, chance: usize) -> bool {
        self.below(chance) == 0
    }
}

/// Everything of `output` that puts a pixel on the screen, in the order it is painted.
pub(crate) fn seen(output: &egui::FullOutput, size: Vec2) -> Vec<String> {
    fn describe(shape: &egui::Shape, visible: egui::Rect, found: &mut Vec<String>) {
        let bounds = shape.visual_bounding_rect().intersect(visible);
        if !bounds.is_positive() {
            return;
        }
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    describe(shape, visible, found);
                }
            }
            // A galley also says where its letters lie in the font texture, which depends on
            // what was written before it.
            egui::Shape::Text(text) => found.push(format!(
                "{visible:?} {:?} {:?} {:?} {:?} {}",
                text.pos,
                text.galley.job,
                text.galley.rect,
                text.fallback_color,
                text.opacity_factor
            )),
            other => found.push(format!("{visible:?} {other:?}")),
        }
    }
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let mut found = Vec::new();
    for clipped in &output.shapes {
        describe(
            &clipped.shape,
            clipped.clip_rect.intersect(screen),
            &mut found,
        );
    }
    found
}

pub(crate) fn wheel(points: f32) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, points),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    }
}

/// What a hand on the mouse, the wheel and the keyboard does next.
pub(crate) fn random_events(
    size: Vec2,
    random: &mut Random,
    pointer: &mut egui::Pos2,
    down: &mut bool,
) -> Vec<egui::Event> {
    use egui::{Event, Key, Modifiers, PointerButton, Pos2};
    let button = |pos, button, pressed, modifiers| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    };
    let mut events = Vec::new();
    let mut moved = |random: &mut Random, events: &mut Vec<Event>| {
        *pointer = Pos2::new(
            random.below(size.x as usize) as f32,
            random.below(size.y as usize + 80) as f32 - 20.0,
        );
        events.push(Event::PointerMoved(*pointer));
        *pointer
    };
    match random.below(20) {
        0..=5 => events.push(wheel(random.below(3_000) as f32 - 1_700.0)),
        6..=9 => {
            moved(random, &mut events);
        }
        10..=13 => {
            // Half the presses are clicks, the others drags.
            let at = if random.one_in(2) {
                moved(random, &mut events)
            } else {
                *pointer
            };
            *down = !*down;
            let modifiers = if random.one_in(4) {
                Modifiers::COMMAND
            } else {
                Modifiers::NONE
            };
            events.push(button(at, PointerButton::Primary, *down, modifiers));
        }
        14 => {
            let at = moved(random, &mut events);
            events.push(button(at, PointerButton::Secondary, true, Modifiers::NONE));
            events.push(button(at, PointerButton::Secondary, false, Modifiers::NONE));
        }
        15..=17 => {
            let keys = [
                Key::ArrowDown,
                Key::ArrowUp,
                Key::Tab,
                Key::Tab,
                Key::Enter,
                Key::Space,
                Key::Delete,
                Key::Escape,
                Key::Home,
                Key::End,
                Key::A,
            ];
            let key = keys[random.below(keys.len())];
            let modifiers = match random.below(4) {
                0 => Modifiers::SHIFT,
                1 if key == Key::A => Modifiers::COMMAND,
                _ => Modifiers::NONE,
            };
            events.push(Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            });
        }
        _ => {}
    }
    events
}

/// The folder the gallery tests write to, if one was asked for.
pub(crate) fn gallery_dir() -> Option<PathBuf> {
    std::env::var_os("DEGENVIEW_GALLERY_DIR").map(PathBuf::from)
}

/// An egui context that draws like the app at 2x, and remembers every texture it was asked to
/// make: a texture is sent once, with the frame that first needs it, and a picture of a later
/// frame is blank text without it.
pub(crate) struct Screen {
    pub(crate) ctx: egui::Context,
    pub(crate) size: Vec2,
    textures: TexturesDelta,
    time: f64,
}

impl Screen {
    pub(crate) fn new(size: Vec2) -> Self {
        let ctx = egui::Context::default();
        crate::ui::theme::install_offscreen(&ctx);
        ctx.set_pixels_per_point(2.0);
        Self {
            ctx,
            size,
            textures: TexturesDelta::default(),
            time: 0.0,
        }
    }

    /// Runs one frame with `events`.
    pub(crate) fn run(
        &mut self,
        events: Vec<egui::Event>,
        body: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        self.run_in(egui::ViewportId::ROOT, events, body)
    }

    /// Runs one frame of the window `viewport`. Every window of the app draws with one context.
    pub(crate) fn run_in(
        &mut self,
        viewport: egui::ViewportId,
        events: Vec<egui::Event>,
        body: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        self.time += 0.1;
        let raw = egui::RawInput {
            viewport_id: viewport,
            viewports: std::iter::once((viewport, egui::ViewportInfo::default())).collect(),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(raw, body);
        self.textures
            .append(std::mem::take(&mut output.textures_delta));
        output
    }

    /// The text `output` (a frame this screen ran) shows cut short with an ellipsis, in full: a label
    /// that did not fit its room. A text that has an ellipsis of its own ("Drawing the image…")
    /// does not count; only an ellipsis the layout added does. A page drawn in the pseudo-locale,
    /// which is 40% longer than English, must report none.
    pub(crate) fn truncated_text(output: &egui::FullOutput) -> Vec<String> {
        let ellipses = |text: &str| text.matches('…').count();
        painted_texts(output)
            .into_iter()
            .filter(|text| {
                let shown: String = text
                    .galley
                    .rows
                    .iter()
                    .flat_map(|row| row.glyphs.iter().map(|glyph| glyph.chr))
                    .collect();
                ellipses(&shown) > ellipses(text.galley.text())
            })
            .map(|text| text.galley.text().to_owned())
            .collect()
    }

    /// Every text `output` (a frame this screen ran) paints, as written in the source: the words of
    /// a screen, for the tests that check a page is drawn in the language they run in.
    pub(crate) fn words(output: &egui::FullOutput) -> Vec<String> {
        painted_texts(output)
            .into_iter()
            .map(|text| text.galley.text().to_owned())
            .collect()
    }

    /// Where the first text reading `word` was painted, and how much room it takes.
    pub(crate) fn rect_of(output: &egui::FullOutput, word: &str) -> Option<egui::Rect> {
        painted_texts(output)
            .into_iter()
            .find(|text| text.galley.text() == word)
            .map(|text| egui::Rect::from_min_size(text.pos, text.galley.size()))
    }

    /// Where the first text reading `word` was painted.
    pub(crate) fn position_of(output: &egui::FullOutput, word: &str) -> Option<egui::Pos2> {
        Self::rect_of(output, word).map(|rect| rect.min)
    }

    /// Writes `output` (a frame this screen ran) as `name`.png in the gallery folder.
    pub(crate) fn save(&mut self, name: &str, output: egui::FullOutput) {
        let Some(dir) = gallery_dir() else {
            return;
        };
        let ppp = output.pixels_per_point;
        let scene = raster::Scene::new(
            self.ctx.tessellate(output.shapes, ppp),
            self.textures.clone(),
            ppp,
            ((self.size.x * ppp) as u32, (self.size.y * ppp) as u32),
            crate::ui::theme::chrome(),
        );
        let image = raster::rasterize(&scene).expect("drawn");
        let png = export::encode_png(&image).expect("encoded");
        std::fs::write(dir.join(format!("{name}.png")), png).expect("written");
    }
}

/// A screen whose widgets a test clicks, for what only a whole press and release shows: what a
/// popup does when something in it, or beside it, is clicked.
pub(crate) struct Clicker {
    screen: Screen,
    nodes: AccessNodes,
    /// Every text of the last frame, and where it was painted.
    texts: Vec<(String, egui::Rect)>,
    /// The middle of every stretch of line of the last frame, with its colour.
    lines: Vec<(egui::Color32, egui::Pos2)>,
}

impl Clicker {
    pub(crate) fn new(size: Vec2) -> Self {
        let screen = Screen::new(size);
        let nodes = AccessNodes::start(&screen.ctx);
        Self {
            screen,
            nodes,
            texts: Vec::new(),
            lines: Vec::new(),
        }
    }

    /// The context the screen draws with, for a test that sets focus or an image loader up.
    pub(crate) fn context(&self) -> egui::Context {
        self.screen.ctx.clone()
    }

    /// Every text of the last frame.
    pub(crate) fn words(&self) -> Vec<String> {
        self.texts.iter().map(|(text, _)| text.clone()).collect()
    }

    /// Where every text reading `shown` was painted on the last frame.
    pub(crate) fn rects_of(&self, shown: &str) -> Vec<egui::Rect> {
        self.texts
            .iter()
            .filter(|(text, _)| text == shown)
            .map(|(_, rect)| *rect)
            .collect()
    }

    /// The middle of a stretch of a line of `colour` on the last frame, the one nearest `near`.
    pub(crate) fn on_line(&self, colour: egui::Color32, near: egui::Pos2) -> egui::Pos2 {
        nearest_on_line(&self.lines, colour, near)
    }

    pub(crate) fn popup_open(&self) -> bool {
        egui::Popup::is_any_open(&self.screen.ctx)
    }

    pub(crate) fn frame(&mut self, events: Vec<egui::Event>, body: &mut impl FnMut(&mut egui::Ui)) {
        let output = self.screen.run(events, body);
        self.texts = painted_texts(&output)
            .into_iter()
            .map(|text| (text.galley.text().to_owned(), text.visual_bounding_rect()))
            .collect();
        self.lines = painted_lines(&output);
        self.nodes.absorb(output);
    }

    /// Draws a frame and writes it as `name`.png, with a gallery folder set.
    pub(crate) fn save(&mut self, name: &str, body: &mut impl FnMut(&mut egui::Ui)) {
        let output = self.screen.run(Vec::new(), body);
        self.screen.save(name, output);
    }

    /// Clicks `at` and lets the screen settle.
    pub(crate) fn click_at(&mut self, at: egui::Pos2, body: &mut impl FnMut(&mut egui::Ui)) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(at)], body);
        self.frame(vec![button(true)], body);
        self.frame(vec![button(false)], body);
        for _ in 0..2 {
            self.frame(Vec::new(), body);
        }
    }

    /// Clicks the text `shown` on the last frame: a row that has no name of its own.
    pub(crate) fn click_text(&mut self, shown: &str, body: &mut impl FnMut(&mut egui::Ui)) {
        let rect = self
            .texts
            .iter()
            .find(|(text, _)| text == shown)
            .unwrap_or_else(|| panic!("{shown:?} is not on screen"))
            .1;
        self.click_at(rect.center(), body);
    }

    /// Clicks the last drawn `shown`: the one of a dialog over a window with the same words.
    pub(crate) fn click_top_text(&mut self, shown: &str, body: &mut impl FnMut(&mut egui::Ui)) {
        let rect = self
            .texts
            .iter()
            .rfind(|(text, _)| text == shown)
            .unwrap_or_else(|| panic!("{shown:?} is not on screen"))
            .1;
        self.click_at(rect.center(), body);
    }

    /// Where the widget a screen reader calls `name` is.
    pub(crate) fn rect_of(&self, name: &str) -> egui::Rect {
        let bounds = self
            .nodes
            .find(name)
            .and_then(|node| node.bounds())
            .unwrap_or_else(|| panic!("nothing named {name:?} on screen"));
        egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        )
    }

    /// Where the rightmost widget a screen reader calls `name` is (for right-rail buttons whose
    /// label also appears in the bottom status bar or toolbar).
    pub(crate) fn rightmost_rect_of(&self, name: &str) -> egui::Rect {
        let bounds = self
            .nodes
            .find_all(name)
            .into_iter()
            .filter_map(|node| node.bounds())
            .max_by(|a, b| a.x0.total_cmp(&b.x0))
            .unwrap_or_else(|| panic!("nothing named {name:?} on screen"));
        egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        )
    }

    /// Whether a screen reader is told that `name` is chosen; `None` when it is told neither.
    pub(crate) fn chosen(&self, name: &str) -> Option<bool> {
        let node = self.nodes.find(name);
        let node = node.unwrap_or_else(|| panic!("nothing named {name:?} on screen"));
        node.toggled()
            .map(|on| on == egui::accesskit::Toggled::True)
    }

    /// Presses `key` and lets the screen settle.
    pub(crate) fn press_key(&mut self, key: egui::Key, body: &mut impl FnMut(&mut egui::Ui)) {
        for pressed in [true, false] {
            let event = egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![event], body);
        }
        self.frame(Vec::new(), body);
    }

    /// Clicks the widget a screen reader calls `name`, or the field holding that text.
    pub(crate) fn click(&mut self, name: &str, body: &mut impl FnMut(&mut egui::Ui)) {
        let center = self.rect_of(name).center();
        self.click_at(center, body);
    }
}

/// Every text shape of a frame, grouped shapes opened: the one walk `Screen::words` and
/// `Screen::truncated_text` share.
fn painted_texts(output: &egui::FullOutput) -> Vec<&egui::epaint::TextShape> {
    fn visit<'a>(shape: &'a egui::epaint::Shape, found: &mut Vec<&'a egui::epaint::TextShape>) {
        match shape {
            egui::epaint::Shape::Vec(shapes) => shapes.iter().for_each(|shape| visit(shape, found)),
            egui::epaint::Shape::Text(text) => found.push(text),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &output.shapes {
        visit(&clipped.shape, &mut found);
    }
    found
}

/// The middle of every stretch of line of a frame, with its colour.
pub(crate) fn painted_lines(output: &egui::FullOutput) -> Vec<(egui::Color32, egui::Pos2)> {
    use egui::Shape;
    fn visit(shape: &Shape, found: &mut Vec<(egui::Color32, egui::Pos2)>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| visit(shape, found)),
            Shape::LineSegment { points, stroke } => {
                found.push((stroke.color, points[0].lerp(points[1], 0.5)));
            }
            Shape::Path(path) => {
                if let egui::epaint::ColorMode::Solid(colour) = path.stroke.color {
                    let middles = path.points.windows(2).map(|p| p[0].lerp(p[1], 0.5));
                    found.extend(middles.map(|at| (colour, at)));
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &output.shapes {
        visit(&clipped.shape, &mut found);
    }
    found
}

/// The one of `lines` of `colour` nearest `near`, along the line first: how high it runs there is
/// not known.
pub(crate) fn nearest_on_line(
    lines: &[(egui::Color32, egui::Pos2)],
    colour: egui::Color32,
    near: egui::Pos2,
) -> egui::Pos2 {
    let away = |p: egui::Pos2| (p.x - near.x).abs() * 20.0 + (p.y - near.y).abs();
    lines
        .iter()
        .filter(|(drawn, _)| *drawn == colour)
        .map(|(_, at)| *at)
        .min_by(|a, b| away(*a).total_cmp(&away(*b)))
        .expect("the line is drawn")
}

impl Drop for Screen {
    fn drop(&mut self) {
        // Kept for later pictures, never handed on: say so, or egui objects to dropping them.
        self.textures.clear();
    }
}

impl Screen {
    /// The words of `texts` (a frame's `Screen::words`) that read as English interface text but carry
    /// no pseudo-locale brackets: a literal nobody put through `tr!`. Text with no lowercase run of
    /// three letters (a glyph, a number, a ticker) and the `known` data (a symbol, a layout name) are
    /// not counted. A page drawn in the pseudo-locale must report none.
    pub(crate) fn untranslated<'a>(texts: &'a [String], known: &[&str]) -> Vec<&'a str> {
        texts
            .iter()
            .map(String::as_str)
            .filter(|text| !text.trim().is_empty())
            .filter(|text| !text.contains('[') && !text.contains(']'))
            .filter(|text| !known.iter().any(|known| text.contains(known)))
            .filter(|text| {
                let mut run = 0;
                text.chars().any(|c| {
                    run = if c.is_ascii_lowercase() { run + 1 } else { 0 };
                    run >= 3
                })
            })
            .collect()
    }
}
