use super::*;
use std::cmp::Ordering;
use std::collections::VecDeque;
use std::sync::Arc;

const ROW: f32 = 21.;

pub(super) struct Settings {
    filter: Filter,
    big: u64,
    sweeps: bool,
    day: bool,
    scroll: Scroll,
    paused: Option<u64>,
    before: Option<u64>,
    /// Id of the first row actually shown, even with a filter and scroll offset.
    anchor: Option<u64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            filter: Filter::default(),
            big: 1000,
            sweeps: true,
            day: true,
            scroll: Scroll::default(),
            paused: None,
            before: None,
            anchor: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Sales {
    pub settings: Settings,
    pub(super) ticket: Ticket,
    matching: VecDeque<u64>,
    oldest: Option<u64>,
    requested: Option<u64>,
    indexed: Option<(u64, Filter)>,
    /// Only the visible rows survive an eviction while the person is reading them.
    frozen: Vec<Print>,
    custom: String,
    threshold: String,
}

impl Sales {
    pub fn reset(&mut self) {
        self.ticket.clear();
        self.indexed = None;
        self.resume();
    }

    fn resume(&mut self) {
        self.settings.paused = None;
        self.settings.before = None;
        self.settings.anchor = None;
        self.requested = None;
        self.settings.scroll = Scroll::default();
        self.frozen.clear();
    }

    fn pause(&mut self, m: &Market) {
        self.settings.paused = Some(m.tape.newest());
        self.frozen.clear();
    }

    fn earlier(&mut self, before: u64, m: &Market, actions: &mut Vec<Action>) {
        self.settings.paused.get_or_insert(m.tape.newest());
        self.settings.before = Some(before);
        self.settings.scroll = Scroll::default();
        self.settings.anchor = None;
        self.frozen.clear();
        self.requested = Some(before);
        actions.push(Action::Earlier {
            contract: m.contract.clone(),
            before,
        });
    }

    fn index(&mut self, m: &Market) {
        let tape = &m.tape;
        let end = self
            .settings
            .paused
            .unwrap_or(tape.newest())
            .min(tape.newest());
        let filter = self.settings.filter;
        if self.indexed == Some((end, filter)) {
            return;
        }
        let oldest = tape.newest() - tape.len() as u64;
        self.oldest = tape.iter().next().map(|p| p.id);
        let from = if let Some((old, f)) = self.indexed
            && filter == f
            && (oldest..=end).contains(&old)
        {
            while self.matching.front().is_some_and(|id| *id <= oldest) {
                self.matching.pop_front();
            }
            old
        } else {
            self.matching.clear();
            oldest
        };
        for i in from..end {
            if let Some(row) = tape.get(i + 1)
                && filter.matches(&row.trade, &m.contract)
            {
                self.matching.push_back(row.id);
            }
        }
        self.indexed = Some((end, filter));
    }

    fn header(&mut self, ui: &Ui, mut head: Rect, s: &Snapshot<'_>, toggle: bool) {
        let m = s.market;
        let small = head.width() < 420.
            || (head.width() < 520.
                && (self.settings.paused.is_some()
                    || matches!(
                        m.sales_feed,
                        SalesFeed::Cooldown { .. } | SalesFeed::Unavailable
                    )));
        let settings = icon(
            ui,
            right(&mut head, 26.),
            "settings",
            Icon::Sliders,
            tr!("Settings"),
            Ink::Soft,
        );
        let labels = [
            tr!("Highlight sweeps"),
            tr!("Day volume"),
            tr!("Large trade size"),
        ];
        editor_menu(ui, &settings, egui::RectAlign::BOTTOM_END, &labels, |ui| {
            if check(ui, labels[0], self.settings.sweeps) {
                self.settings.sweeps = !self.settings.sweeps;
            }
            if check(ui, labels[1], self.settings.day) {
                self.settings.day = !self.settings.day;
            }
            kit::menu_separator(ui);
            kit::menu_heading(ui, labels[2]);
            if self.threshold.is_empty() && !ui.ctx().egui_wants_keyboard_input() {
                self.threshold = self.settings.big.to_string();
            }
            if let Some(n) = number(ui, "threshold", &mut self.threshold, true) {
                self.settings.big = n;
            }
        });
        let paused = self.settings.paused;
        let pause = if let Some(id) = paused {
            let n = m.tape.newest().saturating_sub(id);
            let text = tr!("Paused · +{count} new", count = n);
            button(
                ui,
                right(&mut head, if small { 90. } else { 126. }),
                "resume",
                &text,
                Ink::Warning,
                true,
            )
            .on_hover_text(tr!("Jump to latest"))
        } else {
            icon(
                ui,
                right(&mut head, 28.),
                "pause",
                Icon::PauseFill,
                tr!("Pause"),
                Ink::Normal,
            )
        };
        if pause.clicked() || toggle {
            if paused.is_some() {
                self.resume();
            } else {
                self.pause(m);
            }
        }
        let before = self.settings.filter;
        if !small
            && m.contract.tape() != TapeCode::Other
            && button(
                ui,
                right(&mut head, 64.),
                "odd",
                tr!("Odd lots"),
                if !before.hide_odd {
                    Ink::Normal
                } else {
                    Ink::Soft
                },
                true,
            )
            .clicked()
        {
            self.settings.filter.hide_odd = !before.hide_odd;
        }
        let minimum = if small {
            icon(
                ui,
                right(&mut head, 26.),
                "filter",
                Icon::Filter,
                tr!("Min size"),
                if before == Filter::default() {
                    Ink::Soft
                } else {
                    Ink::Warning
                },
            )
        } else {
            let text = if before.minimum == 0 {
                tr!("All").to_owned()
            } else if before.notional {
                format!("≥{} {}", before.minimum, m.contract.currency)
            } else {
                format!("≥{}", before.minimum)
            };
            button(
                ui,
                right(&mut head, 84.),
                "filter",
                &text,
                Ink::Normal,
                true,
            )
        };
        let notional = format!("≥50 000 {}", m.contract.currency);
        let labels = [
            tr!("All"),
            "≥100",
            "≥500",
            "≥1 000",
            &notional,
            tr!("Odd lots"),
            tr!("Min size"),
        ];
        editor_menu(ui, &minimum, egui::RectAlign::BOTTOM_END, &labels, |ui| {
            let f = &mut self.settings.filter;
            for (i, n) in [0, 100, 500, 1000, 50000].into_iter().enumerate() {
                if check(ui, labels[i], f.minimum == n && f.notional == (i == 4)) {
                    f.minimum = n;
                    f.notional = i == 4;
                    self.custom.clear();
                    ui.close();
                }
            }
            if m.contract.tape() != TapeCode::Other && check(ui, labels[5], !f.hide_odd) {
                f.hide_odd = !f.hide_odd;
            }
            kit::menu_separator(ui);
            kit::menu_heading(ui, labels[6]);
            if let Some(n) = number(ui, "size", &mut self.custom, false) {
                f.minimum = n;
                f.notional = false;
            }
        });
        if self.settings.filter != before {
            self.settings.anchor = None;
            self.settings.scroll = Scroll::default();
            self.frozen.clear();
        }
        let feed = if m.catching_up {
            tr!("Updating").to_owned()
        } else {
            match m.sales_feed {
                SalesFeed::Live if m.sales_at.is_none() && !m.tape.is_empty() => tr!(
                    "Snapshot · {time}",
                    time = clock(s.market_time(Page::TimeAndSales).unwrap_or(0))
                ),
                SalesFeed::Live => tr!("Live ticks").to_owned(),
                SalesFeed::Volume => "RTVolume".to_owned(),
                SalesFeed::Options => tr!("Option trades · 15 s").to_owned(),
                SalesFeed::Cooldown { until } => tr!(
                    "Waiting · {secs}s IBKR cooldown",
                    secs = until.saturating_sub(s.now).max(0).saturating_add(999) / 1000
                ),
                SalesFeed::Unavailable => match m.sales_error {
                    Some(FeedError::Refused(code)) => {
                        tr!("Trade data unavailable · IBKR {code}", code = code)
                    }
                    _ => tr!("Unavailable").to_owned(),
                },
            }
        };
        if s.state == State::Loading && m.sales_error.is_none() {
            spinner(ui, take(&mut head, 24.));
        }
        let symbol_width = match m.contract.product {
            Product::Option { .. } => 132_f32,
            _ if small || matches!(m.sales_feed, SalesFeed::Cooldown { .. }) => 78.,
            _ => 116.,
        };
        let w = symbol_width.min(head.width() * 0.55);
        symbol_label(ui, take(&mut head, w), m, kit::size::HEADLINE);
        label(
            ui,
            head,
            &feed,
            if matches!(m.sales_feed, SalesFeed::Live) {
                Ink::Soft
            } else {
                Ink::Warning
            },
            Align2::LEFT_CENTER,
            SMALL,
        );
        let tip = match m.sales_feed {
            SalesFeed::Volume if m.sales_error.is_some() => {
                tr!("Tick stream unavailable · RTVolume has no venue or conditions")
            }
            SalesFeed::Volume => tr!("IBKR tick limit · RTVolume has no venue or conditions"),
            SalesFeed::Options => {
                tr!("IBKR has no live option ticks. Recent trades refresh every 15 seconds.")
            }
            _ => &feed,
        };
        ui.interact(head, ui.scope_id().with("feed"), Sense::hover())
            .on_hover_text(tip);
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        mut area: Rect,
        s: &Snapshot<'_>,
        cells: &mut Cells,
        actions: &mut Vec<Action>,
    ) {
        let m = s.market;
        let toggle = key(ui, area, Key::Space);
        self.header(ui, band(&mut area, 28.), s, toggle);
        let columns = Columns::new(band(&mut area, 22.), self.settings.day);
        columns.header(ui, cells);
        self.index(m);
        let readable = matches!(s.state, State::Ready | State::ReadOnly(_));
        // The worker can have restored just the most recent disk page after
        // sleep. Continue at the saved visible trade, never at a shifted offset.
        if readable
            && self.settings.before.is_none()
            && self.frozen.is_empty()
            && let Some(top) = self.settings.anchor.or(self.settings.paused)
            && top != 0
            && m.tape.get(top).is_none()
            && let Some(before) = top.checked_add(1)
        {
            self.earlier(before, m, actions);
            return;
        }
        let archive = if let Some(before) = self.settings.before {
            let reply = s
                .earlier
                .filter(|p| p.contract == &m.contract && p.before == before);
            match reply {
                Some(ArchivePage {
                    rows: Some(rows), ..
                }) if Print::page(rows, before) => Some(rows),
                Some(_) => {
                    let retry = area.with_max_y(area.top() + 28.);
                    if button(ui, retry, "retry", tr!("Retry"), Ink::Normal, readable).clicked()
                        && readable
                    {
                        self.earlier(before, m, actions);
                    }
                    return;
                }
                None => {
                    if readable && self.requested != Some(before) {
                        self.requested = Some(before);
                        actions.push(Action::Earlier {
                            contract: m.contract.clone(),
                            before,
                        });
                    }
                    kit::loading::message(ui, area, tr!("Loading…"));
                    return;
                }
            }
        } else {
            None
        };
        let first = match archive {
            Some(rows) => rows.last().map(|p| p.id),
            None => self.oldest,
        };
        let matches = |p: &&Print| self.settings.filter.matches(&p.trade, &m.contract);
        let len = archive.map_or(self.matching.len(), |rows| {
            rows.iter().filter(matches).count()
        });
        let mut capacity = (area.height() / ROW) as usize;
        if let Some(before) = first
            && before > 1
            && self.settings.scroll.first + capacity >= len
            && capacity > 1
        {
            let r = area.with_min_y(area.bottom() - 24.);
            area.set_bottom(r.top());
            capacity = (area.height() / ROW) as usize;
            if button(ui, r, "older", tr!("Earlier trades"), Ink::Normal, readable).clicked()
                && readable
            {
                self.earlier(before, m, actions);
                return;
            }
        }
        let changed = self.settings.scroll.adjust(ui, area, ROW, len, capacity);
        if changed {
            self.settings.paused.get_or_insert(m.tape.newest());
            self.frozen.clear();
        }
        let offset = self.settings.scroll.first;
        if self.settings.paused.is_some()
            && self.frozen.len() < capacity.min(len.saturating_sub(offset))
        {
            self.frozen.clear();
            if let Some(page) = archive {
                self.frozen.extend(
                    page.iter()
                        .filter(matches)
                        .skip(offset)
                        .take(capacity)
                        .cloned(),
                );
            } else {
                let mut visible = self.matching.iter().rev().skip(offset).take(capacity);
                let top = visible.clone().next().copied();
                if readable
                    && let Some(before) = top.and_then(|id| id.checked_add(1))
                    && visible.clone().any(|&id| m.tape.get(id).is_none())
                {
                    self.earlier(before, m, actions);
                    return;
                }
                self.frozen
                    .extend(visible.by_ref().filter_map(|&id| m.tape.get(id).cloned()));
            }
        }
        self.settings.anchor = self.frozen.first().map(|p| p.id);
        let mut shown = 0;
        for i in 0..capacity {
            let p = if self.settings.paused.is_some() {
                self.frozen.get(i)
            } else {
                self.matching
                    .iter()
                    .rev()
                    .nth(offset + i)
                    .and_then(|&id| m.tape.get(id))
            };
            let Some(p) = p else {
                break;
            };
            let r = band(&mut area, ROW);
            columns.row(
                ui,
                r,
                s,
                p,
                &self.settings,
                cells,
                &mut self.ticket,
                actions,
            );
            shown += 1;
        }
        if shown == 0 {
            center(
                ui,
                area,
                if m.tape.is_empty()
                    && m.sales_feed == SalesFeed::Unavailable
                    && m.sales_error.is_some()
                {
                    tr!("Market data unavailable")
                } else if m.tape.is_empty() {
                    tr!("Waiting for trades")
                } else {
                    tr!("No matching trades")
                },
                Ink::Soft,
            );
        }
    }
}

fn number(ui: &mut Ui, key: &str, text: &mut String, positive: bool) -> Option<u64> {
    let response = ui.add(
        kit::TextEdit::singleline(text)
            .hint_text(if positive {
                tr!("Large trade size")
            } else {
                tr!("Min size")
            })
            .id_salt(key)
            .desired_width(ui.available_width()),
    );
    // Never accept the first few digits of a paste as the whole threshold.
    let value = if text.is_empty() && !positive {
        Some(0)
    } else {
        text.parse::<u64>()
            .ok()
            .filter(|&n| (!positive || n != 0) && text.bytes().all(|b| b.is_ascii_digit()))
    };
    if !text.is_empty() && value.is_none() {
        invalid_number(
            ui,
            if positive {
                tr!("Enter a positive whole number")
            } else {
                tr!("Enter a whole number")
            },
        );
    }
    response.changed().then_some(value).flatten()
}

struct Columns {
    header: Rect,
    cells: [Rect; 7],
}

impl Columns {
    fn new(header: Rect, day: bool) -> Self {
        let small = header.width() < 420.;
        let weights = [
            62.,
            78.,
            62.,
            52.,
            20.,
            if small { 0. } else { 42. },
            if small || !day { 0. } else { 74. },
        ];
        let scale = header.width() / weights.iter().sum::<f32>();
        let mut rest = header;
        Self {
            header,
            cells: weights.map(|w| take(&mut rest, w * scale)),
        }
    }

    fn header(&self, ui: &Ui, cells: &mut Cells) {
        for (i, title) in [
            tr!("Time"),
            tr!("Price"),
            tr!("Size"),
            tr!("Venue"),
            "",
            tr!("Cond."),
            tr!("Day volume"),
        ]
        .into_iter()
        .enumerate()
        {
            cells.put(
                ui,
                self.cells[i],
                Value::Mark(title),
                Ink::Soft,
                if i == 3 || i == 5 {
                    Align2::CENTER_CENTER
                } else {
                    Align2::RIGHT_CENTER
                },
                SMALL,
            );
        }
        rule(ui, self.header);
    }

    fn row(
        &self,
        ui: &Ui,
        r: Rect,
        s: &Snapshot<'_>,
        p: &Print,
        settings: &Settings,
        cells: &mut Cells,
        ticket: &mut Ticket,
        actions: &mut Vec<Action>,
    ) {
        let cols = self
            .cells
            .map(|col| col.with_min_y(r.top()).with_max_y(r.bottom()));
        let t = &p.trade;
        let code = s.market.contract.tape();
        let has = |condition| {
            t.conditions
                .chars()
                .any(|c| code.condition(c) == Some(condition))
        };
        let odd = has(Condition::Odd);
        let sweep = matches!(p.mark(), Mark::Above | Mark::Below) || has(Condition::Sweep);
        let marked = (settings.sweeps && sweep) || t.size >= settings.big as f64;
        let ink = match p.mark() {
            Mark::Above | Mark::Ask => Ink::Buy,
            Mark::Bid | Mark::Below => Ink::Sell,
            _ => {
                if odd {
                    Ink::Soft
                } else {
                    Ink::Normal
                }
            }
        };
        let response = ui.interact(
            r,
            ui.scope_id().with(("print", p.id, t.price, t.at)),
            Sense::click(),
        );
        if marked || response.hovered() {
            ui.painter().rect_filled(
                r,
                0.,
                theme::with_alpha(ink.tint(), if marked { 0.14 } else { 0.06 }),
            );
        }
        cells.emphasis(marked, odd);
        let quiet = if odd { Ink::Soft } else { Ink::Normal };
        cells.put(
            ui,
            cols[0],
            Value::Time(t.at),
            Ink::Soft,
            Align2::RIGHT_CENTER,
            SMALL,
        );
        cells.put(
            ui,
            cols[1],
            Value::Price(t.price, 2),
            ink,
            Align2::RIGHT_CENTER,
            BODY,
        );
        cells.size(ui, cols[2], t.size, if marked { ink } else { quiet });
        cells.put(
            ui,
            cols[3],
            Value::Code(Arc::clone(&t.venue)),
            quiet,
            Align2::CENTER_CENTER,
            SMALL,
        );
        let (mark, tone) = match p.direction {
            Ordering::Less => ("▼", Ink::Sell),
            Ordering::Greater => ("▲", Ink::Buy),
            Ordering::Equal if marked => ("◆", ink),
            _ => ("", Ink::Soft),
        };
        let compact_odd = odd && cols[5].width() <= 0.;
        if odd {
            let chip = if compact_odd { cols[4] } else { cols[5] };
            ui.painter()
                .rect_filled(chip.shrink2(vec2(2., 3.)), 2., theme::selected_tint(false));
        }
        cells.put(
            ui,
            cols[4],
            Value::Mark(if compact_odd { "I" } else { mark }),
            tone,
            Align2::CENTER_CENTER,
            SMALL,
        );
        if cols[5].width() > 0. {
            cells.put(
                ui,
                cols[5],
                Value::Code(t.conditions.clone()),
                if odd { Ink::Warning } else { Ink::Soft },
                Align2::CENTER_CENTER,
                SMALL,
            );
        }
        if cols[6].width() > 0. {
            let value = p.day_volume.map_or(Value::Mark("—"), |v| {
                Value::Day(v.value.into(), p.estimated)
            });
            cells.put(ui, cols[6], value, Ink::Soft, Align2::RIGHT_CENTER, SMALL);
        }
        cells.emphasis(false, false);
        ticket.row(ui, &response, s, t.price, t.at, actions);
        if response.hovered() {
            response.on_hover_text(detail(p, &s.market.contract));
        }
    }
}

fn detail(p: &Print, c: &Contract) -> String {
    let t = &p.trade;
    let local =
        t.at.saturating_add(crate::service::system::timezone::local_utc_offset_secs(t.at) * 1000);
    let mut lines = vec![
        format!(
            "{}  ×  {}  ·  {}  ·  {} {}",
            price(t.price, 2),
            t.size,
            t.venue,
            kit::time_text::date_text(local),
            clock(t.at)
        ),
        format!("{:.2} {}", c.notional(t.price, t.size), c.currency),
    ];
    if let Some(q) = p.quote {
        lines.push(tr!(
            "Sampled bid {bid} · ask {ask}",
            bid = price(q.bid.value, 2),
            ask = price(q.ask.value, 2)
        ));
        lines.push(format!("{} / {}", clock(q.bid.at), clock(q.ask.at)));
    }
    if let Some(v) = p.day_volume {
        lines.push(format!(
            "{}  {}{} · {}",
            tr!("Day volume"),
            if p.estimated { "≈" } else { "" },
            v.value,
            clock(v.at)
        ));
    }
    for ch in t.conditions.chars().filter(|c| !c.is_whitespace()) {
        let meaning = match c.tape().condition(ch) {
            Some(Condition::Average) => tr!("Average price"),
            Some(Condition::Odd) => tr!("Odd lot"),
            Some(Condition::Sweep) => tr!("Intermarket sweep"),
            Some(Condition::Bunched) => tr!("Bunched trade"),
            Some(Condition::Extended) => tr!("Extended hours"),
            Some(Condition::Derivative) => tr!("Derivatively priced"),
            None => "",
        };
        lines.push(format!("{ch}  {meaning}"));
    }
    if t.past_limit {
        lines.push(tr!("Past limit").to_owned());
    }
    if t.unreported {
        lines.push(tr!("Unreported").to_owned());
    }
    lines.join("\n")
}
