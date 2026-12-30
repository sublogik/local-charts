//! Reusable built-in settings. Membership, pane placement and eye state stay on each chart.
use super::{BuiltIn, IndicatorConfig, VisibleProfile};
use crate::model::chart::kind::Rgba;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum NativeStyle {
    Profile(VisibleProfile),
    Ema(usize),
    Volume {
        up: Option<Rgba>,
        down: Option<Rgba>,
        previous_close: bool,
    },
    Bands(StudyParameters),
    Trend(StudyParameters),
}

/// Store multipliers as hundredths so a style sheet compares and round-trips exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct StudyParameters {
    pub period: u16,
    pub multiplier: u16,
}

impl StudyParameters {
    pub const fn bands() -> Self {
        Self {
            period: super::BOLLINGER_PERIOD as u16,
            multiplier: (super::BOLLINGER_MULTIPLIER * 100.) as u16,
        }
    }
    pub const fn trend() -> Self {
        Self {
            period: super::SUPERTREND_PERIOD as u16,
            multiplier: (super::SUPERTREND_MULTIPLIER * 100.) as u16,
        }
    }
    pub const fn standard_bands(&self) -> bool {
        self.period == Self::bands().period && self.multiplier == Self::bands().multiplier
    }
    pub const fn standard_trend(&self) -> bool {
        self.period == Self::trend().period && self.multiplier == Self::trend().multiplier
    }
    pub fn length(self) -> usize {
        usize::from(self.period.clamp(1, 1000))
    }
    pub fn factor(self) -> f64 {
        f64::from(self.multiplier.clamp(1, 10000)) / 100.
    }
    pub fn inputs(self) -> String {
        format!("{} {}", self.length(), self.factor())
    }
}

impl NativeStyle {
    pub fn of(kind: BuiltIn, config: &IndicatorConfig) -> Self {
        match kind {
            BuiltIn::Vrvp => Self::Profile(config.profile),
            BuiltIn::Ema => Self::Ema(config.ema_period),
            BuiltIn::Volume => Self::Volume {
                up: config.volume_up,
                down: config.volume_down,
                previous_close: config.volume_by_previous_close,
            },
            BuiltIn::Bollinger => Self::Bands(config.bands),
            BuiltIn::TrendFlips => Self::Trend(config.trend),
        }
    }

    pub fn kind(self) -> BuiltIn {
        match self {
            Self::Profile(_) => BuiltIn::Vrvp,
            Self::Ema(_) => BuiltIn::Ema,
            Self::Volume { .. } => BuiltIn::Volume,
            Self::Bands(_) => BuiltIn::Bollinger,
            Self::Trend(_) => BuiltIn::TrendFlips,
        }
    }

    pub fn apply(self, to: &mut IndicatorConfig, earlier: Option<Self>) {
        // None copies everything. For a partial edit compare with the source as it opened.
        match (self, earlier) {
            (Self::Profile(new), Some(Self::Profile(old))) => to.profile.apply_changes(old, new),
            (Self::Profile(new), _) => to.profile = new,
            (Self::Ema(n), _) => {
                if earlier != Some(self) && super::EMA_LENGTHS.contains(&n) {
                    to.ema_period = n
                }
            }
            (
                Self::Volume {
                    up,
                    down,
                    previous_close,
                },
                Some(Self::Volume {
                    up: a,
                    down: b,
                    previous_close: c,
                }),
            ) => {
                if up != a {
                    to.volume_up = up;
                }
                if down != b {
                    to.volume_down = down;
                }
                if previous_close != c {
                    to.volume_by_previous_close = previous_close;
                }
            }
            (
                Self::Volume {
                    up,
                    down,
                    previous_close,
                },
                _,
            ) => {
                to.volume_up = up;
                to.volume_down = down;
                to.volume_by_previous_close = previous_close;
            }
            (Self::Bands(new), old) | (Self::Trend(new), old) => {
                let dest = if matches!(self, Self::Bands(_)) {
                    &mut to.bands
                } else {
                    &mut to.trend
                };
                if let Some(Self::Bands(old) | Self::Trend(old)) = old {
                    if new.period != old.period {
                        dest.period = new.period;
                    }
                    if new.multiplier != old.multiplier {
                        dest.multiplier = new.multiplier;
                    }
                } else {
                    *dest = new;
                }
            }
        }
    }
}
