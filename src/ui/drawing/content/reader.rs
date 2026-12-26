//! Inline post annotation. Header, timestamp and actions stay fixed as the
//! post scrolls. The chart only owns the wheel outside the expanded rectangle.
use crate::i18n::tr;
use crate::model::annotation::link_card::LinkCard;
use crate::ui::icons::{self, Icon};
use crate::ui::{kit, theme};
use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Fold,
    Open,
    Profile,
    Paste,
    Fetch,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Timing {
    #[default]
    Linked,
    MissingTime,
    OutsideHistory,
    Gap,
    Offscreen,
}

pub fn timestamp(time: i64) -> String {
    let offset = crate::model::timezone::effective_offset_secs(time);
    let date = crate::format::timestamp_seconds_with_offset(time, offset);
    let sign = if offset < 0 { '−' } else { '+' };
    if offset == 0 {
        return format!("{date} UTC");
    }
    let hours = offset.abs() / 3600;
    let minutes = offset.abs() / 60 % 60;
    if minutes == 0 {
        format!("{date} UTC{sign}{hours}")
    } else {
        format!("{date} UTC{sign}{hours}:{minutes:02}")
    }
}

fn message_key(id: u64) -> egui::Id {
    egui::Id::unique(("x-post-fetch", id))
}

pub fn status(ctx: &egui::Context, post: u64, message: Option<String>) {
    ctx.data_mut(|d| match message {
        Some(text) => {
            d.insert_temp(message_key(post), text);
        }
        None => {
            d.remove::<String>(message_key(post));
        }
    });
}

fn missing(ctx: &egui::Context, card: &LinkCard) -> String {
    ctx.data(|d| d.get_temp::<String>(message_key(card.link.id)))
        .unwrap_or_else(|| {
            tr!("No post text. Load a public preview or paste your own copy.").to_owned()
        })
}

fn note(timing: Timing) -> Option<&'static str> {
    match timing {
        Timing::Linked | Timing::MissingTime => None,
        Timing::Gap => Some(tr!("No candle at this time. Check trading hours.")),
        Timing::OutsideHistory => Some(tr!("Post time is outside the loaded history.")),
        Timing::Offscreen => Some(tr!("The matching candle is off screen.")),
    }
}

/// One source for all pointer targets, paint and scroll calculations.
#[derive(Clone, Copy)]
struct Parts {
    fold: Rect,
    profile: Rect,
    time: Rect,
    body: Rect,
    left: Rect,
    right: Rect,
    notice: Option<Rect>,
}
impl Parts {
    fn new(rect: Rect, timing: Timing) -> Self {
        let compact = rect.height() < 145.0;
        let row = if compact { 22.0 } else { 29.0 };
        let header = if compact { 25.0 } else { 34.0 };
        let left = rect.left();
        let right = rect.right();
        let footer = rect.bottom() - row;
        let split = rect.center().x;
        let strip = |from, to| Rect::from_min_max(pos2(left, from), pos2(right, to));
        let top = rect.top() + header;
        let time = strip(top, top + if compact { 15.0 } else { 18.0 });
        let notice = (note(timing).is_some() && rect.height() >= 133.0)
            .then(|| strip(footer - 19.0, footer));
        let mut body = strip(
            time.bottom() + if compact { 1.0 } else { 5.0 },
            notice.map_or(footer, |r| r.top()) - 3.0,
        )
        .shrink2(vec2(11.0, 0.0));
        body.max.x -= 4.0;
        Self {
            fold: strip(rect.top(), top).with_min_x(right - 34.0),
            profile: strip(rect.top(), top).with_max_x(right - 58.0),
            time,
            body,
            left: strip(footer, rect.bottom()).with_max_x(split),
            right: strip(footer, rect.bottom()).with_min_x(split),
            notice,
        }
    }
}

pub fn hit(card: &LinkCard, rect: Rect, at: Pos2) -> Option<Action> {
    if !rect.contains(at) {
        return None;
    }
    let parts = Parts::new(rect, Timing::Linked);
    if card.collapsed || parts.fold.contains(at) {
        Some(Action::Fold)
    } else if parts.time.contains(at) {
        Some(Action::Open)
    } else if parts.profile.contains(at) {
        Some(Action::Profile)
    } else if parts.left.contains(at) {
        Some(if card.body().is_empty() {
            Action::Fetch
        } else {
            Action::Open
        })
    } else if parts.right.contains(at) {
        Some(Action::Paste)
    } else {
        None
    }
}

fn body_layout(
    painter: &Painter,
    rect: Rect,
    card: &LinkCard,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    // The egui galley cache shapes a long post once per width and font. Only
    // the visible portion is painted; the body has no line-count truncation.
    let text = if card.body().is_empty() {
        missing(painter.ctx(), card)
    } else {
        card.body().to_owned()
    };
    painter.layout(
        text,
        FontId::proportional(13.5),
        color,
        rect.width().max(1.0),
    )
}

pub fn max_scroll(painter: &Painter, rect: Rect, card: &LinkCard, timing: Timing) -> f32 {
    let body = Parts::new(rect, timing).body;
    let galley = body_layout(painter, body, card, theme::text_primary());
    (galley.size().y - body.height()).max(0.0)
}

fn label(p: &Painter, rect: Rect, text: &str, size: f32, color: Color32, center: bool) {
    if rect.width() < 1.0 {
        return;
    }
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        FontId::proportional(size),
        color,
        rect.width(),
    );
    job.wrap.max_rows = 1;
    let galley = p.layout_job(job);
    let x = if center {
        rect.center().x - galley.size().x / 2.0
    } else {
        rect.left()
    };
    p.galley(
        pos2(x, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
}

pub fn paint(
    painter: &Painter,
    rect: Rect,
    card: &LinkCard,
    opacity: f32,
    avatar: Option<egui::TextureId>,
    offset: f32,
    timing: Timing,
) {
    if !painter.clip_rect().intersects(rect) {
        return;
    }
    let fade = |c: Color32| c.gamma_multiply(opacity);
    let fg = fade(theme::text_primary());
    let sub = fade(theme::text_secondary());
    let hair = Stroke::new(1.0, fade(theme::border()));
    painter.rect_filled(rect, 8.0, fade(theme::surface()));
    painter.rect_stroke(rect, 8.0, hair, StrokeKind::Inside);
    let p = painter.with_clip_rect(rect.shrink(1.0));
    let pointer = p
        .ctx()
        .pointer_hover_pos()
        .filter(|v| p.clip_rect().contains(*v));
    let action = pointer.and_then(|at| hit(card, rect, at));
    let handle = card
        .meta
        .as_ref()
        .map(|m| m.author.as_str())
        .filter(|s| s.starts_with('@'))
        .map(str::to_owned)
        .unwrap_or_else(|| card.link.headline());
    let square = |x, y, sz| Rect::from_center_size(pos2(x, y), vec2(sz, sz));
    if card.collapsed {
        let y = rect.center().y;
        icons::paint(&p, square(rect.left() + 17.0, y, 14.0), Icon::XLogo, fg);
        label(&p, rect.shrink2(vec2(31.0, 0.0)), &handle, 12.0, fg, false);
        icons::paint(
            &p,
            square(rect.right() - 16.0, y, 14.0),
            Icon::ChevronDown,
            if action.is_some() { fg } else { sub },
        );
        return;
    }
    let parts = Parts::new(rect, timing);
    let y = parts.fold.center().y + 1.5;
    let left = rect.left() + 11.0;
    if action == Some(Action::Fold) {
        p.rect_filled(
            parts.fold.shrink(4.0),
            6.0,
            fade(theme::selected_tint(true)),
        );
    }
    icons::paint(
        &p,
        square(rect.right() - 17.0, y, 14.0),
        Icon::ChevronUp,
        fg,
    );
    icons::paint(&p, square(rect.right() - 44.0, y, 15.0), Icon::XLogo, fg);
    let mut name = parts.profile.with_min_x(left).translate(vec2(0.0, 1.5));
    if let Some(texture) = avatar {
        let side = (name.height() - 6.0).min(26.0);
        let icon = square(left + side / 2.0, y, side);
        p.add(
            egui::epaint::RectShape::filled(icon, side / 2.0, fade(Color32::WHITE))
                .with_texture(texture, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0))),
        );
        name.min.x = icon.right() + 7.0;
    }
    let title = card
        .meta
        .as_ref()
        .map(|m| m.title.as_str())
        .filter(|s| !s.is_empty());
    let byline = if let Some(title) = title.filter(|_| name.width() > 166.0) {
        format!("{title}  {handle}")
    } else {
        handle
    };
    label(&p, name, &byline, 13.0, fg, false);
    let stamp = card
        .link
        .time_ms()
        .map(timestamp)
        .unwrap_or_else(|| tr!("This post ID has no timestamp.").to_owned());
    let time = parts.time.shrink2(vec2(10.0, 0.0));
    let size = if rect.width() < 214.0 { 10.0 } else { 11.5 };
    let kind = if card.local_text.is_some() {
        tr!("Local copy")
    } else {
        tr!("Preview")
    };
    // Give the timestamp priority. Measure both strings in the active font
    // because localized badges and half-hour UTC offsets can be wider.
    if !card.body().is_empty() && time.width() >= 210.0 {
        let measure = |text: &str, size| {
            p.layout_no_wrap(text.to_owned(), FontId::proportional(size), sub)
                .size()
                .x
        };
        let badge_width = measure(kind, 11.0).ceil() + 2.0;
        if measure(&stamp, size) + 10.0 + badge_width <= time.width() {
            label(
                &p,
                time.with_min_x(time.right() - badge_width),
                kind,
                11.0,
                sub,
                true,
            );
        }
    }
    label(
        &p,
        time,
        &stamp,
        size,
        if action == Some(Action::Open) {
            fg
        } else {
            sub
        },
        false,
    );
    let body = parts.body;
    if body.is_positive() {
        let galley = body_layout(&p, body, card, fg);
        let height = galley.size().y;
        let max = (height - body.height()).max(0.0);
        let offset = offset.clamp(0.0, max);
        p.with_clip_rect(body)
            .galley(body.min - vec2(0.0, offset), galley, fg);
        if max > 0.0 {
            let thumb = (body.height() * body.height() / height)
                .clamp(8.0_f32.min(body.height()), body.height());
            let y = body.top() + (body.height() - thumb) * offset / max;
            p.rect_filled(
                Rect::from_min_size(pos2(rect.right() - 6.0, y), vec2(3.0, thumb)),
                2.0,
                sub,
            );
        }
    }
    if let Some((line, msg)) = parts.notice.zip(note(timing)) {
        label(
            &p,
            line.shrink2(vec2(10.0, 0.0)),
            msg,
            11.0,
            fade(kit::ORANGE),
            false,
        );
    }
    p.hline(rect.x_range(), parts.left.top(), hair);
    let primary = if card.body().is_empty() {
        tr!("Preview")
    } else {
        tr!("View on X")
    };
    let edit = if card.local_text.is_some() {
        tr!("Edit text")
    } else {
        tr!("Paste text")
    };
    for (box_, text) in [(parts.left, primary), (parts.right, edit)] {
        let hot = pointer.is_some_and(|at| box_.contains(at));
        if hot {
            p.rect_filled(box_.shrink(2.0), 5.0, fade(theme::selected_tint(true)));
        }
        label(
            &p,
            box_.shrink2(vec2(4.0, 0.0)),
            text,
            12.0,
            if hot { fg } else { sub },
            true,
        );
    }
}
