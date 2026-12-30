use super::*;

#[derive(PartialEq)]
pub(super) struct Hit {
    pub contract: Arc<Contract>,
    pub active: bool,
    pub column: Option<Column>,
    pub figure: Option<Figure>,
}

enum Target {
    Link(Arc<Contract>),
    Price(Seen, bool),
}

impl Target {
    fn same(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Link(a), Self::Link(b)) => a == b,
            (Self::Price(a, builder), Self::Price(b, mode)) => builder == mode && a.unchanged(b),
            _ => false,
        }
    }
}

#[derive(Default)]
pub(super) struct Gesture {
    down: Option<Target>,
    last: Option<Arc<Contract>>,
}

impl Gesture {
    pub(super) fn interact(
        &mut self,
        response: Response,
        hit: Option<Hit>,
        s: &Snapshot,
        sel: &mut Selection,
        chain: &Chain,
        actions: &mut Vec<Action>,
    ) {
        let Some(Hit {
            contract: ref c,
            column: col,
            figure,
            ..
        }) = hit
        else {
            self.down = None;
            if response.clicked() {
                self.last = None;
            }
            return;
        };
        let qty = if col == Some(Column::Bid) { -1 } else { 1 };
        let active = !sel.paused && !matches!(s.state, State::Lost(_) | State::Asleep);
        let linked = active && col.is_none() && s.listed(c);
        let bid_ask = matches!(col, Some(Column::Bid | Column::Ask));
        let candidate = if bid_ask {
            s.seen(&Leg {
                contract: c.clone(),
                quantity: qty,
            })
        } else {
            Err(Block::Inactive)
        };
        let fits = !sel.builder || sel.basket.allows(c, qty);
        let enabled = active && fits && candidate.is_ok();
        let target = if linked {
            Some(Target::Link(c.clone()))
        } else if enabled {
            candidate
                .as_ref()
                .ok()
                .map(|v| Target::Price(v.clone(), sel.builder))
        } else {
            None
        };
        self.update(&response, target, sel, s.revision, actions);
        let response = if linked || enabled {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        };
        response.on_hover_ui(|ui| {
            ui.label(format!(
                "{} · {} · {}",
                c.local_symbol,
                words::side(c.right),
                c.expiry.series.exchange
            ));
            if let Some(col) = col {
                let text = figure.map_or_else(
                    || "—".to_owned(),
                    |f| {
                        if matches!(col, Column::Volume | Column::OpenInterest) {
                            format!("{:.0}", f.value)
                        } else {
                            number(col, f.value)
                        }
                    },
                );
                if col != Column::Time {
                    ui.label(format!(
                        "{}  {text} · {}",
                        words::column(col),
                        clock(figure.map(|f| f.at_ms))
                    ));
                } else {
                    ui.label(text);
                }
                if figure.is_some_and(|f| f.estimated) {
                    ui.label(tr!("European estimate · 4% rate · no dividends"));
                }
                if let Some(q) = s.quote(c) {
                    if q.partial_subscription && figure.is_none() {
                        ui.label(tr!(
                            "Your Interactive Brokers market data subscriptions do not include this data"
                        ));
                    }
                    if !q.active {
                        ui.label(tr!(
                            "Snapshot · {time}",
                            time = clock(figure.map(|v| v.at_ms))
                        ));
                    } else {
                        ui.label(words::feed(q.feed));
                    }
                }
                if bid_ask {
                    ui.label(match candidate {
                        Err(Block::Inactive) if matches!(s.state, State::ReadOnly(_)) => {
                            tr!("Read only")
                        }
                        Err(block) => words::reason(s, block),
                        Ok(_) if !fits => tr!("Leg limit reached"),
                        Ok(_) if !enabled => tr!("View only"),
                        Ok(_) if qty > 0 => tr!("Buy"),
                        Ok(_) => tr!("Sell"),
                    });
                }
            } else {
                ui.label(format!("IBKR · {}", clock(Some(chain.at_ms))));
                if linked {
                    ui.label(tr!("Double-click to open the contract"));
                }
                if !s.masked
                    && let Some(p) = s.positions.get(&c.id)
                {
                    let avg = p.average.map_or_else(|| "—".to_owned(), price);
                    ui.label(tr!(
                        "Position {qty} · Average {price} · Working {working}",
                        qty = p.quantity,
                        price = avg,
                        working = p.working
                    ));
                    ui.label(clock(Some(p.at_ms)));
                    if p.unprotected {
                        ui.colored_label(kit::ORANGE, tr!("Unprotected short option"));
                    }
                }
            }
        });
    }

    // One egui response covers the virtualized grid. Match the logical cell
    // throughout a press and both clicks of a double-click, even across scrolls.
    fn update(
        &mut self,
        r: &Response,
        target: Option<Target>,
        sel: &mut Selection,
        revision: u64,
        actions: &mut Vec<Action>,
    ) {
        let (down, up) = r
            .ctx
            .input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released()));
        let Some(target) = target else {
            self.down = None;
            if r.clicked() {
                self.last = None;
            }
            return;
        };
        if down {
            self.down = Some(target);
        } else if !self.down.as_ref().is_some_and(|p| p.same(&target)) {
            self.down = None;
        }
        if r.clicked() {
            let last = self.last.take();
            match self.down.take() {
                Some(Target::Link(c)) => {
                    if r.double_clicked() && last.as_ref() == Some(&c) {
                        actions.push(Action::Open(c.clone()));
                    }
                    self.last = Some(c);
                }
                Some(Target::Price(seen, true)) => {
                    sel.basket.adjust(&seen.leg.contract, seen.leg.quantity);
                    sel.edited_legs();
                }
                Some(Target::Price(mut seen, false)) => {
                    // Keep the exact value but reference the revision on release.
                    seen.revision = revision;
                    actions.push(Action::Prefill(seen));
                }
                None => {}
            }
        }
        if up {
            self.down = None;
        }
    }
}
