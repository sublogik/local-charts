use super::*;
use crate::i18n::tr_n;

fn label(size: Option<Size>) -> &'static str {
    match size {
        None => tr!("One line"),
        Some(Size::Two) => tr!("Two lines"),
        Some(Size::Three) => tr!("Three lines"),
        Some(Size::Full) => tr!("Tray"),
    }
}

pub(in super::super) fn height_row(ui: &mut Ui, tray: Tray) -> bool {
    kit::menu_row(
        ui,
        kit::MenuRow {
            icon: Some(Icon::Layers),
            shortcut: Some(label(tray.open.then_some(tray.size))),
            chevron: true,
            ..kit::MenuRow::new(tr!("Bar height"))
        },
    )
    .clicked()
}

const CHOICES: [Option<Size>; 4] = [None, Some(Size::Two), Some(Size::Three), Some(Size::Full)];

fn menu_labels() -> [&'static str; 5] {
    let [one, two, three, full] = CHOICES.map(label);
    [tr!("Bar height"), one, two, three, full]
}

pub(in super::super) fn height_width(ui: &Ui) -> f32 {
    kit::menu_width_for(ui, &menu_labels(), 0.)
}

pub(in super::super) fn height_menu(ui: &mut Ui, tray: Tray, active: &mut bool) -> Option<Action> {
    kit::menu_fit(ui, &menu_labels());
    ui.horizontal(|ui| {
        if icons::button(
            ui,
            Icon::ChevronLeft,
            20.,
            theme::text_secondary(),
            tr!("Back"),
        )
        .clicked()
        {
            *active = false;
        }
        ui.label(kit::text(
            tr!("Bar height"),
            kit::size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
    });
    for size in CHOICES {
        if kit::menu_row(
            ui,
            kit::MenuRow {
                checked: tray.open.then_some(tray.size) == size,
                ..kit::MenuRow::new(label(size))
            },
        )
        .clicked()
        {
            return Some(Action::Height(size));
        }
    }
    None
}

pub(in super::super) fn preferences(ui: &mut Ui, settings: &mut Settings, window: u64) {
    let original = settings.trays.get(&window).copied().unwrap_or_default();
    let mut tray = original;
    ui.label(kit::text(
        tr!("Open to"),
        kit::size::CALLOUT,
        kit::REGULAR,
        theme::text_secondary(),
    ));
    let sizes = [Size::Two, Size::Three, Size::Full].map(|s| (s, label(Some(s))));
    choices(
        ui,
        ui.scope_id().with("open-to"),
        &sizes,
        &mut tray.size,
        ui.available_width(),
    );
    kit::switch_row(ui, tr!("Overlay charts"), &mut tray.overlay);
    if tray != original {
        settings.trays.insert(window, tray);
    }
}

#[derive(Clone, Copy)]
enum Change {
    Toggle,
    Step(bool),
    Set(Option<Size>),
}

#[derive(Default)]
pub(crate) struct Interaction {
    arrow: Option<(Id, usize)>,
    grip: Option<Id>,
    pub(super) cards: std::collections::HashMap<u64, popovers::Details>,
    change: Option<Change>,
    pub(super) reveal: Option<u64>,
    /// A click inside the tray keeps Escape here even after a popup closes.
    pub(in super::super) engaged: bool,
    /// Only blocks that reached the screen are eligible for quote demand.
    pub(crate) shown: Vec<u64>,
    /// Pinned blocks may only show the first few entries. Their popover
    /// and the tall card take precedence when either shows the full list.
    pub(crate) limited: Vec<(u64, usize)>,
}

impl Interaction {
    pub(in super::super) fn show(&mut self, b: &Block, entries: usize) {
        if !self.shown.contains(&b.id) {
            self.shown.push(b.id);
            if b.kind == Kind::Quotes && !b.rotate && entries < b.picks.len() {
                self.limited.push((b.id, entries));
            }
        } else if b.kind == Kind::Quotes
            && let Some((_, limit)) = self.limited.iter_mut().find(|v| v.0 == b.id)
        {
            *limit = (*limit).max(entries);
        }
    }

    pub(crate) fn select(&mut self, size: Option<Size>, reveal: Option<u64>) {
        self.change = Some(Change::Set(size));
        self.reveal = reveal;
    }

    pub(crate) fn reserve(&mut self, ui: &Ui) {
        if ui.input_mut(|i| shortcut::TOGGLE_STATUS_TRAY.consume_once(i)) {
            self.change = Some(Change::Toggle);
        }
    }

    pub(in super::super) fn arrow_focused(&self, index: usize) -> bool {
        self.arrow
            .is_some_and(|(_, i)| index == i || index == usize::MAX)
    }

    pub(in super::super) fn adjust(&mut self, input: &mut egui::InputState) -> bool {
        for (key, change) in [
            (Key::ArrowUp, Change::Step(true)),
            (Key::ArrowDown, Change::Step(false)),
            (Key::Home, Change::Set(None)),
            (Key::End, Change::Set(Some(Size::Full))),
        ] {
            if input.consume_key(Modifiers::ALT, key) {
                self.change = Some(change);
                return true;
            }
        }
        false
    }

    pub(in super::super) fn collapse(&mut self) {
        self.change = Some(Change::Set(None));
    }
}

pub(crate) fn height(ctx: &egui::Context, line: f32, tray: Tray) -> f32 {
    if !tray.open {
        return line;
    }
    let max = (ctx.content_rect().height() / 3.).floor().max(line);
    match tray.size {
        Size::Two => line * 2.,
        Size::Three => line * 3.,
        Size::Full => line + 264.,
    }
    .min(max)
}

fn dragged(ctx: &egui::Context, line: f32, h: f32) -> Option<Size> {
    let full = height(
        ctx,
        line,
        Tray {
            open: true,
            ..Default::default()
        },
    );
    if h < line * 1.5 {
        None
    } else if h < line * 2.5 {
        Some(Size::Two)
    } else if h < line * 3. + (full - line * 3.) / 3. {
        Some(Size::Three)
    } else {
        Some(Size::Full)
    }
}

impl State {
    /// Like egui's panel splitter, read the previous frame's widgets before reserving
    /// space. While dragging, the grip paints a guide and the grid keeps its old size.
    pub(crate) fn tray_input(&mut self, ui: &Ui, bar: &Bar, mut tray: Tray) -> Tray {
        let ctx = ui.ctx();
        let controls = &mut self.tray;
        let mut change = controls.change.take();
        if bar.hidden || self.editor.is_some() {
            return tray;
        }
        if let Some((id, _)) = controls.arrow {
            let key = self.enter && self.focus.is_some_and(|i| controls.arrow_focused(i));
            if key || ctx.read_response(id).is_some_and(|r| r.clicked()) {
                change = Some(Change::Toggle);
                self.enter = false;
            }
        }
        if let Some(grip) = controls.grip.and_then(|id| ctx.read_response(id)) {
            if grip.double_clicked() {
                change = Some(Change::Toggle);
            } else if grip.drag_stopped_by(egui::PointerButton::Primary)
                && let Some(pos) = grip.interact_pointer_pos()
            {
                let h = ui.available_rect_before_wrap().bottom() - pos.y;
                change = Some(Change::Set(dragged(ctx, bar.height as f32, h)));
            }
        }
        match change {
            Some(Change::Toggle) => tray.open = !tray.open,
            Some(Change::Step(up)) => tray.step(up),
            Some(Change::Set(size)) => tray.select(size),
            None => return tray,
        }
        // Keyboard activation can precede the first measured arrow.
        if tray.open || self.focus.is_some() {
            self.focus = Some(usize::MAX);
        }
        tray
    }
}

pub(in super::super) fn arrow(
    ui: &Ui,
    state: &mut State,
    rect: Rect,
    index: usize,
    open: bool,
    count: usize,
    preview: bool,
) {
    let id = ui.scope_id().with("tray-arrow");
    let focused = state.focus == Some(index);
    let mut hovered = false;
    if !preview {
        state.tray.arrow = Some((id, index));
        let response = ui
            .interact(rect, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        hovered = response.hovered();
        let description = if open {
            tr!("Collapse").to_owned()
        } else if count == 0 {
            tr!("Expand").to_owned()
        } else {
            tr_n!(
                count,
                "Expand status bar ({count} hidden block)",
                "Expand status bar ({count} hidden blocks)"
            )
        };
        let hint = shortcut::TOGGLE_STATUS_TRAY.hint(&description);
        accessibility::selected_as(response, egui::Role::Button, hint.clone(), open)
            .on_hover_text(hint);
    }
    if hovered || focused || open {
        ui.painter().rect_filled(
            rect.shrink2(vec2(1., 4.)),
            4.,
            theme::selected_tint(open || focused),
        );
    }
    let ink = theme::text_primary();
    let mut center = rect.center();
    if !open && count > 0 {
        let text = kit::galley(
            ui,
            &count.to_string(),
            kit::size::CALLOUT,
            kit::MEDIUM,
            ink,
            18.,
        );
        center.x = rect.right() - 10.;
        ui.painter().galley(
            pos2(center.x - 8. - text.size().x, center.y - text.size().y / 2.),
            text,
            ink,
        );
    }
    icons::paint(
        ui.painter(),
        Rect::from_center_size(center, vec2(15., 15.)),
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronUp
        },
        ink,
    );
}

pub(super) fn grip(ui: &Ui, state: &mut State, rect: Rect, line: f32, tray: Tray) {
    let id = ui.scope_id().with("tray-edge");
    state.tray.grip = Some(id);
    let edge = Rect::from_min_size(rect.min, vec2(rect.width(), 6.));
    let response = accessibility::label(
        ui.interact(edge, id, Sense::click_and_drag()),
        tr!("Bar height"),
    )
    .on_hover_cursor(egui::CursorIcon::ResizeVertical);
    let active = response.hovered() || response.dragged();
    if active || tray.open {
        let color = if active {
            theme::text_primary()
        } else {
            theme::ink(105)
        };
        ui.painter().rect_filled(
            Rect::from_center_size(edge.center(), vec2(40., 3.)),
            2.,
            color,
        );
    }
    if response.dragged()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let size = dragged(ui.ctx(), line, rect.bottom() - pos.y);
        let mut preview = tray;
        preview.select(size);
        let y = rect.bottom() - height(ui.ctx(), line, preview);
        let painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Tooltip, id));
        painter.hline(rect.x_range(), y, Stroke::new(1., theme::text_primary()));
        let text = kit::galley(
            ui,
            label(size),
            kit::size::CALLOUT,
            kit::MEDIUM,
            theme::text_primary(),
            rect.width(),
        );
        let at = pos2(
            rect.center().x - text.size().x / 2.,
            y - text.size().y - 10.,
        );
        painter.rect_filled(
            Rect::from_min_size(at, text.size()).expand(5.),
            4.,
            theme::floating(),
        );
        painter.galley(at, text, theme::text_primary());
    }
}
