//! The list and each alert use the same assessment of available data.
use super::center::{AlertCenterAction, AlertCenterInput};
use crate::i18n::tr;
use crate::model::alert::{AlertState, health::Coverage, pine::PineAlertState};
use crate::ui::{
    icons::Icon,
    kit::{self, Tone},
    theme,
};
use eframe::egui;

pub(super) fn status(coverage: Coverage) -> (&'static str, Tone, &'static str) {
    use Coverage::*;
    match coverage {
        Live => (tr!("Live"), Tone::Good, tr!("Receiving individual trades.")),
        CompletedBars => (
            tr!("Completed bars"),
            Tone::Neutral,
            tr!("This market is checked on completed bars. Individual trades are not verified."),
        ),
        Rotating => (
            tr!("In turn"),
            Tone::Neutral,
            tr!("Checking price updates or completed bars in turn."),
        ),
        Waiting => (
            tr!("Waiting for data"),
            Tone::Warning,
            tr!("Waiting for current market data."),
        ),
        Outside => (
            tr!("Outside hours"),
            Tone::Neutral,
            tr!("Waiting for the next scheduled session."),
        ),
        Snoozed => (
            tr!("Snoozed"),
            Tone::Neutral,
            tr!("Watching resumes after the snooze."),
        ),
        Stopped => (
            tr!("Not watching"),
            Tone::Bad,
            tr!("The alert service has not checked in."),
        ),
        Behind => (
            tr!("Data gap"),
            Tone::Warning,
            tr!("Waiting for the provider to fill missing bars."),
        ),
        MissingHistory => (
            tr!("Not possible"),
            Tone::Bad,
            tr!("This market or currency has no usable bars for this interval."),
        ),
        NoMarkets => (
            tr!("Not watching"),
            Tone::Bad,
            tr!("The watchlist is missing or has no markets."),
        ),
        Expired => (
            tr!("Expired"),
            Tone::Neutral,
            tr!("Change the expiry to watch again."),
        ),
        Unsupported => (
            tr!("Unsupported"),
            Tone::Bad,
            tr!("This rule type is not supported by this version."),
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
    Live,
    InTurn,
    Waiting,
    Off,
}

pub(super) fn price_group(coverage: Coverage) -> Group {
    match coverage {
        Coverage::Live => Group::Live,
        Coverage::Rotating | Coverage::CompletedBars => Group::InTurn,
        Coverage::Waiting | Coverage::Outside | Coverage::Snoozed | Coverage::Behind => {
            Group::Waiting
        }
        _ => Group::Off,
    }
}

pub(super) fn script_group(tone: Tone) -> Group {
    match tone {
        Tone::Good => Group::InTurn,
        Tone::Bad => Group::Off,
        _ => Group::Waiting,
    }
}

pub(super) fn summary([live, rotating, waiting, off]: [usize; 4]) -> String {
    tr!(
        "Live {live} · In turn {rotating} · Waiting {waiting} · Not watched {off}",
        live = live,
        rotating = rotating,
        waiting = waiting,
        off = off
    )
}

fn counts(input: &AlertCenterInput<'_>) -> [usize; 4] {
    let mut counts = [0; 4];
    for alert in input.alerts {
        if matches!(alert.state, AlertState::Paused | AlertState::Triggered) {
            continue;
        }
        let coverage = if input.muted.contains(&alert.id) {
            Coverage::Stopped
        } else {
            input.health.coverage(alert, input.now_ms)
        };
        counts[price_group(coverage) as usize] += 1;
    }
    for row in input.script_alerts {
        if row.state == PineAlertState::Active {
            counts[script_group(row.tone) as usize] += 1;
        }
    }
    counts
}

pub(super) fn line(
    ui: &mut egui::Ui,
    input: &AlertCenterInput<'_>,
    actions: &mut Vec<AlertCenterAction>,
) {
    let counts = counts(input);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 16.;
        ui.label(kit::text(
            summary(counts),
            kit::size::BODY,
            kit::MEDIUM,
            if counts[Group::Off as usize] > 0 {
                Tone::Warning.color()
            } else {
                theme::text_secondary()
            },
        ));
        if kit::push_button(ui, Some(Icon::Bell), tr!("Test alert"), true).clicked() {
            actions.push(AlertCenterAction::Test);
        }
    });
    #[cfg(windows)]
    {
        let mut enabled = input.service_state == crate::model::alert::AlertServiceState::Enabled;
        if kit::switch_row(
            ui,
            tr!("Keep alerts running when the app is closed"),
            &mut enabled,
        )
        .clicked()
        {
            actions.push(AlertCenterAction::KeepRunning(enabled));
        }
    }
}
