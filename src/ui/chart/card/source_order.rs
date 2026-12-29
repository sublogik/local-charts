//! What of the price chart is painted over what, as on TradingView. From the bottom: the volume,
//! the scripts behind the chart (one applied later goes further back), the built-in indicators,
//! the compared markets, the candles, and the scripts in front of them. Whatever is selected, and
//! over it whatever the pointer rests on, is lifted to the top, the candles too.

use super::indicator_hit::{self, Targets};
use crate::model::IndicatorKey;
use crate::model::chart::viewport::zoom::Slots;
use crate::model::overlay::OverlayId;
use crate::ui::pine::chart_render::NearBars;
use eframe::egui::{Painter, Pos2};

/// Sources whose scores (px) are this close are as near as each other: the one on top is meant.
const TIE: f32 = 0.25;
/// How much nearer (px) another source has to be to take the pointer from the one lifted under
/// it, so that a hand that shakes between two lines does not swap them.
const HOLD: f32 = 1.5;

/// One thing that moves up and down the order as a whole.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Source {
    Indicator(IndicatorKey),
    Compared(OverlayId),
    /// The chart's own candles or line.
    Series,
}

/// What the pointer may lift this frame.
#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Raising {
    #[default]
    Off,
    /// A drag moves the chart under the pointer: what was lifted stays up.
    Held,
    /// What lies at this point.
    At(Pos2),
}

/// What a click on an indicator asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Click {
    Select,
    /// Open its settings: a double click.
    Open,
    /// Open its menu: a right click.
    Menu,
    Remove,
}

impl Click {
    /// Whether a script's table answers it. A table is read and its text is not picked, so a
    /// plain click on one is the chart's, and nothing lifts it.
    pub fn takes_tables(self) -> bool {
        matches!(self, Self::Open | Self::Menu)
    }
}

type Paint<'a> = Box<dyn Fn(&Painter) + 'a>;
type Hit<'a> = Box<dyn Fn(&Painter, NearBars<'_>) + 'a>;

/// One source's painting, and the part of it a pointer can take hold of. Both come from the
/// chart's own painters, so what can be hit is what is seen.
pub(super) struct Layer<'a> {
    source: Source,
    targets: Targets,
    /// `None` for what is painted elsewhere, over the stack, and only taken hold of here.
    paint: Option<Paint<'a>>,
    /// `None` where all that is painted can be hit.
    hit: Option<Hit<'a>>,
}

/// The layers of one frame, bottom first.
pub(super) struct Stack<'a> {
    layers: Vec<Layer<'a>>,
    slots: &'a Slots,
    /// The first bar in view, which the layers count from.
    first: usize,
}

impl<'a> Stack<'a> {
    pub fn new(slots: &'a Slots, first: usize) -> Self {
        Self {
            layers: Vec::new(),
            slots,
            first,
        }
    }

    pub fn push(&mut self, source: Source, targets: Targets, paint: impl Fn(&Painter) + 'a) {
        self.layers.push(Layer {
            source,
            targets,
            paint: Some(Box::new(paint)),
            hit: None,
        });
    }

    /// Something of `source` that is painted over the stack, and is taken hold of there.
    pub fn push_over(
        &mut self,
        source: Source,
        targets: Targets,
        hit: impl Fn(&Painter, NearBars<'_>) + 'a,
    ) {
        self.layers.push(Layer {
            source,
            targets,
            paint: None,
            hit: Some(Box::new(hit)),
        });
    }

    /// A source of which only what `hit` paints can be hit: a script's fills and the insides of
    /// its boxes are seen, but are no targets. `hit` is told which bars the pointer can reach, and
    /// may leave out the rest: long views are looked through on every move of the pointer.
    pub fn push_partly_hit(
        &mut self,
        source: Source,
        targets: Targets,
        paint: impl Fn(&Painter) + 'a,
        hit: impl Fn(&Painter, NearBars<'_>) + 'a,
    ) {
        self.push(source, targets, paint);
        if let Some(layer) = self.layers.last_mut() {
            layer.hit = Some(Box::new(hit));
        }
    }

    /// Lifts `source` over every other, keeping the order of the rest.
    pub fn raise(&mut self, source: Source) {
        self.layers.sort_by_key(|layer| layer.source == source);
    }

    /// The source the pointer means at `at`: the nearest one within reach, a line before a filled
    /// mark or a candle ([`indicator_hit::Hit::score`]), and of two as near the one on top. `held`
    /// is the one lifted there already, which keeps the pointer unless another is clearly nearer.
    pub fn under(&self, painter: &Painter, at: Pos2, held: Option<Source>) -> Option<Source> {
        let near = |reach: f32| self.slots.near(at.x, reach, self.first);
        let mut best: Option<(f32, Source)> = None;
        let mut kept = None;
        for layer in self.layers.iter().rev() {
            let hit = indicator_hit::nearest(painter, at, layer.targets, |painter| {
                if let Some(hit) = &layer.hit {
                    hit(painter, &near);
                } else if let Some(paint) = &layer.paint {
                    paint(painter);
                }
            });
            let Some(score) = hit.map(indicator_hit::Hit::score) else {
                continue;
            };
            if Some(layer.source) == held {
                kept = Some(kept.map_or(score, |kept: f32| kept.min(score)));
            }
            if best.is_none_or(|(least, _)| score + TIE < least) {
                best = Some((score, layer.source));
            }
        }
        let (least, nearest) = best?;
        match kept {
            Some(score) if score <= least + HOLD => held,
            _ => Some(nearest),
        }
    }

    /// Bottom first.
    pub fn sources(&self) -> impl Iterator<Item = Source> + '_ {
        self.layers
            .iter()
            .filter(|layer| layer.paint.is_some())
            .map(|layer| layer.source)
    }

    /// What decides which source is under a still pointer at `at` on a chart of this price range.
    pub fn look(&self, at: Pos2, prices: (f64, f64)) -> Look {
        Look {
            at,
            slots: self.slots.clone(),
            prices,
            sources: self.sources().collect(),
        }
    }

    pub fn paint(&self, painter: &Painter) {
        for paint in self.layers.iter().filter_map(|layer| layer.paint.as_ref()) {
            paint(painter);
        }
    }
}

/// See [`Stack::look`]. While it stays the same the answer does, and nothing is looked for again.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Look {
    at: Pos2,
    slots: Slots,
    prices: (f64, f64),
    sources: Vec<Source>,
}

impl Look {
    /// [`Stack::look`] in the pane of a script, which is all that is drawn there.
    pub fn in_pane(at: Pos2, slots: &Slots, prices: (f64, f64), source: Source) -> Self {
        Self {
            at,
            slots: slots.clone(),
            prices,
            sources: vec![source],
        }
    }
}

/// The pointer over the panes of the scripts, and what the last frame found under it.
#[derive(Clone, Debug)]
pub(super) struct PaneHover {
    pub at: Pos2,
    pub last: Option<(Look, bool)>,
}
