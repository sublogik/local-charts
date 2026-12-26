//! All templates use actual Pine instances, so the chart's usual settings,
//! source editor, input validation, style overrides and independent copies work.
use crate::i18n::tr;
use crate::model::pine::{bundled, instance::PineInstance};
use std::borrow::Cow;

#[derive(Clone)]
pub struct LibraryItem {
    pub label: &'static str,
    pub code: &'static str,
    pub search: &'static str,
    pub source: Cow<'static, str>,
    pub bundled_id: Option<String>,
    pub pane: bool,
}

impl LibraryItem {
    pub fn instance(&self) -> PineInstance {
        let mut instance = PineInstance::new(0, self.bundled_id.clone(), self.label, &self.source);
        if self.pane {
            instance.pane.share = Some(if self.code == "volume" { 0.16 } else { 0.19 });
        }
        instance
    }

    pub fn matches(&self, query: &str) -> bool {
        let text = format!(
            "{} {} {}",
            self.code.replace('-', " "),
            self.label,
            self.search
        )
        .to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| text.contains(word))
    }
}

pub fn library() -> Vec<LibraryItem> {
    let mut items = vec![];
    let mut custom = |code, label, search, source: Cow<'static, str>, pane| {
        items.push(LibraryItem {
            code,
            label,
            search,
            source,
            pane,
            bundled_id: None,
        });
    };
    macro_rules! item {
        ($id:literal, $title:expr, $alias:literal, $source:literal, $pane:literal) => {
            custom(
                $id,
                $title,
                $alias,
                Cow::Borrowed(include_str!($source)),
                $pane,
            )
        };
    }
    item!(
        "volume",
        tr!("Volume"),
        "vol shares bars",
        "../chart/ib_desk/volume.pine",
        true
    );
    item!(
        "session",
        "Session VWAP",
        "intraday session vwap weighted volume 20 ET",
        "../chart/ib_desk/vwap.pine",
        false
    );
    item!(
        "ma",
        "SMA / EMA",
        "moving average wma hma exponential simple",
        "ma.pine",
        false
    );
    item!(
        "ema3",
        "EMA 8 12 21",
        "exponential fast medium slow",
        "../chart/ib_desk/ema.pine",
        false
    );
    for (code, name, interval, keyword) in [
        (
            "daily",
            "SMA 1D",
            "D",
            "daily 20 50 100 200 moving averages",
        ),
        (
            "weekly",
            "SMA 1W",
            "W",
            "weekly 20 50 100 200 moving averages",
        ),
        (
            "monthly",
            "SMA 1M",
            "M",
            "monthly 20 50 100 200 moving averages",
        ),
    ] {
        custom(
            code,
            name,
            keyword,
            Cow::Owned(include_str!("../chart/ib_desk/averages.pine").replace("PERIOD", interval)),
            false,
        );
    }
    item!(
        "adr",
        "ADR %",
        "average daily range",
        "../chart/ib_desk/adr.pine",
        true
    );
    item!(
        "bands",
        tr!("Bollinger Bands"),
        "john bb volatility",
        "bands.pine",
        false
    );
    item!(
        "percent-b",
        "Bollinger %b",
        "john bb percent b",
        "percent_b.pine",
        true
    );
    item!(
        "channel",
        "Donchian · 20",
        "richard breakout previous prior high low",
        "channel.pine",
        false
    );
    item!(
        "lbr",
        "3/10 · SMA 16",
        "linda bradford raschke oscillator",
        "lbr.pine",
        true
    );
    item!(
        "impulse",
        "Elder · EMA 13",
        "alexander impulse macd",
        "impulse.pine",
        false
    );
    item!(
        "avwap",
        "AVWAP · 1D",
        "brian shannon anchored vwap year quarter week month date",
        "avwap.pine",
        false
    );
    item!(
        "range",
        "52W · High / Low",
        "minervini range high low 252",
        "range.pine",
        false
    );
    item!(
        "volume-ma",
        "Volume · SMA 50",
        "oneil average volume",
        "volume_ma.pine",
        true
    );
    item!(
        "swing",
        "SMA 10 20 50 · 1D",
        "qullamaggie daily",
        "swing.pine",
        false
    );
    item!(
        "trend",
        "SMA 50 150 200 · 1D",
        "minervini daily",
        "trend.pine",
        false
    );
    item!(
        "stage",
        "SMA 30 · 1W",
        "weinstein weekly",
        "stage.pine",
        false
    );
    item!(
        "growth",
        "SMA 50 200 · 1D",
        "oneil daily",
        "growth.pine",
        false
    );
    let extras = bundled::ALL
        .iter()
        .filter(|study| study.id != bundled::SYMBOL_PANE);
    for study in extras {
        items.push(LibraryItem {
            code: study.id,
            label: study.name.text(),
            search: study.summary.text(),
            source: Cow::Borrowed(study.source),
            bundled_id: Some(bundled::script_id(study)),
            pane: !study.overlay,
        });
    }
    items
}

pub fn known_source(source: &str) -> bool {
    library().iter().any(|item| item.source == source)
}
