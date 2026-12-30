//! Symbol info is a read-only view over the chart's own metadata. A listing
//! exchange, a quote provider and an issuer are three different things.
use super::card::market_hours;
use crate::i18n::tr;
use crate::ui::{
    fundamentals,
    icons::{self, Icon},
    kit, theme,
};
use degenview_fundamentals::{MetricId, Snapshot};
use eframe::egui::{self, Align, Context, Id, Layout, Ui};
use local_charts_market_core::{
    DataSource, InstrumentId,
    exchange::Market,
    market::{ibkr_listing, session::clock::Hours, well_known},
};
use std::time::Duration;

pub(crate) struct Info<'a> {
    pub chart_id: u64,
    pub instrument: InstrumentId,
    pub name: Option<String>,
    pub listed: Option<String>,
    pub feed: &'static str,
    pub snapshot: Option<&'a Snapshot>,
    pub replay: bool,
    pub now_ms: i64,
}

impl Info<'_> {
    /// The picker's main list contains funds too. Match a ticker against
    /// both catalogs, but never use a US company for a foreign namesake.
    fn known_listing(&self) -> Option<well_known::Stock> {
        let InstrumentId { source, symbol } = &self.instrument;
        if !source.is_us_stock(symbol) {
            return None;
        }
        let ticker = source.display_symbol(symbol);
        well_known::STOCKS
            .iter()
            .chain(well_known::ETFS.iter())
            .find(|stock| stock.ticker.eq_ignore_ascii_case(&ticker))
            .copied()
    }

    fn kind(&self) -> &'static str {
        let InstrumentId { source, symbol } = &self.instrument;
        if source.is_prediction_market() {
            return tr!("Predictions");
        }
        if source.open_interest_of(symbol).is_some() {
            return tr!("Open interest");
        }
        if source.is_continuous_future(symbol) {
            return tr!("Continuous future");
        }
        if self.instrument.market() == Market::Perpetual {
            return tr!("Perpetual");
        }
        if self.known_listing().is_some_and(|listing| listing.etf) {
            return tr!("ETF");
        }
        match source.syminfo_kind(symbol) {
            "stock" => tr!("Stock"),
            "futures" => tr!("Futures"),
            "index" => tr!("Index"),
            "option" => tr!("Option"),
            "forex" => tr!("Forex"),
            "crypto" => tr!("Crypto"),
            "commodity" => tr!("Commodity"),
            "bond" => tr!("Bond"),
            "fund" => tr!("Fund"),
            "cfd" => "CFD",
            "spread" => tr!("Formula"),
            "custom" => tr!("Custom"),
            _ => tr!("Unknown"),
        }
    }

    fn con_id(&self) -> Option<i32> {
        if self.instrument.source != DataSource::Ibkr {
            return None;
        }
        Some(ibkr_listing::parse(&self.instrument.symbol)?.con_id)
    }

    // Latest issuer data cannot be projected back into historical replay.
    fn issuer(&self) -> Option<&Snapshot> {
        if self.replay || !self.instrument.source.is_us_stock(&self.instrument.symbol) {
            return None;
        }
        self.snapshot
    }
}

/// Returns false when the user dismisses the sheet.
pub(crate) fn show(ctx: &Context, info: &Info<'_>) -> bool {
    let room = ctx.content_rect().size();
    let width = (room.x - 24.).clamp(180., 490.);
    let margin = if width < 360. { 16 } else { 24 };
    let id = kit::sheet::window_id(
        ctx,
        Id::unique(("symbol-info", info.chart_id, &info.instrument)),
    );
    let (close, dismissed) = kit::sheet::show_dismissable(ctx, id, width, |ui| {
        let close = egui::Frame::new()
            .inner_margin(egui::Margin {
                left: margin,
                right: margin - 5,
                top: 17,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(kit::text(
                        tr!("Symbol info"),
                        17.,
                        kit::SEMIBOLD,
                        theme::text_primary(),
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        icons::button(ui, Icon::Xmark, 26., theme::text_secondary(), tr!("Close"))
                            .clicked()
                    })
                    .inner
                })
                .inner
            })
            .inner;
        // A floating area starts with egui's small suggested height. Size
        // the viewport from the window, then let short pages shrink to fit.
        let body_height = (room.y - 84.).clamp(84., 910.);
        egui::ScrollArea::vertical()
            .id_salt(id.with("body"))
            .max_height(body_height)
            .min_scrolled_height(body_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: margin,
                        right: margin,
                        top: 12,
                        bottom: 22,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.;
                        ui.spacing_mut().interact_size.y = 18.;
                        identity(ui, info);
                        trading(ui, info);
                        if let Some(snapshot) = info.issuer()
                            && snapshot.filings.data.is_some()
                        {
                            ui.add_space(14.);
                            kit::divider(ui);
                            ui.add_space(5.);
                            disclosure(ui, id.with("filings"), tr!("Company filings"), "", |ui| {
                                company(ui, info)
                            });
                        }
                    });
            });
        close
    });
    !(dismissed || close)
}

/// Descriptions sit above their values. Only cells backed by a real
/// observation are present, so sparse listings stay compact.
struct Detail {
    key: String,
    value: String,
    copy: Option<(String, String)>,
}

impl Detail {
    fn new(key: &str, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            copy: None,
        }
    }
    fn identifier(key: &str, value: impl Into<String>) -> Self {
        let value = value.into();
        let mut cell = Self::new(key, value.clone());
        cell.copy = Some((value, tr!("Copy {identifier}", identifier = key)));
        cell
    }
    fn show(&self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = egui::vec2(5., 2.);
        ui.label(kit::text(
            &self.key,
            11.5,
            kit::MEDIUM,
            theme::text_secondary(),
        ));
        let room = (ui.available_width() - if self.copy.is_some() { 26. } else { 0. }).max(40.);
        let value = egui::Label::new(kit::text(
            &self.value,
            13.5,
            kit::REGULAR,
            theme::text_primary(),
        ))
        .wrap();
        ui.horizontal_top(|ui| {
            ui.set_min_height(19.);
            if measure(ui, &self.value, 13.5) > room {
                ui.allocate_ui_with_layout(
                    egui::vec2(room, 19.),
                    Layout::top_down(Align::Min),
                    |ui| ui.add(value),
                );
            } else {
                ui.add(value);
            }
            if let Some((value, hint)) = &self.copy {
                copy(ui, value, hint);
            }
        });
    }
}

fn details(ui: &mut Ui, cells: Vec<Detail>) {
    let columns = if ui.available_width() >= 240. { 2 } else { 1 };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(
            if ui.available_width() > 360. {
                22.
            } else {
                14.
            },
            13.,
        );
        for row in cells.chunks(columns) {
            ui.columns(columns, |cols| {
                for (cell, col) in row.iter().zip(cols) {
                    cell.show(col);
                }
            });
        }
    });
}

fn line(ui: &mut Ui) {
    ui.add_space(16.);
    kit::divider(ui);
    ui.add_space(15.);
}

fn disclosure(ui: &mut Ui, id: Id, title: &str, detail: &str, body: impl FnOnce(&mut Ui)) {
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let row = kit::disclosure::row(
        ui,
        id.with("row"),
        state.is_open(),
        title,
        detail,
        &[],
        true,
    );
    if row.clicked() {
        state.toggle(ui);
    }
    state.show_body_unindented(ui, body);
}

fn identity(ui: &mut Ui, info: &Info<'_>) {
    let InstrumentId { source, symbol } = &info.instrument;
    let company = info
        .issuer()
        .and_then(|s| s.filings.data.as_ref())
        .map(|d| d.value.name.as_str());
    let ticker = source.display_symbol(symbol);
    let name = info
        .name
        .as_deref()
        .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(&ticker))
        .or(company.filter(|n| !n.is_empty()))
        .or_else(|| info.known_listing().map(|listing| listing.company));
    let listing = info.listed.as_deref().filter(|s| !s.is_empty());
    let mut symbol_cell = Detail::new(tr!("Symbol"), &*ticker);
    symbol_cell.copy = Some((ticker.to_string(), tr!("Copy symbol").to_owned()));
    let mut issuer = vec![symbol_cell];
    if let Some(name) = name.filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&ticker)) {
        issuer.push(Detail::new(tr!("Name"), name));
    }
    if let Some(data) = info.issuer().and_then(|s| s.filings.data.as_ref()) {
        if let Some((code, industry)) = &data.value.industry {
            if !industry.is_empty() {
                issuer.push(Detail::new(tr!("Industry"), industry));
            }
            if !code.is_empty() {
                issuer.push(Detail::identifier("SIC", code));
            }
        }
        issuer.push(Detail::identifier(
            "SEC CIK",
            format!("{:010}", data.value.cik.number()),
        ));
    }
    if let Some(id) = info.con_id() {
        issuer.push(Detail::identifier("IBKR conId", id.to_string()));
    }
    details(ui, issuer);
    line(ui);
    let mut facts = vec![Detail::new(tr!("Type"), info.kind())];
    let tradable = source.has_tradable_price_of(symbol);
    let currency = if tradable && source.contract_kind(symbol).is_some() {
        Some(source.price_currency(symbol))
    } else {
        source.written_currency(symbol)
    };
    if tradable {
        let point = source.point_value(symbol);
        if point.is_finite() && point > 0. {
            facts.push(Detail::new(tr!("Point value"), point.to_string()));
        }
    }
    if let Some(name) = listing {
        facts.push(Detail::new(tr!("Listing exchange"), name));
    }
    facts.push(Detail::new(tr!("Data feed"), info.feed));
    if let Some(currency) = currency.filter(|s| !s.is_empty()) {
        facts.push(Detail::new(tr!("Currency"), currency));
    }
    // A display precision cannot establish a market's actual tick.
    if tradable && let Some(tick) = source.min_tick(symbol).filter(|v| v.is_finite() && *v > 0.) {
        facts.push(Detail::new(tr!("Tick size"), tick.to_string()));
    }
    details(ui, facts);
}

fn trading(ui: &mut Ui, info: &Info<'_>) {
    let InstrumentId { source, symbol } = &info.instrument;
    if let Some(hours) = Hours::for_market(*source, symbol) {
        line(ui);
        market_hours::summary(ui, hours, info.now_ms);
    }
}

fn company(ui: &mut Ui, info: &Info<'_>) {
    let Some(snapshot) = info.issuer() else {
        return;
    };
    let Some(filings) = &snapshot.filings.data else {
        return;
    };
    ui.spacing_mut().item_spacing.y = 6.;
    if let Some(error) = &snapshot.filings.error {
        note(ui, &fundamentals::message::error(error));
    }
    let issuer = &filings.value;
    if let Some(name) = &info.name
        && !issuer.name.is_empty()
        && !name.eq_ignore_ascii_case(&issuer.name)
    {
        field(ui, tr!("Issuer"), &issuer.name);
    }
    if let Some(report) = issuer.latest_report() {
        field(ui, tr!("Results filed"), &fundamentals::date(report.filed));
        let label = tr!("Open SEC filing ({form})", form = report.form);
        fundamentals::link(ui, &label, &report.index_url(issuer.cik));
    }
    if let Some(error) = &snapshot.facts.error {
        note(ui, &fundamentals::message::error(error));
    }
    if let Some(data) = &snapshot.facts.data {
        let facts = &data.value;
        if let Some(reason) = fundamentals::message::behind(facts, issuer) {
            note(ui, &reason);
        }
        // latest() reuses the snapshot's series cache and rejects stale
        // results. Do not assume reported money uses the chart currency.
        for metric in [
            MetricId::SharesOutstanding,
            MetricId::Revenue,
            MetricId::NetIncome,
        ] {
            let Some(observation) = facts.latest(metric) else {
                continue;
            };
            let value = observation.value();
            if !value.is_finite() {
                continue;
            }
            let mut number = fundamentals::figures::metric(metric, value);
            if metric != MetricId::SharesOutstanding {
                let Some(currency) = facts.currency.as_deref().filter(|code| !code.is_empty())
                else {
                    continue;
                };
                number.push(' ');
                number.push_str(currency);
            }
            let date = fundamentals::date(observation.end);
            let label = if observation.start == observation.end {
                date
            } else {
                format!("{} – {date}", fundamentals::date(observation.start))
            };
            field(ui, fundamentals::labels::metric(metric), &number);
            note(ui, &label);
        }
    }
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(kit::text(text, 11.5, kit::REGULAR, theme::text_secondary())).wrap());
}

fn measure(ui: &Ui, value: &str, size: f32) -> f32 {
    kit::galley(
        ui,
        value,
        size,
        kit::MEDIUM,
        theme::text_primary(),
        f32::INFINITY,
    )
    .size()
    .x
}

fn field(ui: &mut Ui, key: &str, value: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(key, 12., kit::REGULAR, theme::text_secondary()));
        ui.label(kit::text(value, 13., kit::MEDIUM, theme::text_primary()));
    });
}

fn copy(ui: &mut Ui, value: &str, hint: &str) {
    let id = ui.next_auto_id().with(("copied", value));
    let now = ui.input(|i| i.time);
    let copied = ui.data(|d| d.get_temp::<f64>(id).is_some_and(|until| now < until));
    let (icon, hint) = if copied {
        (Icon::Check, tr!("Copied"))
    } else {
        (Icon::CopyDoc, hint)
    };
    if icons::button(ui, icon, 19., theme::text_secondary(), hint).clicked() {
        ui.ctx().copy_text(value.to_owned());
        ui.data_mut(|data| data.insert_temp(id, now + 1.2));
        ui.ctx().request_repaint();
        ui.ctx().request_repaint_after(Duration::from_millis(1200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Clicker;
    use local_charts_market_core::calendar::days_from_civil;

    fn stock(snapshot: &Snapshot) -> Info<'_> {
        Info {
            chart_id: 8,
            instrument: InstrumentId::new(DataSource::Ibkr, "AAPL"),
            name: Some("Apple Inc.".into()),
            listed: Some("NASDAQ".into()),
            feed: DataSource::Ibkr.display_name(),
            snapshot: Some(snapshot),
            replay: false,
            now_ms: days_from_civil(2026, 12, 28) * 86_400_000 + 935 * 60_000,
        }
    }

    #[test]
    fn symbol_info_copies_display_symbols_and_identifiers_separately() {
        let snapshot = fundamentals::sample::snapshot();
        let sample = stock(&snapshot);
        kit::sheet::under_another_sheet("min-symbol-info", egui::vec2(960.0, 620.0), |ctx| {
            assert!(show(ctx, &sample));
        });
        let mut rig = Clicker::new(egui::vec2(760., 990.));
        let mut copied = Vec::new();
        let mut open = true;
        {
            let mut body = |ui: &mut Ui| {
                open = open && show(ui.ctx(), &sample);
                ui.ctx().output(|out| {
                    for command in &out.commands {
                        if let egui::OutputCommand::CopyText(value) = command {
                            copied.push(value.clone());
                        }
                    }
                });
            };
            for _ in 0..4 {
                rig.frame(vec![], &mut body);
            }
            rig.save("symbol-info", &mut body);
            let text = rig.words().join(" ");
            for expected in [
                "AAPL",
                "Apple Inc.",
                "NASDAQ",
                sample.feed,
                "Electronic Computers",
                "0000320193",
                "Overnight",
                "Market open",
            ] {
                assert!(text.contains(expected), "{expected} missing from {text}");
            }
            assert!(!text.contains("IBKR conId"));
            rig.click("Copy symbol", &mut body);
            rig.click("Copy SEC CIK", &mut body);
            rig.click("Close", &mut body);
        }
        assert_eq!(copied, ["AAPL", "0000320193"]);
        assert!(!open);
    }

    #[test]
    fn symbol_info_does_not_disclose_future_filings_or_unrelated_issuers() {
        let snapshot = fundamentals::sample::snapshot();
        let mut sample = stock(&snapshot);
        sample.replay = true;
        sample.name = None;
        assert!(sample.issuer().is_none());
        sample.replay = false;
        sample.instrument = InstrumentId::new(DataSource::Ibkr, "000660@KRX.KRW.135790");
        sample.listed = Some("KRX".into());
        sample.name = Some("SK hynix Inc.".into());
        assert!(sample.issuer().is_none());
        let mut rig = Clicker::new(egui::vec2(340., 660.));
        let mut body = |ui: &mut Ui| {
            show(ui.ctx(), &sample);
        };
        for _ in 0..4 {
            rig.frame(vec![], &mut body);
        }
        let text = rig.words().join(" ");
        for item in ["000660", "KRX", "KRW", "135790", "Seoul"] {
            assert!(text.contains(item), "{item} missing from {text}");
        }
        assert!(!text.contains("Apple Inc.") && !text.contains("USD"));
        assert!(!text.contains("@KRX."));
        assert_eq!(sample.con_id(), Some(135790));
        rig.save("symbol-info-compact", &mut body);
    }

    #[test]
    fn symbol_info_recognizes_funds_in_both_local_catalogs_only_on_their_home_market() {
        let snapshot = fundamentals::sample::snapshot();
        let mut sample = stock(&snapshot);
        for symbol in ["SPY", "QQQ", "VOO"] {
            sample.instrument = InstrumentId::new(DataSource::Ibkr, symbol);
            assert_eq!(sample.kind(), "ETF");
        }
        sample.instrument = InstrumentId::new(DataSource::Ibkr, "SPY@KRX.KRW.123456");
        assert!(sample.known_listing().is_none());
        assert_eq!(sample.kind(), "Stock");
    }

    #[test]
    fn symbol_info_does_not_infer_a_schedule_or_exchange_from_a_data_source() {
        let snapshot = fundamentals::sample::snapshot();
        let mut sample = stock(&snapshot);
        sample.instrument = InstrumentId::new(DataSource::Formula, "BTCUSDT/ETHUSDT");
        sample.name = None;
        sample.listed = None;
        sample.feed = DataSource::Formula.display_name();
        let mut rig = Clicker::new(egui::vec2(420., 640.));
        let mut body = |ui: &mut Ui| {
            show(ui.ctx(), &sample);
        };
        for _ in 0..4 {
            rig.frame(vec![], &mut body);
        }
        rig.save("symbol-info-unavailable", &mut body);
        let text = rig.words().join(" ");
        assert!(
            text.contains("BTCUSDT/ETHUSDT") && text.contains("Formula"),
            "{text}"
        );
        assert!(!text.contains("Listing exchange") && !text.contains("Tick size"));
        assert!(
            !text.contains("Current trading hours")
                && !text.contains("SEC CIK")
                && !text.contains("Currency")
        );
    }
}
