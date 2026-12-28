//! Apply one price-axis display preference. A quote, drawing, order or alert
//! always remains in the provider's original unit.
use crate::i18n::tr;
use crate::model::chart::currency::{self, DisplayCurrency, DisplayRates};
use crate::ui::chart::scope::Selection;
use crate::workspace::ChartWorkspace;
use crate::workspace::chart::Chart;
use eframe::egui::{Context, Id};
use local_charts_market_core::InstrumentId;

pub(super) struct Pending {
    current: u64,
    choice: DisplayCurrency,
    targets: Selection,
    /// A linked tab can change an instrument while the dialog is open.
    markets: Vec<(u64, InstrumentId)>,
}

fn eligible(chart: &Chart, choice: DisplayCurrency, rates: DisplayRates, now: i64) -> bool {
    if !chart.is_market() {
        return false;
    }
    let Some(to) = choice.0 else {
        // Clearing a stored preference needs neither a quote nor a conversion.
        return true;
    };
    if chart.scale_mode.is_relative() {
        return false;
    }
    let Some(from) = currency::native(chart.source, &chart.symbol) else {
        return false;
    };
    from == to
        || matches!(rates, DisplayRates::Ready(table) if table.conversion(from, to, now).is_some())
}

impl Pending {
    fn start(
        workspace: &ChartWorkspace,
        current: u64,
        choice: DisplayCurrency,
        now: i64,
    ) -> Option<Self> {
        let chart = &workspace.charts[workspace.chart_index(current)?];
        if !choice.is_native() && chart.chart.display_currency() != choice {
            return None;
        }
        let rates = chart.chart.display_rates();
        let mut markets = Vec::new();
        let mut choices = Vec::new();
        for (index, market) in workspace.charts_in_grid() {
            if !eligible(market, choice, rates, now) {
                continue;
            }
            let feed = market.source.name_beside(&market.symbol);
            let detail = match (currency::native(market.source, &market.symbol), choice.0) {
                (Some(from), Some(to)) if from != to => {
                    format!("{} → {} · {feed}", from.code(), to.code())
                }
                (Some(from), _) => format!("{} · {feed}", from.code()),
                (None, _) => feed.to_owned(),
            };
            choices.push(workspace.chart_choice(index, market, market.id, detail));
            markets.push((market.id, InstrumentId::new(market.source, &market.symbol)));
        }
        let targets = Selection::new(choices, current);
        if !targets.contains(current) || targets.choices().len() < 2 {
            return None;
        }
        Some(Self {
            current,
            choice,
            targets,
            markets,
        })
    }

    fn apply(&self, workspace: &mut ChartWorkspace, now: i64) -> bool {
        let Some(index) = workspace.chart_index(self.current) else {
            return false;
        };
        let source = &workspace.charts[index];
        if self.targets.is_empty()
            || (!self.choice.is_native() && source.chart.display_currency() != self.choice)
        {
            return false;
        }
        let rates = source.chart.display_rates();
        // Validate every selected market against the same fresh table before
        // writing anything. Never silently apply only part of the selection.
        for (id, old) in &self.markets {
            if *id != self.current && !self.targets.contains(*id) {
                continue;
            }
            let Some(index) = workspace.chart_index(*id) else {
                return false;
            };
            let chart = &workspace.charts[index];
            if chart.source != old.source
                || chart.symbol != old.symbol
                || !eligible(chart, self.choice, rates, now)
            {
                return false;
            }
        }
        for chart in &mut workspace.charts {
            if self.targets.contains(chart.id) {
                chart.chart.appearance_mut().display_currency = self.choice;
                if !self.choice.is_native() {
                    chart.chart.set_display_rates(rates);
                }
            }
        }
        true
    }
}

impl ChartWorkspace {
    pub(in crate::workspace) fn open_currency_targets(
        &mut self,
        chart_id: u64,
        choice: DisplayCurrency,
    ) {
        self.context.apply_currency =
            Pending::start(self, chart_id, choice, crate::clock::now_ms());
        if self.context.apply_currency.is_none() {
            self.say(tr!("No other chart can use this currency. Check the price units, scale modes and exchange rates."), false);
        }
    }

    pub(super) fn confirm_currency_targets(&mut self, ctx: &Context) {
        let Some(mut pending) = self.context.apply_currency.take() else {
            return;
        };
        let message = match pending.choice.0 {
            Some(unit) => tr!("Show prices in {currency} on the selected scales. Only compatible charts with current rates are listed. Orders and alerts stay unchanged.", currency = unit.code()),
            None => tr!("Restore each selected chart’s original price currency. Orders and alerts stay unchanged.").to_owned(),
        };
        match pending.targets.dialog(
            ctx,
            Id::unique(("apply-scale-currency", self.id)),
            tr!("Price scale currency"),
            &message,
            tr!("Apply"),
            false,
        ) {
            None => self.context.apply_currency = Some(pending),
            Some(false) => {}
            Some(true) => {
                if !pending.apply(self, crate::clock::now_ms()) {
                    self.say(tr!("A chart or exchange rate changed. No currencies were applied. Open the currency menu to try again."), true);
                }
                ctx.request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::chart::currency::Rates;
    use crate::model::chart::price_scale::PriceScaleMode;
    use crate::model::portfolio::PortfolioCurrency as Fiat;
    use crate::workspace::test_support::empty_workspace;
    use local_charts_market_core::DataSource;

    const DAY: i64 = 86_400_000;
    const NOW: i64 = 20_001 * DAY;

    fn layout() -> ChartWorkspace {
        let mut workspace = empty_workspace(1);
        for (source, symbol) in [
            (DataSource::Ibkr, "AAPL"),
            (DataSource::Ibkr, "MSFT"),
            (DataSource::Yahoo, "7203.T"),
            (DataSource::Yahoo, "SPY"),
            (DataSource::Ibkr, "NVDA"),
            (DataSource::Binance, "BTCUSDT"),
        ] {
            let id = workspace.fresh_id();
            workspace.charts.push(Chart::blank(id, symbol, source));
            workspace.place_in_grid(id);
        }
        workspace
    }

    #[test]
    fn applying_currency_checks_each_identity_and_rate_before_updating_the_selection() {
        let mut workspace = layout();
        let current = workspace.charts[0].id;
        let second = workspace.charts[1].id;
        let eur = DisplayCurrency(Some(Fiat::Eur));
        let rates = DisplayRates::Ready(Rates::new(
            NOW,
            [(Fiat::Eur, 0.8, NOW), (Fiat::Jpy, 150., NOW - DAY)].into_iter(),
        ));
        workspace.charts[0].chart.appearance_mut().display_currency = eur;
        workspace.charts[4].scale_mode = PriceScaleMode::Percent;
        assert!(
            Pending::start(&workspace, current, eur, NOW).is_none(),
            "a pending rate is never copied"
        );
        workspace.charts[0].chart.set_display_rates(rates);
        let mut pending = Pending::start(&workspace, current, eur, NOW).expect("supported layouts");
        assert_eq!(pending.targets.selected(), [current]);
        assert!(
            pending
                .targets
                .choices()
                .iter()
                .all(|row| row.detail.contains("USD") && row.detail.contains("EUR"))
        );
        assert_eq!(
            pending.targets.choices().len(),
            3,
            "skip the mixed-date cross, percentages and stablecoin"
        );
        pending.targets.set_selected(second, true);
        assert!(!pending.apply(&mut workspace, NOW + DAY));
        assert!(workspace.charts[1].chart.display_currency().is_native());
        workspace.charts[0]
            .chart
            .set_display_rates(DisplayRates::Unavailable);
        assert!(!pending.apply(&mut workspace, NOW));
        workspace.charts[0].chart.set_display_rates(rates);
        workspace.charts[1].symbol = "TSLA".into();
        assert!(!pending.apply(&mut workspace, NOW));
        workspace.charts[1].symbol = "MSFT".into();
        assert!(pending.apply(&mut workspace, NOW));
        assert_eq!(workspace.charts[1].chart.display_currency(), eur);
        assert!(workspace.charts[3].chart.display_currency().is_native());
        pending.targets.select_all();
        assert!(pending.apply(&mut workspace, NOW));
        assert_eq!(workspace.charts[3].chart.display_currency(), eur);
        assert!(workspace.charts[2].chart.display_currency().is_native());
        let mut reset =
            Pending::start(&workspace, current, DisplayCurrency::default(), NOW + DAY).unwrap();
        reset.targets.select_all();
        assert!(reset.apply(&mut workspace, NOW + DAY));
        assert!(
            workspace
                .charts
                .iter()
                .all(|chart| chart.chart.display_currency().is_native())
        );
        assert_eq!(workspace.charts[4].scale_mode, PriceScaleMode::Percent);
    }

    fn cancel_copy(save: bool) {
        use crate::ui::render_tests::Clicker;
        let mut workspace = layout();
        workspace.charts[0].chart.appearance_mut().display_currency =
            DisplayCurrency(Some(Fiat::Eur));
        let rates = Rates::new(
            NOW,
            [(Fiat::Eur, 0.8, NOW), (Fiat::Jpy, 150., NOW)].into_iter(),
        );
        workspace.charts[0]
            .chart
            .set_display_rates(DisplayRates::Ready(rates));
        workspace.context.apply_currency = Pending::start(
            &workspace,
            workspace.charts[0].id,
            DisplayCurrency(Some(Fiat::Eur)),
            NOW,
        );
        let mut screen = Clicker::new(eframe::egui::vec2(600., 580.));
        let mut show = |ui: &mut eframe::egui::Ui| workspace.confirm_currency_targets(ui.ctx());
        for _ in 0..4 {
            screen.frame(vec![], &mut show);
        }
        screen.click_text("All", &mut show);
        screen.click_text("MSFT", &mut show);
        if save {
            screen.save("chart-currency-targets", &mut show);
        }
        screen.click_text("Cancel", &mut show);
        assert!(workspace.context.apply_currency.is_none());
        assert!(
            workspace.charts[1..]
                .iter()
                .all(|chart| chart.chart.display_currency().is_native())
        );
    }

    #[test]
    fn cancel_currency_copy_keeps_other_charts_in_their_own_units() {
        cancel_copy(false);
    }

    #[test]
    #[ignore = "chart currency selection with synthetic rates"]
    fn gallery_of_currency_targets() {
        if crate::ui::render_tests::gallery_dir().is_some() {
            cancel_copy(true);
        }
    }
}
