//! Compact views of company data. News and filings open only in their own readers.
use super::*;
use crate::model::chart::events::new_york;
use crate::ui::fundamentals::{date, figures, labels, message};
use crate::ui::kit::series_chart::{self, Mark, Series};
use degenview_fundamentals::{
    Error, MetricId as M, MetricUnit, PeriodKind, Statement, StatementRow, ValuationId as V,
};

pub(super) fn show(
    ui: &mut Ui,
    card: &Card<'_>,
    block: Block,
    state: &mut State,
    actions: &mut Vec<WatchlistAction>,
) {
    if block == Block::News {
        news(ui, card, actions);
        return;
    }
    let Some(c) = card.company.as_ref() else {
        return;
    };
    match block {
        Block::Stats => stats(ui, c, actions),
        Block::Earnings => chart(ui, c, state, true),
        Block::Statements => chart(ui, c, state, false),
        Block::Dividends => dividends(ui, c),
        Block::Upcoming => {
            if let Some(day) = c.forecast() {
                pair(ui, tr!("Expected earnings"), &date(day));
            }
            if let Some(next) = c.dividends().and_then(|d| d.next) {
                pair(ui, tr!("Next ex-dividend date"), &date(next.ex_date));
                pair(ui, tr!("Amount"), &labels::dividend_amount(&next.payment));
            }
        }
        Block::About => {
            if let Some(name) = c.name() {
                paragraph(ui, name);
            }
            if let Some(industry) = c.industry() {
                paragraph(ui, industry);
            }
            if let Some(company) = c.filings() {
                pair(ui, tr!("SEC EDGAR"), &company.cik.to_string());
            }
        }
        _ => {}
    }
}

fn news(ui: &mut Ui, card: &Card<'_>, actions: &mut Vec<WatchlistAction>) {
    let headlines = card.headlines.as_deref().unwrap_or_default();
    for row in headlines {
        ui.push_id(&row.target.key, |ui| {
            if notice(
                ui,
                &row.title,
                row.target.key.source.label(),
                &crate::ui::news::timestamp(row.published),
            ) {
                actions.push(WatchlistAction::ReadNews(row.target.clone()));
            }
        });
    }
    let Some(c) = card.company.as_ref() else {
        return;
    };
    for filing in c.notices() {
        if headlines.iter().any(|h| {
            h.target.key.source == crate::model::news::Source::Sec
                && h.target
                    .key
                    .id
                    .rsplit_once(':')
                    .is_some_and(|(_, accession)| accession == filing.accession.as_str())
        }) {
            continue;
        }
        ui.push_id(&filing.accession, |ui| {
            let title = if filing.description.trim().is_empty() {
                &filing.form
            } else {
                &filing.description
            };
            if notice(
                ui,
                title,
                &format!("SEC · {}", filing.form),
                &date(filing.filed),
            ) {
                actions.push(card.financials(Place::page(Page::Filings)));
            }
        });
    }
}

fn notice(ui: &mut Ui, title: &str, source: &str, day: &str) -> bool {
    let r = band(ui, 39.);
    let body = r.with_max_x(r.right() - 16.);
    let byline = body.with_min_y(r.center().y);
    let date_rect = text(
        ui,
        byline.with_min_x(byline.center().x),
        day,
        10.,
        theme::text_secondary(),
        true,
    );
    text(
        ui,
        body.with_max_y(r.center().y),
        title,
        11.5,
        theme::text_primary(),
        false,
    );
    text(
        ui,
        byline.with_max_x(date_rect.left() - 5.),
        source,
        10.,
        theme::text_secondary(),
        false,
    );
    icons::paint(
        ui.painter(),
        slot(r, 0, 11.),
        Icon::ChevronRight,
        theme::text_tertiary(),
    );
    let response = accessibility::label(
        ui.interact(r, ui.scope_id().with("notice"), Sense::click()),
        title,
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .on_hover_text(title);
    response.clicked()
}

fn paragraph(ui: &mut Ui, words: &str) {
    let galley = kit::paragraph(
        ui,
        words,
        11.5,
        kit::REGULAR,
        theme::text_secondary(),
        (ui.available_width() - PAD * 2.).max(30.),
    );
    let row = band(ui, galley.size().y + 5.);
    ui.painter_at(row)
        .galley(row.min, galley, theme::text_secondary());
}

fn stats(ui: &mut Ui, c: &Company<'_>, actions: &mut Vec<WatchlistAction>) {
    let snapshot = c.snapshot;
    let missing = matches!(snapshot.filings.error, Some(Error::MissingContact))
        || matches!(snapshot.facts.error, Some(Error::MissingContact));
    let mut seen = None;
    for error in [
        snapshot.filings.error.as_ref(),
        snapshot.facts.error.as_ref(),
        snapshot.actions.error.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        let warning = message::error(error);
        if seen.as_ref() != Some(&warning) {
            paragraph(ui, &warning);
            seen = Some(warning);
        }
    }
    if missing {
        let r = band(ui, 25.);
        if link(ui, r, tr!("Set up SEC EDGAR")) {
            actions.push(WatchlistAction::OpenSecSettings);
        }
    }
    if let Some(facts) = c.facts()
        && let Some(filings) = c.filings()
        && let Some(behind) = message::behind(facts, filings)
    {
        paragraph(ui, &behind);
    }
    let mut items = Vec::new();
    let values = c.valuations();
    let mut add = |field: V, name: &'static str| {
        if let Some((_, Ok(value))) = values.iter().find(|(id, _)| *id == field) {
            items.push((name, figures::valuation(field, *value)));
        }
    };
    add(V::MarketCap, tr!("Market cap"));
    add(V::PriceToEarnings, tr!("Price to earnings"));
    add(V::DividendYield, tr!("Dividend yield"));
    if let Some(facts) = c.facts() {
        for (field, name) in [
            (M::EpsBasic, tr!("Basic EPS")),
            (M::SharesOutstanding, tr!("Shares outstanding")),
        ] {
            if let Some(latest) = facts.latest(field) {
                items.push((name, figures::metric(field, latest.value())));
            }
        }
    }
    if let Some(result) = c.reports().first() {
        let label = if result.announcement.is_some() {
            tr!("Last earnings report")
        } else {
            tr!("Results filed")
        };
        items.push((label, date(new_york(result.public_ms()).0)));
    }
    if items.is_empty() && seen.is_none() {
        caption(
            ui,
            if snapshot.facts.loading || snapshot.filings.loading {
                tr!("Loading…")
            } else {
                tr!("No figures to show")
            },
        );
    }
    let count = if ui.available_width() >= 336. { 2 } else { 1 };
    for row in items.chunks(count) {
        let r = band(ui, 23.);
        let cell = r.width() / count as f32;
        for (index, (label, value)) in row.iter().enumerate() {
            let x = r.left() + cell * index as f32;
            let area = r
                .with_min_x(x + if index == 0 { 0. } else { 6. })
                .with_max_x(x + cell - if index + 1 == count { 0. } else { 6. });
            let number = text(
                ui,
                area.with_min_x(area.left() + 0.37 * area.width()),
                value,
                11.5,
                theme::text_primary(),
                true,
            );
            text(
                ui,
                area.with_max_x(number.left() - 5.),
                label,
                11.,
                theme::text_secondary(),
                false,
            );
            ui.interact(area, ui.scope_id().with(label), Sense::hover())
                .on_hover_text(format!("{label}   {value}"));
        }
    }
}

fn chart(ui: &mut Ui, c: &Company<'_>, state: &mut State, earnings: bool) {
    let Some(facts) = c.facts() else { return };
    let statements = [
        Statement::Income,
        Statement::BalanceSheet,
        Statement::CashFlow,
    ];
    if !earnings {
        let names = statements.map(|s| labels::statement(s).to_owned());
        let periods = [
            labels::period(PeriodKind::Year),
            labels::period(PeriodKind::Quarter),
        ];
        let stacked = ui.available_width() < 340.;
        let r = band(ui, 31.);
        let menu = if stacked {
            r
        } else {
            r.with_max_x(r.right() - 148.)
        };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(menu));
        if let Some(next) =
            kit::menu_picker(&mut child, menu.width(), &names, state.statement, true)
        {
            state.statement = next;
        }
        let r = if stacked {
            band(ui, 27.)
        } else {
            r.with_min_x(r.right() - 140.)
        };
        let mut chosen = usize::from(!state.annual);
        tabs(ui, r, &periods, &mut chosen);
        state.annual = chosen == 0;
    }
    let kind = if earnings || !state.annual {
        PeriodKind::Quarter
    } else {
        PeriodKind::Year
    };
    let metrics: &[M] = if earnings {
        &[M::EpsDiluted]
    } else {
        match statements[state.statement] {
            Statement::Income | Statement::Ratios => &[M::Revenue, M::NetIncome, M::NetMargin],
            Statement::BalanceSheet => {
                &[M::TotalAssets, M::TotalLiabilities, M::LiabilitiesToAssets]
            }
            Statement::CashFlow => &[
                M::OperatingCashFlow,
                M::InvestingCashFlow,
                M::FinancingCashFlow,
            ],
        }
    };
    let wanted: Vec<_> = metrics
        .iter()
        .map(|&metric| StatementRow {
            metric,
            part: false,
        })
        .collect();
    let periods = if ui.available_width() < 275. { 3 } else { 5 };
    let data = facts.table(&wanted, kind, periods);
    let columns: Vec<_> = data
        .columns
        .iter()
        .map(|p| labels::column(kind, p.fiscal_year, p.fiscal_part))
        .collect();
    let series: Vec<Series> = data
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let values: Vec<_> = row
                .cells
                .iter()
                .map(|cell| cell.as_ref().map(|v| v.observation.value()))
                .collect();
            let texts = values
                .iter()
                .map(|v| {
                    v.map_or_else(
                        || quote::MISSING.to_owned(),
                        |v| figures::metric(row.metric, v),
                    )
                })
                .collect();
            let own_scale = row.metric.unit() == MetricUnit::Percent;
            Series {
                name: labels::metric(row.metric).to_string(),
                values,
                texts,
                own_scale,
                mark: if earnings {
                    Mark::Dot
                } else if own_scale {
                    Mark::Line
                } else {
                    Mark::Bar
                },
                colour: if earnings {
                    theme::WIN
                } else {
                    [theme::text_secondary(), theme::WIN, theme::ORANGE][i % 3]
                },
            }
        })
        .collect();
    if columns.is_empty() || series.is_empty() {
        caption(ui, tr!("No figures to show"));
        return;
    }
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(PAD as i8, 3))
        .show(ui, |ui| {
            series_chart::show(
                ui,
                ui.scope_id().with("series"),
                &columns,
                &series,
                if earnings { 87. } else { 118. },
                |v| {
                    if earnings {
                        format!("{v:.2}")
                    } else {
                        quote::compact_number(v)
                    }
                },
            );
        });
    if earnings && let Some(reported) = series.first() {
        let r = band(ui, 22.);
        let w = r.width() / columns.len() as f32;
        for (i, value) in reported.texts.iter().enumerate() {
            let center = r.left() + (i as f32 + 0.5) * w;
            let g = kit::galley(ui, value, 10.5, kit::MEDIUM, theme::text_primary(), w - 3.);
            ui.painter().galley(
                pos2(center - g.size().x * 0.5, r.center().y - g.size().y * 0.5),
                g,
                theme::text_primary(),
            );
        }
    }
}

fn dividends(ui: &mut Ui, c: &Company<'_>) {
    let Some(summary) = c.dividends() else { return };
    if let Some(ratio) = c.facts().and_then(|f| f.latest(M::PayoutRatio)) {
        let percent = ratio.value();
        let r = band(ui, 42.);
        let center = r.left_center() + vec2(20., 0.);
        ui.painter()
            .circle_stroke(center, 15., Stroke::new(4., theme::ink(30)));
        let end = (percent.clamp(0., 100.) * 0.72).round() as usize;
        if end > 0 {
            let points = (0..=end)
                .map(|n| {
                    center + Vec2::angled(std::f32::consts::TAU * (n as f32 / 72. - 0.25)) * 15.
                })
                .collect();
            ui.painter().add(egui::Shape::line(
                points,
                Stroke::new(4., theme::text_secondary()),
            ));
        }
        let body = r.with_min_x(center.x + 26.);
        text(
            ui,
            body.with_max_y(r.center().y),
            labels::metric(M::PayoutRatio),
            11.,
            theme::text_secondary(),
            false,
        );
        text(
            ui,
            body.with_min_y(r.center().y),
            &figures::metric(M::PayoutRatio, percent),
            12.,
            theme::text_primary(),
            false,
        );
    }
    if let Some(last) = summary.last {
        pair(
            ui,
            tr!("Last dividend amount"),
            &labels::dividend_amount(&last.payment),
        );
        pair(ui, tr!("Last ex-dividend date"), &date(last.ex_date));
        if let Some(day) = last.payable_date {
            pair(ui, tr!("Last payment date"), &date(day));
        }
    }
    if let Some(next) = summary.next {
        pair(ui, tr!("Next ex-dividend date"), &date(next.ex_date));
        if let Some(day) = next.payable_date {
            pair(ui, tr!("Next payment"), &date(day));
        }
    }
}
