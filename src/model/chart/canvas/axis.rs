//! The price menu and Chart Settings edit the same persisted switches.
use super::ChartCanvas;
use crate::i18n::tr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisOption {
    SymbolName,
    PreviousClose,
    ExtendedPrice,
    HighLow,
    BidAsk,
    IndicatorNames,
    IndicatorValues,
    Separate,
    PreviousCloseLine,
    ExtendedPriceLine,
    HighLowLine,
    BidAskLine,
    AlertLines,
    PositionEntryGuide,
    Plus,
    ScaleLeft,
    FreePan,
}
impl AxisOption {
    pub const LABELS: [Self; 8] = [
        Self::SymbolName,
        Self::PreviousClose,
        Self::ExtendedPrice,
        Self::HighLow,
        Self::BidAsk,
        Self::IndicatorNames,
        Self::IndicatorValues,
        Self::Separate,
    ];
    pub const LINES: [Self; 6] = [
        Self::PreviousCloseLine,
        Self::ExtendedPriceLine,
        Self::HighLowLine,
        Self::BidAskLine,
        Self::AlertLines,
        Self::PositionEntryGuide,
    ];
    pub const CONTROLS: [Self; 3] = [Self::FreePan, Self::Plus, Self::ScaleLeft];

    pub fn label(self) -> &'static str {
        match self {
            Self::SymbolName => tr!("Symbol name label"),
            Self::PreviousClose => tr!("Previous close label"),
            Self::ExtendedPrice => tr!("Pre-market, after-hours and overnight price label"),
            Self::HighLow => tr!("High and low price labels"),
            Self::BidAsk => tr!("Bid and ask labels"),
            Self::IndicatorNames => tr!("Indicator name labels"),
            Self::IndicatorValues => tr!("Indicator value labels"),
            Self::Separate => tr!("Prevent overlapping labels"),
            Self::PreviousCloseLine => tr!("Previous close line"),
            Self::ExtendedPriceLine => tr!("Pre-market, after-hours and overnight price line"),
            Self::HighLowLine => tr!("High and low lines"),
            Self::BidAskLine => tr!("Bid and ask lines"),
            Self::AlertLines => tr!("Alert lines"),
            Self::PositionEntryGuide => tr!("Position entry guide"),
            Self::FreePan => tr!("Always allow free panning"),
            Self::Plus => tr!("Plus button"),
            Self::ScaleLeft => tr!("Price scale on the left"),
        }
    }
    pub fn value(self, canvas: &ChartCanvas) -> bool {
        match self {
            Self::SymbolName => canvas.symbol_price_name,
            Self::PreviousClose => canvas.previous_close_label,
            Self::ExtendedPrice => canvas.extended_price_label,
            Self::HighLow => canvas.high_low_label,
            Self::BidAsk => canvas.bid_ask_label,
            Self::IndicatorNames => canvas.indicator_price_names,
            Self::IndicatorValues => canvas.indicator_price_values,
            Self::Separate => canvas.spread_price_labels,
            Self::PreviousCloseLine => canvas.previous_close_line,
            Self::ExtendedPriceLine => canvas.extended_price_line,
            Self::HighLowLine => canvas.high_low_line,
            Self::BidAskLine => canvas.bid_ask_line,
            Self::AlertLines => canvas.alert_lines,
            Self::PositionEntryGuide => canvas.position_entry_guide,
            Self::FreePan => canvas.always_free_pan,
            Self::Plus => canvas.axis_plus,
            Self::ScaleLeft => canvas.scale_left,
        }
    }
    pub fn edit(self, canvas: &mut ChartCanvas) -> &mut bool {
        match self {
            Self::SymbolName => &mut canvas.symbol_price_name,
            Self::PreviousClose => &mut canvas.previous_close_label,
            Self::ExtendedPrice => &mut canvas.extended_price_label,
            Self::HighLow => &mut canvas.high_low_label,
            Self::BidAsk => &mut canvas.bid_ask_label,
            Self::IndicatorNames => &mut canvas.indicator_price_names,
            Self::IndicatorValues => &mut canvas.indicator_price_values,
            Self::Separate => &mut canvas.spread_price_labels,
            Self::PreviousCloseLine => &mut canvas.previous_close_line,
            Self::ExtendedPriceLine => &mut canvas.extended_price_line,
            Self::HighLowLine => &mut canvas.high_low_line,
            Self::BidAskLine => &mut canvas.bid_ask_line,
            Self::AlertLines => &mut canvas.alert_lines,
            Self::PositionEntryGuide => &mut canvas.position_entry_guide,
            Self::FreePan => &mut canvas.always_free_pan,
            Self::Plus => &mut canvas.axis_plus,
            Self::ScaleLeft => &mut canvas.scale_left,
        }
    }
}
