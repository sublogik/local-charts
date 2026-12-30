//! Asked once before a saved layout of charts alone takes its first panel or stack.

use crate::i18n::tr;
use crate::ui::icons::Icon;
use crate::ui::kit::dialog;
use crate::ui::theme;
use eframe::egui::{Context, Id};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    SaveAsNew,
    Convert,
    Cancel,
}

/// `can_convert` is false while other devices hold the layout and cannot take the new kind.
pub fn show(ctx: &Context, layout: &str, can_convert: bool) -> Option<Answer> {
    let title = tr!("Add panels to “{layout}”?", layout = layout);
    let message = if can_convert {
        tr!(
            "A layout with panels is a new kind that earlier versions of the app cannot open. Save a new layout and this one stays as it is, or convert this one."
        )
    } else {
        tr!(
            "A layout with panels is a new kind that earlier versions of the app cannot open. This layout is shared with your other devices, so it stays as it is and the panels go in a new one."
        )
    };
    let mut spec = dialog::Dialog::new(
        Icon::Layers,
        theme::text_secondary(),
        &title,
        message,
        tr!("New Layout"),
    );
    spec.leading = can_convert.then_some(tr!("Convert"));
    dialog::show(ctx, Id::unique("panel-layout-question"), &spec, |_| {}).map(|outcome| {
        match outcome {
            dialog::Outcome::Accepted => Answer::SaveAsNew,
            dialog::Outcome::Leading => Answer::Convert,
            dialog::Outcome::Dismissed => Answer::Cancel,
        }
    })
}
