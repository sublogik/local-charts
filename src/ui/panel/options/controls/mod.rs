use super::*;
mod filters;
mod status;
use crate::model::panel::options::math::is_weekly_expiry;

#[derive(Default, Clone, Copy)]
pub(super) enum Filter {
    #[default]
    Menu,
    Strikes,
    Exchange,
    Columns,
}

#[derive(Default)]
pub(super) struct ControlsCache {
    // Cached expiry tab strip galleys (independent of active expiry so switching expiries does
    // ZERO ICU4X date formatting and ZERO font shaping).
    expiry_key: Option<(u64, u32, i64, u64)>,
    expiry_tabs: Vec<CachedExpiryTab>,
    weekly_badge: Option<(u32, Arc<egui::Galley>)>,
    // Cached spot & change galleys (independent of expiry).
    spot_key: Option<(u32, Option<u64>, Option<u64>)>,
    spot_galley: Option<Arc<egui::Galley>>,
    chg_galley: Option<(Arc<egui::Galley>, bool)>,
    // Multi-expiry cached header metric galleys (capped at 16 entries).
    metric_entries: std::collections::HashMap<
        (u64, u32, u64, u64, i64, Option<u64>),
        Vec<(Arc<egui::Galley>, f32)>,
    >,
    // Cached sides segmented-control natural width so we don't shape 3 galleys twice/frame.
    sides_width: Option<((u64, u32, bool), f32)>,
    // Cached static toggle chip galleys (Greeks, Strategy Builder).
    chip_galleys: std::collections::HashMap<(u64, u32, bool, &'static str), Arc<egui::Galley>>,
    // Cached right-aligned status galley in `controls::status::line_status`.
    status_cache: Option<status::StatusGalleyCache>,
}

struct CachedExpiryTab {
    day: i64,
    weekly: bool,
    galley: Arc<egui::Galley>,
    pill_w: f32,
}

fn menu_list(ui: &Ui, pinned: f32) -> egui::ScrollArea {
    // A popup that changes page inherits its old height for a frame.
    // Size from the window so the scroll area can grow on the new page.
    let limit = (ui.ctx().content_rect().height() - 20. - pinned)
        .clamp(kit::MENU_ROW_HEIGHT, kit::MENU_MAX_HEIGHT);
    let h = (limit / kit::MENU_ROW_HEIGHT).floor() * kit::MENU_ROW_HEIGHT;
    egui::ScrollArea::vertical()
        .min_scrolled_height(h)
        .max_height(h)
}

impl OptionChain {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn controls(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        analytics: ChainAnalytics,
        ctx: &WorkspaceContext<'_>,
        area: &mut Rect,
        actions: &mut Vec<Action>,
        events: &mut Vec<ChainEvent>,
    ) -> Rect {
        let small = area.width() < 420.;
        let analysis = s.mode == PanelMode::Analysis;
        let busy = matches!(s.state, State::Loading) && !self.selection.paused;
        let enabled = !self.selection.paused && !matches!(s.state, State::Asleep | State::Lost(_));

        // Row 1: Ticker / Underlying switcher + Spot/Chg + Summary Metrics (or Broker expiry inline)
        let top = take(area, 30.).shrink2(vec2(5., 0.));
        let mut bar = strip(ui, top, "expiry");

        if analysis {
            self.analysis_header(&mut bar, s, analytics, ctx, small, busy, enabled, events);
            if !small && s.unsupported_reason.is_none() {
                let expiry_row = take(area, 28.).shrink2(vec2(5., 0.));
                let mut ebar = strip(ui, expiry_row, "expiry-tabs");
                analysis_expiry_tabs(
                    &mut ebar,
                    &mut self.selection,
                    &mut self.controls_cache,
                    s,
                    enabled,
                );
                ui.painter().hline(
                    Rect::from_min_max(
                        pos2(expiry_row.left() - 5., expiry_row.bottom()),
                        pos2(expiry_row.right() + 5., expiry_row.bottom()),
                    )
                    .x_range(),
                    expiry_row.bottom() - 0.5,
                    (1., theme::separator()),
                );
            }
        } else {
            let symbol = &s.underlying.symbol;
            let spot = s
                .spot_price()
                .map_or_else(|| "—".to_owned(), |spot| price(spot.value));
            let mut value = format!("{symbol}   {spot} {}", s.underlying.currency);
            if !small && let Some(change) = s.change_pct {
                value.push_str(&format!("  {:+.2}%", change.value));
            }
            let natural = kit::galley(
                &bar,
                &value,
                size::CALLOUT,
                kit::REGULAR,
                theme::text_primary(),
                f32::INFINITY,
            )
            .size()
            .x;
            let symbol_width = (natural + 8.).min(if small {
                top.width() * 0.48
            } else {
                (top.width() * 0.48).min(300.)
            });
            let (rect, resp) = bar.allocate_exact_size(vec2(symbol_width, 26.), Sense::click());
            if resp.clicked() && enabled {
                self.selection.first = None;
            }
            label(
                &bar,
                rect,
                &value,
                Align::Min,
                size::CALLOUT,
                theme::text_primary(),
            );
            resp.on_hover_ui(|ui| {
                ui.label(&value);
                ui.label(tr!("Center on spot (C)"));
                ui.label(format!(
                    "{} · {}",
                    words::feed(s.spot_feed),
                    clock(s.spot_price().map(|p| p.at_ms))
                ));
                if let Some(change) = s.change_pct {
                    ui.label(format!(
                        "{:+.2}% · {}",
                        change.value,
                        clock(Some(change.at_ms))
                    ));
                }
            });
            if busy {
                let (_, rect) = bar.allocate_space(vec2(12., 12.));
                kit::loading::LoadingIndicator::new()
                    .size(12.)
                    .paint_at(&bar, rect);
            }
            expiry_strip(&mut bar, &mut self.selection, s, enabled);
        }

        if s.unsupported_reason.is_some() {
            return Rect::NOTHING;
        }

        // Row 2: Controls strip
        let line = take(area, 30.).shrink2(vec2(4., 0.));
        let mut bar = strip(ui, line, "filters");
        bar.spacing_mut().item_spacing.x = if small { 2. } else { 5. };
        let mut sides = [
            kit::Segment::new(Sides::Calls, tr!("Calls")),
            kit::Segment::new(Sides::Puts, tr!("Puts")),
            kit::Segment::new(Sides::Both, tr!("Both")),
        ];
        if !small {
            sides.swap(1, 2);
        }
        let choices = &sides[..if small { 2 } else { 3 }];
        let id = bar.scope_id().with("sides");
        let sw_key = (
            crate::i18n::revision(),
            bar.ctx().pixels_per_point().to_bits(),
            small,
        );
        let sides_w = match self.controls_cache.sides_width {
            Some((k, w)) if k == sw_key => w,
            _ => {
                let w = kit::segments_width(&bar, choices);
                self.controls_cache.sides_width = Some((sw_key, w));
                w
            }
        };
        let short = sides_w > line.width() - if small { 205. } else { 234. };
        let compact = [
            kit::Segment::new(Sides::Calls, "C").tooltip(tr!("Calls")),
            kit::Segment::new(Sides::Both, "C/P").tooltip(tr!("Both")),
            kit::Segment::new(Sides::Puts, "P").tooltip(tr!("Puts")),
        ];
        let pair = [compact[0], compact[2]];
        let choices: &[_] = if !short {
            choices
        } else if small {
            &pair
        } else {
            &compact
        };
        if let Some(side) = kit::segments(&mut bar, id, choices, self.sides, enabled) {
            self.selection.sides = side;
        }
        let wide = bar.available_width() > 525.;
        if small {
            filters::compact(
                &mut bar,
                &mut self.filters,
                &mut self.selection,
                s,
                enabled,
                area.width(),
            );
        } else if analysis && bar.available_width() > 640. {
            // Compact segmented strike pills (`10 | 20 | 40 | All`) per #131.
            let strike_opts = [
                kit::Segment::new(Some(10usize), "10"),
                kit::Segment::new(Some(20usize), "20"),
                kit::Segment::new(Some(40usize), "40"),
                kit::Segment::new(None, tr!("All")),
            ];
            let sid = bar.scope_id().with("strike-pills");
            if let Some(picked) =
                kit::segments(&mut bar, sid, &strike_opts, self.selection.strikes, enabled)
            {
                self.selection.strikes = picked;
                self.selection.first = None;
            }
        } else {
            filters::strikes(&mut bar, &mut self.selection, enabled, wide);
            if !analysis {
                filters::route(&mut bar, &mut self.selection, s, enabled, wide);
            }
        }

        // Quick strike / contract jump filter in Analysis mode (e.g. `135`, `135C`, OCC symbol).
        if analysis && !small && bar.available_width() > 260. {
            self.strike_filter_field(&mut bar, s, enabled, events);
        }

        // Quick Greeks preset toggle in Analysis mode.
        if analysis && !small && bar.available_width() > 210. {
            let is_greeks = self.selection.columns == ColumnPreset::Greeks.columns();
            if toggle_chip(
                &mut bar,
                &mut self.controls_cache,
                tr!("Greeks"),
                is_greeks,
                enabled,
            )
            .clicked()
            {
                if is_greeks {
                    self.selection.columns.clear();
                } else {
                    self.selection.columns = ColumnPreset::Greeks.columns().to_vec();
                }
            }
        }

        if !small && icon(&mut bar, Icon::Target, tr!("Center on spot (C)"), enabled).clicked() {
            self.selection.first = None;
        }
        let builder_btn = if analysis && !small && bar.available_width() > 140. {
            toggle_chip(
                &mut bar,
                &mut self.controls_cache,
                tr!("Strategy Builder"),
                self.selection.builder,
                enabled,
            )
        } else if wide {
            kit::push_button(&mut bar, Some(Icon::Layers), tr!("Strategy"), enabled)
        } else {
            icon(&mut bar, Icon::Layers, tr!("Strategy"), enabled)
        };
        if builder_btn.clicked() {
            self.selection.builder = !self.selection.builder;
        }
        let pause = if self.selection.paused {
            (Icon::PlayFill, tr!("Resume"))
        } else {
            (Icon::PauseFill, tr!("Pause"))
        };
        if icon(&mut bar, pause.0, pause.1, true).clicked() {
            self.selection.paused = !self.selection.paused;
        }
        if !small {
            filters::columns(
                &mut bar,
                &mut self.selection,
                wide,
                area.width(),
                table::timed(s),
                analysis,
            );
        }
        status::notice(ui, s, area, self.selection.paused, actions);
        bar.available_rect_before_wrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn analysis_header(
        &mut self,
        bar: &mut Ui,
        s: &Snapshot,
        analytics: ChainAnalytics,
        ctx: &WorkspaceContext<'_>,
        small: bool,
        busy: bool,
        enabled: bool,
        events: &mut Vec<ChainEvent>,
    ) {
        // Editable ticker box (`kit::TextEdit`, never bare egui::TextEdit).
        let field_w = if small { 62. } else { 76. };
        let frame = kit::input_frame(false);
        let resp = frame
            .show(bar, |ui| {
                ui.set_width(field_w);
                ui.set_height(20.);
                ui.add(
                    kit::TextEdit::singleline(&mut self.ticker_draft)
                        .id(ui.scope_id().with("underlying-input"))
                        .hint_text(tr!("Ticker"))
                        .font(egui::FontId::proportional(size::CALLOUT))
                        .frame(egui::Frame::NONE)
                        .desired_width(field_w - 6.),
                )
            })
            .inner;
        let submitted = resp.lost_focus() && bar.input(|i| i.key_pressed(Key::Enter));
        if submitted {
            let trimmed = self.ticker_draft.trim().to_owned();
            if !trimmed.is_empty() {
                events.push(ChainEvent::SetUnderlying(trimmed));
            }
        }
        if resp.hovered() {
            resp.on_hover_text(tr!("Enter a ticker or OCC contract symbol (e.g. NVDA, AAPL)"));
        }

        // Follow-linked button when user overrode the linked chart's symbol.
        if ctx.linked && ctx.manual_override {
            let hint = ctx.linked_symbol.map_or_else(
                || tr!("Follow linked chart").to_owned(),
                |sym| tr!("Follow linked chart ({symbol})", symbol = sym),
            );
            if icon(bar, Icon::Link, &hint, true).clicked() {
                events.push(ChainEvent::FollowLinked);
            }
        }

        // Source selector pill (Yahoo / Alpaca / IBKR) when room permits.
        if !small && let Some(current_source) = s.source {
            let short_source = |src: DataSource| match src {
                DataSource::Yahoo => "Yahoo",
                DataSource::Alpaca => "Alpaca",
                DataSource::Ibkr => "IBKR",
                other => other.display_name(),
            };
            let src_label = short_source(current_source);
            let sw = match current_source {
                DataSource::Yahoo | DataSource::Alpaca => 78.,
                DataSource::Ibkr => 72.,
                _ => 92.,
            };
            let sr = kit::picker_trigger(bar, sw, 22., Some(src_label), "", true);
            if wants_menu(bar, &sr) {
                let sources = [DataSource::Yahoo, DataSource::Alpaca, DataSource::Ibkr];
                let labels: Vec<&str> = sources.iter().copied().map(short_source).collect();
                kit::fitted_menu(bar, &sr, egui::RectAlign::BOTTOM_START, &labels, |ui| {
                    for (src, label) in sources.into_iter().zip(&labels) {
                        if marked(ui, label, src == current_source, true) {
                            events.push(ChainEvent::SetSource(src));
                            ui.close();
                        }
                    }
                });
            }
        }

        // Rebuild cached spot / change galleys only when spot, change, or DPI changes.
        let i18n_rev = crate::i18n::revision();
        let ppp = bar.ctx().pixels_per_point().to_bits();
        let spot_fig = s.spot_price();
        let skey = (
            ppp,
            spot_fig.map(|f| f.value.to_bits()),
            s.change_pct.map(|f| f.value.to_bits()),
        );
        if self.controls_cache.spot_key != Some(skey) {
            self.controls_cache.spot_galley = spot_fig.map(|spot| {
                let spot_str = format!("${}", price(spot.value));
                kit::galley(
                    bar,
                    &spot_str,
                    size::CALLOUT,
                    kit::MEDIUM,
                    Color32::PLACEHOLDER,
                    f32::INFINITY,
                )
            });
            self.controls_cache.chg_galley = s.change_pct.map(|chg| {
                let chg_str = format!("{:+.2}%", chg.value);
                (
                    kit::galley(
                        bar,
                        &chg_str,
                        size::SUBHEADLINE,
                        kit::REGULAR,
                        Color32::PLACEHOLDER,
                        f32::INFINITY,
                    ),
                    chg.value >= 0.0,
                )
            });
            self.controls_cache.spot_key = Some(skey);
        }

        // Spot + daily change %
        if let Some(g) = &self.controls_cache.spot_galley {
            let sw = g.size().x + 6.;
            let (rect, resp) = bar.allocate_exact_size(vec2(sw, 24.), Sense::click());
            if resp.clicked() && enabled {
                self.selection.first = None;
            }
            bar.painter().galley(
                pos2(rect.left(), rect.center().y - g.size().y * 0.5),
                g.clone(),
                theme::text_primary(),
            );
            if resp.hovered() {
                resp.on_hover_text(tr!("Center on spot (C)"));
            }

            if !small && let Some((cg, up)) = &self.controls_cache.chg_galley {
                let color = if *up { theme::up() } else { theme::down() };
                let cw = cg.size().x + 4.;
                let (crect, _) = bar.allocate_exact_size(vec2(cw, 24.), Sense::hover());
                bar.painter().galley(
                    pos2(crect.left(), crect.center().y - cg.size().y * 0.5),
                    cg.clone(),
                    color,
                );
            }
        }

        if busy {
            let (_, rect) = bar.allocate_space(vec2(12., 12.));
            kit::loading::LoadingIndicator::new()
                .size(12.)
                .paint_at(bar, rect);
        }

        // Compact Expiry picker on narrow slots (< 420 pt).
        if small && s.unsupported_reason.is_none() {
            expiry_strip(bar, &mut self.selection, s, enabled);
            return;
        }

        // Width-adaptive top summary metrics (cached per expiry so switching cached expiries is O(1)).
        if let Some(exp) = &self.selection.expiry {
            let mkey = (
                i18n_rev,
                ppp,
                s.generation,
                s.revision,
                exp.day,
                spot_fig.map(|f| f.value.to_bits()),
            );
            if !self.controls_cache.metric_entries.contains_key(&mkey) {
                if self.controls_cache.metric_entries.len() >= 16 {
                    self.controls_cache.metric_entries.clear();
                }
                let mut list = Vec::with_capacity(4);
                let mut push_metric = |metric: &str| {
                    let g = kit::galley(
                        bar,
                        metric,
                        size::CAPTION,
                        kit::REGULAR,
                        Color32::PLACEHOLDER,
                        f32::INFINITY,
                    );
                    let w = g.size().x + 10.;
                    list.push((g, w));
                };
                if let Some(em) = analytics.expected_move {
                    let s = tr!(
                        "EM ±${dollars} (±{pct}%)",
                        dollars = format!("{:.2}", em.dollars),
                        pct = format!("{:.1}", em.percent)
                    );
                    push_metric(&s);
                }
                if let Some(oi) = analytics.ratios.put_call_oi {
                    push_metric(&format!("P/C OI {oi:.2}"));
                }
                if let Some(vol) = analytics.ratios.put_call_vol {
                    push_metric(&format!("P/C Vol {vol:.2}"));
                }
                if let Some(mp) = analytics.max_pain {
                    let s = tr!("Max Pain ${strike}", strike = price(mp));
                    push_metric(&s);
                }
                self.controls_cache.metric_entries.insert(mkey, list);
            }
            if let Some(metrics) = self.controls_cache.metric_entries.get(&mkey) {
                for (g, mw) in metrics {
                    if bar.available_width() < *mw + 4. {
                        break;
                    }
                    let (mrect, _) = bar.allocate_exact_size(vec2(*mw, 22.), Sense::hover());
                    bar.painter()
                        .rect_filled(mrect.shrink2(vec2(0., 2.)), 4., theme::ink(8));
                    let x = mrect.center().x - g.size().x * 0.5;
                    bar.painter().galley(
                        pos2(x, mrect.center().y - g.size().y * 0.5),
                        g.clone(),
                        theme::text_secondary(),
                    );
                }
            }
        }
    }

    fn strike_filter_field(
        &mut self,
        bar: &mut Ui,
        s: &Snapshot,
        enabled: bool,
        events: &mut Vec<ChainEvent>,
    ) {
        let width = 88.;
        let frame = kit::input_frame(false);
        let resp = frame
            .show(bar, |ui| {
                ui.set_width(width);
                ui.set_height(20.);
                ui.add_enabled(
                    enabled,
                    kit::TextEdit::singleline(&mut self.selection.filter)
                        .id(ui.scope_id().with("strike-filter"))
                        .hint_text(tr!("Strike / 135C"))
                        .font(egui::FontId::proportional(size::CAPTION))
                        .frame(egui::Frame::NONE)
                        .desired_width(width - 6.),
                )
            })
            .inner;
        if resp.changed() {
            self.selection.first = None;
        }
        if resp.lost_focus() && bar.input(|i| i.key_pressed(Key::Enter)) {
            let query = self.selection.filter.trim().to_owned();
            match parse_contract_query(&query) {
                ContractFilter::Occ(_) => {
                    events.push(ChainEvent::SetUnderlying(query));
                }
                ContractFilter::StrikeRight { strike, right } => {
                    if let Some(chain) = self.selection.expiry.as_ref().and_then(|e| s.chain(e))
                        && let Some(row) = chain
                            .rows
                            .iter()
                            .find(|r| (r.strike - strike).abs() < 1e-4)
                        && let Some(contract) = row.contract(right)
                    {
                        events.push(ChainEvent::Open(contract.clone()));
                    }
                }
                _ => {}
            }
        }
        if !self.selection.filter.is_empty()
            && icon(bar, Icon::Xmark, tr!("Clear filter"), enabled).clicked()
        {
            self.selection.filter.clear();
            self.selection.first = None;
        }
    }
}

/// Flat monochrome toggle chip (`outline` look — never blue!).
fn toggle_chip(
    ui: &mut Ui,
    cache: &mut ControlsCache,
    text: &'static str,
    active: bool,
    enabled: bool,
) -> Response {
    let key = (
        crate::i18n::revision(),
        ui.ctx().pixels_per_point().to_bits(),
        active,
        text,
    );
    let g = if let Some(cached) = cache.chip_galleys.get(&key) {
        cached.clone()
    } else {
        if cache.chip_galleys.len() >= 16 {
            cache.chip_galleys.clear();
        }
        let g = kit::galley(
            ui,
            text,
            size::SUBHEADLINE,
            if active { kit::MEDIUM } else { kit::REGULAR },
            Color32::PLACEHOLDER,
            f32::INFINITY,
        );
        cache.chip_galleys.insert(key, g.clone());
        g
    };
    let w = g.size().x + 14.;
    let (rect, response) = ui.allocate_exact_size(
        vec2(w, 24.),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let fill = if active {
        theme::selected_plate()
    } else if response.hovered() && enabled {
        theme::ink(14)
    } else {
        theme::card_fill(false)
    };
    let ink = if !enabled {
        theme::text_tertiary()
    } else if active {
        theme::on_selected_plate()
    } else {
        theme::text_secondary()
    };
    ui.painter().rect_filled(rect, 6., fill);
    ui.painter().rect_stroke(
        rect,
        6.,
        (1., theme::card_border(response.hovered() && enabled)),
        egui::StrokeKind::Inside,
    );
    let x = rect.center().x - g.size().x * 0.5;
    ui.painter()
        .galley(pos2(x, rect.center().y - g.size().y * 0.5), g, ink);
    response
}

/// Horizontal scrollable Expiry tab strip for Analysis mode (monochrome underline, subtle `W` tag
/// on weekly expiries, never blue!). Caches formatted date galleys independently of `selected.day`
/// so switching expiries does zero ICU4X date formatting and zero font shaping.
fn analysis_expiry_tabs(
    ui: &mut Ui,
    sel: &mut Selection,
    cache: &mut ControlsCache,
    s: &Snapshot,
    enabled: bool,
) {
    let Some(selected) = sel.expiry.clone() else {
        return;
    };
    let dates = s.dates(&selected.series);
    if dates.is_empty() {
        return;
    }
    let ppp = ui.ctx().pixels_per_point().to_bits();
    let mut days_hash: u64 = 0xcbf2_9ce4_8422_2325;
    for e in dates {
        days_hash ^= e.day as u64;
        days_hash = days_hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let ekey = (crate::i18n::revision(), ppp, s.today, days_hash);
    if cache.expiry_key != Some(ekey) {
        cache.expiry_tabs.clear();
        cache.expiry_tabs.reserve(dates.len());
        for e in dates {
            let weekly = is_weekly_expiry(e.day);
            let main_text = words::date_and_days(s, e);
            let galley = kit::galley(
                ui,
                &main_text,
                size::SUBHEADLINE,
                kit::REGULAR,
                Color32::PLACEHOLDER,
                f32::INFINITY,
            );
            let pill_w = galley.size().x + if weekly { 28. } else { 14. };
            cache.expiry_tabs.push(CachedExpiryTab {
                day: e.day,
                weekly,
                galley,
                pill_w,
            });
        }
        cache.expiry_key = Some(ekey);
    }
    let w_badge = match &cache.weekly_badge {
        Some((p, g)) if *p == ppp => g.clone(),
        _ => {
            let g = kit::galley(
                ui,
                "W",
                size::CAPTION - 1.0,
                kit::REGULAR,
                Color32::PLACEHOLDER,
                f32::INFINITY,
            );
            cache.weekly_badge = Some((ppp, g.clone()));
            g
        }
    };

    egui::ScrollArea::horizontal()
        .id_salt("analysis-expiry-tabs")
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.;
            for (e, tab) in dates.iter().zip(&cache.expiry_tabs) {
                let is_active = tab.day == selected.day;
                let (rect, resp) = ui.allocate_exact_size(
                    vec2(tab.pill_w, 26.),
                    if enabled { Sense::click() } else { Sense::hover() },
                );
                if resp.hovered() && !is_active && enabled {
                    ui.painter()
                        .rect_filled(rect.shrink2(vec2(1., 2.)), 4., theme::ink(10));
                }
                let ink = if is_active {
                    theme::text_primary()
                } else {
                    theme::text_secondary()
                };
                let text_rect = if tab.weekly {
                    Rect::from_min_max(rect.min, pos2(rect.right() - 18., rect.bottom()))
                } else {
                    rect
                };
                let tx = text_rect.center().x - tab.galley.size().x * 0.5;
                ui.painter().galley(
                    pos2(tx, text_rect.center().y - tab.galley.size().y * 0.5),
                    tab.galley.clone(),
                    ink,
                );
                if tab.weekly {
                    let badge = Rect::from_center_size(
                        pos2(rect.right() - 10., rect.center().y),
                        vec2(13., 13.),
                    );
                    ui.painter().rect_filled(badge, 3., theme::ink(16));
                    let bx = badge.center().x - w_badge.size().x * 0.5;
                    ui.painter().galley(
                        pos2(bx, badge.center().y - w_badge.size().y * 0.5),
                        w_badge.clone(),
                        theme::text_secondary(),
                    );
                }
                if is_active {
                    ui.painter().hline(
                        rect.shrink2(vec2(4., 0.)).x_range(),
                        rect.bottom() - 1.5,
                        (2., theme::text_primary()),
                    );
                }
                if resp.clicked() && enabled {
                    sel.select(Some(e.clone()));
                }
                if resp.hovered() {
                    expiry_hint(resp, s, e);
                }
            }
        });
}

pub(super) fn wants_menu(ui: &Ui, r: &Response) -> bool {
    r.clicked() || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(r))
}

fn expiry_strip(ui: &mut Ui, sel: &mut Selection, s: &Snapshot, enabled: bool) {
    let width = ui.available_width().clamp(35., 198.);
    let current = sel.expiry.as_ref().map(|e| {
        let full = words::expiry(s, e);
        let natural = kit::galley(
            ui,
            &full,
            size::BODY,
            kit::REGULAR,
            theme::text_primary(),
            f32::INFINITY,
        );
        if natural.size().x > width - 30. {
            words::date_and_days(s, e)
        } else {
            full
        }
    });
    let response = kit::picker_trigger(
        ui,
        width,
        24.,
        current.as_deref(),
        tr!("Expiration"),
        enabled && current.is_some(),
    );
    if enabled && current.is_some() && wants_menu(ui, &response) {
        let dates = sel
            .expiry
            .as_ref()
            .map(|e| s.dates(&e.series))
            .unwrap_or_default();
        let labels = dates
            .iter()
            .map(|e| kit::time_text::date_text(e.day * 86_400_000))
            .collect::<Vec<_>>();
        kit::fitted_menu(
            ui,
            &response,
            egui::RectAlign::BOTTOM_START,
            &labels,
            |ui| {
                menu_list(ui, 0.).show(ui, |ui| {
                    for (e, text) in dates.iter().zip(&labels) {
                        if marked(ui, text, sel.expiry.as_ref() == Some(e), true) {
                            sel.select(Some(e.clone()));
                            ui.close();
                        }
                    }
                });
            },
        );
    }
    if let Some(e) = sel.expiry.as_ref() {
        expiry_hint(response, s, e);
    }
    if ui.available_width() > 118.
        && let Some(selected) = sel.expiry.clone()
    {
        egui::ScrollArea::horizontal()
            .id_salt("dates")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show_viewport(ui, |ui, visible| {
                let width = 138.;
                let origin = ui.max_rect().min;
                let dates = s.dates(&selected.series);
                let current = dates.binary_search_by_key(&selected.day, |e| e.day).ok();
                let count = dates.len() - usize::from(current.is_some());
                let first = (visible.left() / width).floor() as usize;
                let end = (visible.right() / width).ceil() as usize;
                for slot in first..count.min(end) {
                    let index = slot + usize::from(current.is_some_and(|i| slot >= i));
                    let e = &dates[index];
                    let x = slot as f32 * width;
                    let rect = Rect::from_min_size(origin + vec2(x, 2.), vec2(width - 4., 26.));
                    let r = ui.interact(
                        rect,
                        kit::child_button_id(ui.scope_id(), e.day),
                        if enabled {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    if r.hovered() {
                        ui.painter().rect_filled(rect, 5., theme::ink(14));
                    }
                    label(
                        ui,
                        rect,
                        &words::expiry(s, e),
                        Align::Center,
                        size::CALLOUT,
                        theme::text_secondary(),
                    );
                    if r.clicked() {
                        sel.select(Some(e.clone()));
                    }
                    expiry_hint(r, s, e);
                }
                ui.set_min_size(vec2(count as f32 * width, 26.));
            });
    }
}

fn expiry_hint(r: Response, s: &Snapshot, e: &Expiry) {
    r.on_hover_ui(|ui| {
        ui.label(kit::time_text::date_text(e.day * 86_400_000));
        if is_weekly_expiry(e.day) {
            ui.label(tr!("Weekly expiration"));
        }
        if let Some(iv) = s.atm_iv(e) {
            ui.label(format!(
                "{} · {:.1}% · {}",
                tr!("Estimated IV at the nearest strike"),
                iv.value * 100.,
                clock(Some(iv.at_ms))
            ));
        }
        if let Some(em) = s.expected_move(e) {
            ui.label(tr!(
                "Expected move ±${dollars} (±{pct}%)",
                dollars = format!("{:.2}", em.dollars),
                pct = format!("{:.1}", em.percent)
            ));
        }
        let source_name = s.source.map_or("IBKR", DataSource::display_name);
        ui.label(format!("{source_name} · {}", clock(s.catalog_ms)));
    });
}

fn marked(ui: &mut Ui, label: &str, checked: bool, enabled: bool) -> bool {
    kit::menu_row(
        ui,
        kit::MenuRow {
            checked,
            enabled,
            ..kit::MenuRow::new(label)
        },
    )
    .clicked()
        && enabled
}
