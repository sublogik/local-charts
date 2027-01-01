use super::*;

#[derive(Clone, PartialEq, Eq)]
struct StatusKey {
    i18n_rev: u64,
    ppp: u32,
    mode: PanelMode,
    source: Option<DataSource>,
    spot_feed: Feed,
    paused: bool,
    idle: bool,
    closed_last_only: bool,
    rotating_since_ms: Option<i64>,
    open: usize,
    granted: usize,
    wide: bool,
    font_bits: u32,
    max_w_bits: u32,
}

pub(super) struct StatusGalleyCache {
    key: StatusKey,
    galley: Arc<egui::Galley>,
    full_text: String,
}

impl OptionChain {
    /// Describe only the lines belonging to this view, including offscreen
    /// legs while their prices contribute to the strategy. The underlying
    /// can have a different subscription from the options.
    pub(in crate::ui::panel::options) fn line_status(
        &mut self,
        ui: &mut Ui,
        room: Rect,
        s: &Snapshot,
        analytics: ChainAnalytics,
    ) {
        let idle = matches!(s.state, State::Asleep | State::Lost(_));
        let closed_last_only = s.mode == PanelMode::Analysis
            && !self.selection.paused
            && !idle
            && analytics.closed_market_last_only;

        let feeds = [
            Feed::DelayedFrozen,
            Feed::Delayed,
            Feed::Frozen,
            Feed::Unknown,
        ];
        let mut counts = [0; 4];
        if !idle && !self.selection.paused && s.mode == PanelMode::Broker {
            for contract in &self.demand.quotes {
                if let Some(q) = s.quote(contract)
                    && let Some(i) = feeds.iter().position(|f| *f == q.feed)
                {
                    counts[i] += 1;
                }
            }
        }
        let first = counts.iter().position(|n| *n > 0);
        let (line, font) = if let Some(i) = first {
            let (warning, budget) = room.split_top_bottom_at_y(room.center().y);
            label(
                ui,
                warning,
                words::feed(feeds[i]),
                Align::Max,
                size::CAPTION,
                kit::ORANGE,
            );
            (budget, size::CAPTION)
        } else {
            (room, size::SUBHEADLINE)
        };

        let wide = room.width() > 160. || (!closed_last_only && room.width() > 113.);
        let draw_font = if closed_last_only { size::CAPTION } else { font };
        let max_w = if closed_last_only {
            (line.width() - 10.).max(0.)
        } else {
            line.width().max(0.)
        };
        let key = StatusKey {
            i18n_rev: crate::i18n::revision(),
            ppp: ui.ctx().pixels_per_point().to_bits(),
            mode: s.mode,
            source: s.source,
            spot_feed: s.spot_feed,
            paused: self.selection.paused,
            idle,
            closed_last_only,
            rotating_since_ms: s.lines.rotating_since_ms,
            open: s.lines.open,
            granted: s.lines.granted,
            wide,
            font_bits: draw_font.to_bits(),
            max_w_bits: max_w.round().to_bits(),
        };
        let cache_hit = self
            .controls_cache
            .status_cache
            .as_ref()
            .is_some_and(|c| c.key == key);
        if !cache_hit {
            let full_text = if self.selection.paused {
                tr!("Paused · lines freed").to_owned()
            } else if idle {
                "—".to_owned()
            } else if closed_last_only {
                tr!("Market closed · Last prices").to_owned()
            } else if s.mode == PanelMode::Analysis && s.source != Some(DataSource::Ibkr) {
                let src = s.source.map_or("Yahoo", DataSource::display_name);
                format!("{src} · {}", words::feed(s.spot_feed))
            } else if let Some(at) = s.lines.rotating_since_ms {
                tr!("Rotating · {time}", time = clock(Some(at)))
            } else {
                tr!(
                    "Lines {open}/{limit}",
                    open = s.lines.open,
                    limit = s.lines.granted
                )
            };
            let short_source = |src: DataSource| match src {
                DataSource::Yahoo => "Yahoo",
                DataSource::Alpaca => "Alpaca",
                DataSource::Ibkr => "IBKR",
                other => other.display_name(),
            };
            let shown_owned;
            let shown: &str = if wide {
                &full_text
            } else {
                shown_owned = if self.selection.paused {
                    tr!("Paused").to_owned()
                } else if idle {
                    "—".to_owned()
                } else if closed_last_only {
                    tr!("Market closed").to_owned()
                } else if s.mode == PanelMode::Analysis && s.source != Some(DataSource::Ibkr) {
                    s.source.map_or("Yahoo", short_source).to_owned()
                } else {
                    format!(
                        "{}{}/{}",
                        if s.lines.rotating_since_ms.is_some() {
                            "↻ "
                        } else {
                            ""
                        },
                        s.lines.open,
                        s.lines.granted
                    )
                };
                &shown_owned
            };
            let galley = kit::galley_fitted(
                ui,
                shown,
                draw_font,
                kit::REGULAR,
                Color32::PLACEHOLDER,
                max_w,
            );
            self.controls_cache.status_cache = Some(StatusGalleyCache {
                key,
                galley,
                full_text,
            });
        }
        let cached = self.controls_cache.status_cache.as_ref().unwrap();
        if room.width() >= 40. {
            let g = &cached.galley;
            if closed_last_only {
                let pill_w = (g.size().x + 12.).min(line.width());
                let pill_rect = Rect::from_min_size(
                    pos2(line.right() - pill_w, line.center().y - 9.),
                    vec2(pill_w, 18.),
                );
                ui.painter()
                    .rect_filled(pill_rect, 4., theme::ink(10));
                ui.painter().rect_stroke(
                    pill_rect,
                    4.,
                    (1., theme::card_border(false)),
                    egui::StrokeKind::Inside,
                );
                let x = pill_rect.center().x - g.size().x * 0.5;
                ui.painter().galley(
                    pos2(x, pill_rect.center().y - g.size().y * 0.5),
                    g.clone(),
                    theme::text_secondary(),
                );
            } else {
                let x = line.right() - g.size().x;
                ui.painter().galley(
                    pos2(x, line.center().y - g.size().y * 0.5),
                    g.clone(),
                    theme::text_secondary(),
                );
            }
        }
        let resp = ui.interact(room, ui.scope_id().with("lines"), Sense::hover());
        if resp.hovered() {
            let full_text = cached.full_text.clone();
            resp.on_hover_ui(|ui| {
                ui.label(&full_text);
                if closed_last_only {
                    ui.label(tr!(
                        "Bid and ask quotes are unavailable while the market is closed. IV, Greeks, and payoff estimates use the last or closing price."
                    ));
                }
                for (feed, n) in feeds.into_iter().zip(counts) {
                    if n > 0 {
                        ui.label(format!("{}  ·  {n}", words::feed(feed)));
                    }
                }
            });
        }
    }
}

pub(super) fn notice(
    ui: &mut Ui,
    s: &Snapshot,
    area: &mut Rect,
    paused: bool,
    actions: &mut Vec<Action>,
) {
    let lost = matches!(s.state, State::Lost(_));
    let stamp = clock(s.confirmed_ms);
    let market = || {
        if s.needs_opra {
            Some(
                tr!("Live US options require OPRA (USD 1.50/month) and underlying data.")
                    .to_owned(),
            )
        } else if s.mode == PanelMode::Broker
            && s.spot_price().is_some()
            && s.spot_feed != Feed::Live
        {
            Some(format!(
                "{} · {} · {}",
                s.underlying.symbol,
                words::feed(s.spot_feed),
                clock(s.spot_price().map(|p| p.at_ms))
            ))
        } else {
            None
        }
    };
    let message = match &s.state {
        State::Lost(reason) => tr!(
            "Connection lost · {reason} · {time}",
            reason = reason,
            time = stamp
        ),
        _ if paused => tr!("Paused · lines freed · {time}", time = stamp),
        State::ReadOnly(reason) => {
            let access = tr!("Read only · {reason}", reason = reason);
            match market() {
                Some(data) => format!("{access}  ·  {data}"),
                None => access,
            }
        }
        State::Asleep => tr!("Snapshot · {time}", time = stamp),
        _ => match market() {
            Some(data) => data,
            None => return,
        },
    };
    let band = take(area, 26.);
    let color = if lost {
        kit::RED
    } else if paused || s.state == State::Asleep {
        theme::text_secondary()
    } else {
        kit::ORANGE
    };
    ui.painter()
        .rect_filled(band, 0., theme::with_alpha(color, 0.09));
    let mut text = band.shrink2(vec2(6., 0.));
    if lost {
        let w = kit::push_button_width(ui, None, tr!("Reconnect")).min(text.width() * 0.45);
        let mut button = strip(
            ui,
            Rect::from_min_max(pos2(text.right() - w, text.top()), text.max),
            "retry",
        );
        if kit::push_button(&mut button, None, tr!("Reconnect"), true).clicked() {
            actions.push(Action::Reconnect);
        }
        text.max.x -= w + 6.;
    }
    let layout =
        |value: &str| kit::paragraph(ui, value, size::CAPTION, kit::REGULAR, color, text.width());
    let mut wrapped = layout(&message);
    // A long broker reason belongs in the tooltip if it would push out
    // the last confirmed time or the separate market data warning.
    let compact = if wrapped.rows.len() > 2 {
        match &s.state {
            State::ReadOnly(_) if !paused => {
                market().map(|data| format!("{}  ·  {data}", tr!("Read only")))
            }
            State::Lost(_) => Some(format!("{}  ·  {stamp}", tr!("Disconnected"))),
            _ => None,
        }
    } else {
        None
    };
    if let Some(summary) = &compact {
        wrapped = layout(summary);
    }
    if wrapped.rows.len() == 2 && wrapped.size().y <= band.height() {
        ui.painter().galley(
            pos2(text.left(), band.center().y - wrapped.size().y * 0.5),
            wrapped,
            color,
        );
    } else {
        label(
            ui,
            text,
            compact.as_deref().unwrap_or(&message),
            Align::Min,
            size::SUBHEADLINE,
            color,
        );
    }
    ui.interact(text, ui.scope_id().with("status"), Sense::hover())
        .on_hover_text(message);
}
