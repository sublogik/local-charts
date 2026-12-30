use super::*;
pub(super) fn duration(ui: &mut Ui, s: &Snapshot, d: &mut Draft) {
    if !d.existing {
        let route = s.market.routes.get(d.route);
        let mut allowed = Vec::new();
        if let Some(route) = route {
            for &(kind, tif, session) in route.choices.iter() {
                if kind == d.fields.kind
                    && session == d.session
                    && s.market.allows(route, kind, tif, session).is_ok()
                    && !allowed.contains(&tif)
                    && !matches!(tif,Tif::Gtd(end) if end<=s.now)
                {
                    allowed.push(tif);
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr!("Time in force"));
            primary(ui, &mut d.tif, &[Tif::Day, Tif::Gtc], &allowed, |v| {
                labels::duration(s, v)
            });
        });
        if matches!(d.tif, Tif::Gtd(_)) {
            caption(ui, &labels::duration(s, d.tif));
        }
    }
    let proof = s.market.proof;
    let c = &s.market.contract;
    let stock = c.product == Product::Stock && c.listing == Listing::Us;
    let sessions = [
        Session::Regular,
        Session::Extended,
        Session::EarlyAndDay,
        Session::AllWeek,
    ];
    for session in sessions {
        if session == Session::EarlyAndDay && !stock {
            continue;
        }
        if session == Session::AllWeek && !stock {
            continue;
        }
        let window = s.market.window(session, s.now);
        let supported = match session {
            Session::EarlyAndDay => proof.early,
            Session::AllWeek => proof.early && proof.weekend,
            Session::Extended => c.product != Product::Option,
            Session::Regular => true,
        };
        let selected = d.session == session;
        ui.horizontal(|ui| {
            let width = ui.available_width();
            let name = labels::session(session);
            let response = button(
                ui,
                name,
                width * 0.35,
                selected.then_some(theme::text_primary()),
                supported && window.is_ok(),
            );
            if response.clicked() {
                d.session = session;
            }
            let info = if !supported && session == Session::AllWeek {
                issue(Issue::Weekend).to_owned()
            } else if supported && let Ok(w) = window {
                let range = labels::hours(s, w);
                let width = kit::galley(
                    ui,
                    &range,
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                    f32::INFINITY,
                )
                .size()
                .x;
                if width > ui.available_width() {
                    range.replace(" – ", "\n– ")
                } else {
                    range
                }
            } else {
                issue(Issue::Session).to_owned()
            };
            ui.allocate_ui(vec2(ui.available_width(), 23.), |ui| caption(ui, &info));
        });
    }
    caption(
        ui,
        match d.session {
            Session::Regular => tr!("Exchange hours only"),
            Session::Extended => tr!("Includes overnight trading, excluding the early session."),
            Session::EarlyAndDay => tr!("Includes the early session. Limit orders only."),
            Session::AllWeek => tr!("Includes weekends. Limit orders only."),
        },
    );
}

/// Keep common choices visible. The extra list can only contain combinations
/// offered by this route for this contract and the selected session.
fn primary<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    main: &[T],
    allowed: &[T],
    label: impl Fn(T) -> String,
) {
    let rest = allowed
        .iter()
        .copied()
        .filter(|v| !main.contains(v))
        .collect::<Vec<_>>();
    let labels = rest.iter().map(|v| label(*v)).collect::<Vec<_>>();
    let selected = rest.iter().position(|v| v == value);
    let title = selected.map_or(tr!("More"), |i| labels[i].as_str());
    let trigger = format!("{title} ▾");
    // The duration row already contains the Time in force caption.
    let room = ui.available_size_before_wrap().x;
    let gap = ui.spacing().item_spacing.x;
    let share = |n: usize| ((room + gap) / n as f32 - gap).floor().max(1.);
    // Preserve a readable selected type or duration, even with a long translation.
    // A full-width trigger wraps below the common choices in a narrow ticket.
    let below = selected.is_some()
        && kit::galley(
            ui,
            &trigger,
            kit::size::SUBHEADLINE,
            kit::MEDIUM,
            Color32::PLACEHOLDER,
            f32::INFINITY,
        )
        .size()
        .x + 6.
            > share(main.len() + 1);
    let w = share(main.len() + usize::from(!rest.is_empty() && !below));
    for &v in main {
        let t = label(v);
        let tint = (*value == v).then_some(theme::text_primary());
        if button(ui, &t, w, tint, allowed.contains(&v))
            .on_hover_text(t)
            .clicked()
        {
            *value = v;
        }
    }
    if !rest.is_empty() {
        let response = button(
            ui,
            &trigger,
            if below { ui.max_rect().width() } else { w },
            selected.map(|_| theme::text_primary()),
            true,
        )
        .on_hover_text(title);
        kit::fitted_menu(ui, &response, egui::RectAlign::BOTTOM_END, &labels, |ui| {
            for (v, text) in rest.iter().zip(&labels) {
                if kit::menu_row(
                    ui,
                    kit::MenuRow {
                        checked: v == value,
                        ..kit::MenuRow::new(text)
                    },
                )
                .clicked()
                {
                    *value = *v;
                    ui.close();
                }
            }
        });
    }
}

pub(super) fn order_kind(ui: &mut Ui, s: &Snapshot, d: &mut Draft, route: &Route) {
    let mut kinds = vec![];
    for &(k, t, session) in route.choices.iter() {
        if !kinds.contains(&k)
            && session == d.session
            && s.market.allows(route, k, t, session).is_ok()
        {
            kinds.push(k);
        }
    }
    ui.horizontal_wrapped(|ui| {
        primary(
            ui,
            &mut d.fields.kind,
            &[Kind::Limit, Kind::Market, Kind::Stop, Kind::StopLimit],
            &kinds,
            |v| labels::kind(v).into(),
        );
    });
    if !kinds.contains(&d.fields.kind) {
        if d.fields.kind == Kind::Stop
            && d.session == Session::Extended
            && kinds.contains(&Kind::StopLimit)
        {
            caption(ui, issue(Issue::ExtendedStop));
            if kit::push_button(ui, None, tr!("Use stop limit"), true).clicked() {
                d.fields.kind = Kind::StopLimit;
            }
        } else {
            line(
                ui,
                &format!("{} · {}", labels::kind(d.fields.kind), issue(Issue::Type)),
                kit::ORANGE,
            );
        }
    }
}

pub(super) fn quantity(ui: &mut Ui, s: &Snapshot, d: &mut Draft) {
    let c = &s.market.contract;
    ui.horizontal(|ui| {
        let unit = if c.product == Product::Stock {
            tr!("Shares")
        } else {
            tr!("Contracts")
        };
        let w = ui.available_width();
        let response = field(ui, &mut d.amount, w * 0.36, tr!("Quantity"));
        let key = |key| response.has_focus() && ui.input(|i| i.key_pressed(key));
        let down = key(egui::Key::ArrowDown);
        let up = key(egui::Key::ArrowUp);
        let n = positive(&d.amount);
        let minus = button(ui, "−", 22., None, n.is_some_and(|n| n > Number::ONE)).clicked();
        let plus = button(ui, "+", 22., None, true).clicked();
        if plus || up || down || minus {
            let base = n.unwrap_or_default();
            let next = if plus || up {
                base + Number::ONE
            } else {
                base - Number::ONE
            };
            if valid_price(next) && (d.dollars || whole(next).is_some()) {
                d.amount = next.normalize().to_string();
            }
        }
        if c.usd_sizing() && !d.existing {
            segments(ui, &mut d.dollars, &[(false, unit), (true, "USD")]);
        } else {
            caption(ui, unit);
        }
    });
    let held = s.book.position.held;
    let closing = !held.is_zero() && (held > Number::ZERO) == (d.side == Side::Sell);
    if d.existing || closing && !d.dollars {
        let amount = if d.existing {
            s.available().ok()
        } else {
            whole(held.abs().floor())
        };
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 3. * ui.spacing().item_spacing.x) / 4.;
            for pct in [25u32, 50, 75, 100] {
                let q = u64::from(amount.unwrap_or(0)) * u64::from(pct) / 100;
                if button(ui, &format!("{pct}%"), w, None, q > 0).clicked() {
                    d.amount = q.to_string();
                }
            }
        });
    } else {
        let quantities = if d.dollars {
            [100, 250, 500, 1000, 2500, 5000]
        } else if c.product == Product::Stock {
            [10, 25, 50, 100, 200, 500]
        } else {
            [1, 2, 3, 5, 10, 20]
        };
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 5. * ui.spacing().item_spacing.x) / 6.;
            for qty in quantities {
                if button(ui, &qty.to_string(), w, None, true).clicked() {
                    d.amount = qty.to_string();
                }
            }
        });
    }
}
