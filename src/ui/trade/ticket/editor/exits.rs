use super::*;
fn steps(
    ui: &mut Ui,
    rows: &mut Vec<Step>,
    target: bool,
    s: &Snapshot,
    duration: (Tif, Session),
    route: &Route,
    focus: Option<Role>,
) {
    let mut remove = None;
    let (tif, session) = duration;
    for (i, row) in rows.iter_mut().enumerate() {
        ui.push_id((target, i), |ui| {
            let tint = if target { theme::up() } else { theme::down() };
            let role = if target {
                Role::Target((i + 1) as u8)
            } else {
                Role::Stop((i + 1) as u8)
            };
            ui.horizontal(|ui| {
                let width = ui.available_width();
                line(ui, &labels::role(role), tint);
                field(ui, &mut row.amount, width * 0.23, tr!("Qty"));
                let remove_width =
                    kit::push_button_width(ui, None, tr!("Remove")).min(width * 0.32);
                let w = (ui.available_width() - remove_width - ui.spacing().item_spacing.x).max(1.);
                ui.allocate_ui(vec2(w, 23.), |ui| {
                    segments(ui, &mut row.percent, &[(false, tr!("Units")), (true, "%")])
                });
                if button(ui, tr!("Remove"), remove_width, None, true)
                    .on_hover_text(tr!("Remove"))
                    .clicked()
                {
                    remove = Some(i);
                }
            });
            if !target {
                let options = [Kind::Stop, Kind::StopLimit, Kind::Trail, Kind::TrailLimit];
                let options = options
                    .into_iter()
                    .filter(|k| s.market.allows(route, *k, tif, session).is_ok())
                    .collect::<Vec<_>>();
                choice(
                    ui,
                    &mut row.fields.kind,
                    &options,
                    labels::kind,
                    ui.available_width(),
                );
                if row.fields.kind == Kind::Stop
                    && session == Session::Extended
                    && options.contains(&Kind::StopLimit)
                {
                    caption(ui, issue(Issue::ExtendedStop));
                    if kit::push_button(ui, None, tr!("Use stop limit"), true).clicked() {
                        row.fields.kind = Kind::StopLimit;
                    }
                }
            }
            order_fields(ui, &mut row.fields, route, None, focus == Some(role));
            ui.separator();
        });
    }
    if let Some(i) = remove {
        rows.remove(i);
    }
}

fn bar(ui: &mut Ui, tag: &str, units: &[u32], total: u32, color: Color32) {
    let covered = units.iter().sum::<u32>();
    let breakdown = units
        .iter()
        .enumerate()
        .map(|(i, q)| format!("{tag}{} {q}", i + 1))
        .collect::<Vec<_>>()
        .join(" · ");
    line(
        ui,
        &format!("{tag}  {covered} / {total}   {breakdown}"),
        color,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.), Sense::hover());
    ui.painter()
        .rect_filled(rect, 2., theme::card_border(false));
    let mut left = rect.left();
    for &q in units {
        let right = left + rect.width() * q as f32 / total as f32;
        let mut band = rect;
        band.min.x = left;
        band.max.x = (right - 1.).max(left);
        ui.painter().rect_filled(band, 1., color);
        left = right;
    }
}

pub(super) fn exits(
    ui: &mut Ui,
    s: &Snapshot,
    d: &mut Draft,
    route: &Route,
    quantity: Option<u32>,
    focus: Option<Role>,
) {
    ui.horizontal(|ui| {
        title(ui, tr!("Exits"));
        let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.;
        for (target, rows, label) in [
            (true, &mut d.targets, "+ TP"),
            (false, &mut d.stops, "+ SL"),
        ] {
            if button(ui, label, w, None, rows.len() < 15).clicked() {
                let kind = if target {
                    Kind::Limit
                } else if d.session == Session::Extended {
                    Kind::StopLimit
                } else {
                    Kind::Stop
                };
                rows.push(Step {
                    fields: Fields {
                        kind,
                        ..Default::default()
                    },
                    amount: if rows.is_empty() {
                        "100".into()
                    } else {
                        String::new()
                    },
                    percent: true,
                });
                if d.method == Method::Naked {
                    d.method = if s.market.proven_bracket.is_some() {
                        Method::Bracket
                    } else {
                        Method::Master
                    };
                }
            }
        }
    });
    if d.targets.is_empty() && d.stops.is_empty() {
        if !d.existing {
            d.method = Method::Naked;
        }
        return;
    }
    let methods = if d.existing {
        vec![Method::Existing, Method::Alerts]
    } else {
        let mut m = vec![Method::Master, Method::Alerts, Method::AfterFill];
        if s.market.proven_bracket.is_some() {
            m.insert(0, Method::Bracket);
        }
        m
    };
    choice(
        ui,
        &mut d.method,
        &methods,
        labels::method,
        ui.available_width(),
    );
    ui.horizontal(|ui| {
        caption(ui, tr!("Exit duration"));
        segments(
            ui,
            &mut d.exit_tif,
            &[
                (Tif::Day, tr_c!("order duration", "Day")),
                (Tif::Gtc, "GTC"),
            ],
        );
    });
    if matches!(d.exit_tif, Tif::Gtd(_)) {
        caption(ui, &labels::duration(s, d.exit_tif));
    }
    if d.method == Method::Alerts {
        caption(
            ui,
            tr!("Targets are alerts only. They cannot sell your position."),
        );
    }
    if d.method == Method::AfterFill {
        line(
            ui,
            tr!("The position has no stop until the exits are placed."),
            kit::ORANGE,
        );
    }
    steps(
        ui,
        &mut d.targets,
        true,
        s,
        (d.exit_tif, d.session),
        route,
        focus,
    );
    steps(
        ui,
        &mut d.stops,
        false,
        s,
        (d.exit_tif, d.session),
        route,
        focus,
    );
    if let Some(q) = quantity {
        match Coverage::new(&d.targets, &d.stops, q) {
            Ok(c) => {
                bar(ui, "TP", &c.targets, q, theme::up());
                bar(ui, "SL", &c.stops, q, theme::down());
                if c.uncovered > 0 {
                    line(
                        ui,
                        &tr!("No stop for {qty} units", qty = c.uncovered),
                        kit::ORANGE,
                    );
                }
                if d.method == Method::Master {
                    let pct = gap_percent(c.gap, q);
                    line(
                        ui,
                        &tr!(
                            "Largest temporary gap · {gap} units ({percent}%)",
                            gap = c.gap,
                            percent = pct
                        ),
                        kit::ORANGE,
                    );
                }
            }
            Err(why) => line(ui, issue(why), kit::RED),
        }
    }
    if d.method != Method::Alerts
        && !d.stops.is_empty()
        && kit::push_button(ui, None, tr!("One stop + alerts"), true).clicked()
    {
        let long = d.side == Side::Buy;
        let chosen = d
            .stops
            .iter()
            .filter_map(|v| positive(&v.fields.trigger).map(|n| (n, v)))
            .reduce(|a, b| if (a.0 > b.0) == long { a } else { b })
            .map(|(_, v)| v)
            .unwrap_or(&d.stops[0])
            .clone();
        d.stops = vec![Step {
            amount: "100".into(),
            percent: true,
            ..chosen
        }];
        d.method = Method::Alerts;
    }
}
