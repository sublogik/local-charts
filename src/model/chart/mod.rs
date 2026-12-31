//! What one chart is made of: its look, canvas, viewport, price scale, layout, templates, snapshots and the bars it draws.

pub(crate) mod adjusted;
pub mod alert_look;
pub(in crate::model) mod appearance;
pub mod canvas;
pub mod clipboard;
pub mod context;
pub mod countdown;
pub mod currency;
pub mod date_format;
pub mod events;
pub mod ib_desk;
pub use local_charts_bars::kind;
pub(in crate::model) mod layout;
pub mod layout_merge;
pub mod legend;
pub mod look;
pub mod moment_format;
pub mod name_mark;
pub mod object_tree;
pub(in crate::model) mod persisted;
pub mod position;
pub(crate) mod preferences;
pub mod price_format;
pub mod price_scale;
pub(in crate::model) mod replay;
pub(in crate::model) mod saved_view;
pub use local_charts_bars::session_choice;
pub mod snapshot;
pub mod sync;
pub use local_charts_bars::synthetic;
pub mod table;
pub mod template;
pub mod time_format;
pub mod value_format;

static NEXT_SERIES_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Returns a globally unique monotonic revision token for a mutated or rebuilt bar series.
pub(crate) fn next_series_revision() -> u64 {
    NEXT_SERIES_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
pub mod viewport;
