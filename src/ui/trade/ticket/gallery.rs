//! Synthetic records only. Run the ignored tests with DEGENVIEW_GALLERY_DIR set.
use super::tests::{Rig, Surface, working};
use super::*;
use crate::i18n::{Locale, with_locale};
use crate::model::ticket::fixtures::*;
use crate::ui::theme;
use egui::{Event, Modifiers, PointerButton, pos2};

impl Rig {
    fn save(&mut self, name: &str) {
        self.settle();
        self.screen.save(name, std::mem::take(&mut self.output));
    }

    fn live(&mut self) {
        let a = &mut Arc::make_mut(&mut self.s.book).identity.account;
        a.environment = Some(Environment::Live);
        a.name = "Main".into();
        self.s.accounts = vec![self.s.book.identity.account.clone()].into();
        Arc::make_mut(&mut self.s.balances).identity = Some(self.s.book.identity.clone());
    }
}

#[test]
#[ignore = "PNG gallery"]
fn ticket_sizes_and_states() {
    let _restore = theme::RestoreDefaultTheme;
    for (name, w, h, surface) in [
        ("small", 320., 220., Surface::Panel),
        ("sidebar", 280., 650., Surface::Sidebar),
        ("medium", 380., 680., Surface::Panel),
        ("large", 480., 960., Surface::Panel),
    ] {
        let mut rig = Rig::new(surface, w, h);
        rig.live();
        rig.settle();
        rig.ticket.mode = Mode::Quick;
        rig.ticket.quick.quantity = "100".into();
        rig.save(&format!("{name}-quick"));
        rig.s.instant = Some(rig.s.book.identity.clone());
        rig.save(&format!("{name}-armed"));
        rig.s.instant = None;
        rig.order(bracket());
        rig.save(&format!("{name}-ticket"));
        rig.scroll(pos2(w / 2., h * 0.5), -410.);
        rig.save(&format!("{name}-exits"));
        rig.scroll(pos2(w / 2., h * 0.5), -950.);
        rig.save(&format!("{name}-preview"));
        working(&mut rig.s);
        rig.ticket.mode = Mode::Open;
        rig.save(&format!("{name}-open"));
    }
    let mut rig = Rig::new(Surface::Panel, 380., 750.);
    rig.settle();
    rig.ticket.mode = Mode::Quick;
    rig.ticket.quick.quantity = "242.85".into();
    rig.ticket.quick.dollars = true;
    rig.save("quick-dollars");
    for (name, state) in [
        ("loading", State::Loading),
        ("asleep", State::Asleep),
        ("lost", State::Lost("Gateway disconnected".into())),
        ("readonly", State::ReadOnly("Read-Only API".into())),
    ] {
        let mut rig = Rig::new(Surface::Panel, 330., 550.);
        rig.order(draft());
        rig.s.state = state;
        rig.save(name);
    }
    let mut rig = Rig::new(Surface::Sidebar, 330., 580.);
    rig.order(bracket());
    rig.ticket.arming = true;
    rig.save("arming");
    rig.ticket.arming = false;
    rig.s.privacy = true;
    rig.save("private");
    rig.s.privacy = false;
    let mut preview = (*rig.s.reply.take().unwrap()).clone();
    preview.decision = Decision::Incomplete;
    preview.regular.initial.after = None;
    preview.commission = None;
    rig.s.reply = Some(Arc::new(preview));
    rig.save("incomplete");
    let preview = Arc::make_mut(rig.s.reply.as_mut().unwrap());
    preview.decision = Decision::Refused {
        code: 201,
        reason: "Order rejected by IBKR".into(),
    };
    rig.save("refused");
    rig.s.reply = None;
    Arc::make_mut(&mut rig.s.book).unconfirmed = true;
    rig.save("unconfirmed");
    Arc::make_mut(&mut rig.s.book).unconfirmed = false;
    rig.s.us_listing = Some(Arc::new(rig.s.market.contract.clone()));
    let c = &mut Arc::make_mut(&mut rig.s.market).contract;
    c.exchange = "TSX".into();
    c.listing = Listing::Canadian;
    c.currency = "CAD".into();
    c.conid = 2;
    Arc::make_mut(&mut rig.s.book).conid = 2;
    rig.save("canadian");
    let mut rig = Rig::new(Surface::Panel, 400., 760.);
    rig.order(bracket());
    rig.settle();
    rig.click("More ▾");
    rig.save("type-menu");
    let mut rig = Rig::new(Surface::Panel, 400., 940.);
    rig.order(draft());
    rig.settle();

    let old = rig.at("More ▾");
    let y = rig.at("Time in force").y;
    let at = pos2(old.x, y);
    rig.press(at);
    rig.frame(vec![super::tests::pointer(at, false)]);
    rig.settle();
    let menu = rig.words();
    assert!(menu.iter().any(|t| t == "IOC"), "{menu:?}");
    rig.save("duration-menu");
    let mut rig = Rig::new(Surface::Panel, 380., 980.);
    let mut first = Preset::capture(&draft().request(&rig.s, false).unwrap()).unwrap();
    first.name = "Example".into();
    rig.s.presets = vec![first].into();
    rig.order(draft());
    rig.settle();
    rig.click("Advanced");
    rig.save("advanced");
    rig.settle();
    rig.click("Preset");
    rig.save("preset-menu");
    let mut rig = Rig::new(Surface::Sidebar, 320., 640.);
    rig.settle();
    let current = rig
        .words()
        .into_iter()
        .find(|t| t.contains("Practice"))
        .unwrap();
    rig.click(&current);
    rig.save("account-menu");
    let mut rig = Rig::new(Surface::Panel, 380., 940.);
    rig.order(draft());
    rig.settle();
    rig.click("Advanced");
    rig.settle();
    let at = pos2(125., rig.at("Route").y);
    rig.press(at);
    rig.frame(vec![super::tests::pointer(at, false)]);
    rig.save("route-menu");
    with_locale(Locale::PSEUDO, || {
        let mut rig = Rig::new(Surface::Sidebar, 300., 720.);
        theme::apply(&rig.screen.ctx, theme::AppTheme::Light);
        rig.order(draft());
        rig.save("pseudo-sidebar");
    });
}

#[test]
#[ignore = "PNG gallery of localized actions and order types"]
fn localized_ticket_controls() {
    let _restore = theme::RestoreDefaultTheme;
    for locale in Locale::all() {
        with_locale(locale, || {
            let tag = locale.tag();
            let mut rig = Rig::new(Surface::Sidebar, 280., 650.);
            // Give this offline view every ticket kind. The sample route usually
            // has six, so an ordinary open menu misses the longest labels.
            let market = Arc::make_mut(&mut rig.s.market);
            let route = &mut Arc::make_mut(&mut market.routes)[0];
            let mut choices = route.choices.to_vec();
            for kind in [
                Kind::MarketTouched,
                Kind::LimitTouched,
                Kind::MarketClose,
                Kind::LimitClose,
                Kind::MidPrice,
                Kind::Relative,
                Kind::Adaptive,
            ] {
                choices.push((kind, Tif::Day, Session::Regular));
            }
            choices.push((Kind::Limit, Tif::Open, Session::Regular));
            route.choices = choices.into();
            rig.ticket.load(&rig.s, draft());
            rig.settle();
            rig.click(&format!("{} ▾", crate::i18n::tr!("More")));
            rig.save(&format!("kind-menu-{tag}"));
            rig.settle();
            rig.click(labels::kind(Kind::MarketTouched));
            rig.save(&format!("kind-selected-{tag}"));
            let mut rig = Rig::new(Surface::Panel, 320., 220.);
            working(&mut rig.s);
            rig.settle();
            rig.ticket.mode = Mode::Open;
            rig.save(&format!("open-orders-{tag}"));
            let mut rig = Rig::new(Surface::Chart, 320., 220.);
            working(&mut rig.s);
            rig.save(&format!("order-markers-{tag}"));
            rig.order(bracket());
            rig.ticket.drag_on_chart = true;
            rig.save(&format!("draft-markers-{tag}"));
            let mut rig = Rig::new(Surface::Header, 280., 64.);
            rig.settle();
            rig.ticket.quick.quantity = "100".into();
            rig.save(&format!("instant-{tag}"));
        });
    }
}

#[test]
#[ignore = "PNG gallery"]
fn review_sizes_and_states() {
    let _restore = theme::RestoreDefaultTheme;
    for (name, w, h) in [
        ("tiny", 320., 220.),
        ("small", 320., 480.),
        ("narrow", 460., 700.),
        ("standard", 850., 860.),
        ("tall", 700., 1450.),
    ] {
        let mut rig = Rig::new(Surface::Dialog, w, h);
        if name != "narrow" {
            rig.live();
        }
        rig.open(bracket());
        rig.save(&format!("{name}-review"));
        rig.scroll(pos2(w * 0.5, h * 0.5), -2400.);
        rig.save(&format!("{name}-review-end"));
        rig.read_review();
        rig.scroll(pos2(w * 0.5, h * 0.5), -2400.);
        rig.agree("I accept that up to");
        rig.save(&format!("{name}-ready"));
        rig.s.now += 61000;
        let b = Arc::make_mut(&mut rig.s.book);
        b.complete_at = rig.s.now;
        b.position.at = rig.s.now;
        rig.save(&format!("{name}-expired"));
        rig.settle();
        assert!(matches!(
            rig.click("Refresh preview").as_slice(),
            [Action::Preview(_)]
        ));
        rig.save(&format!("{name}-refresh"));
    }
    let mut rig = Rig::new(Surface::Dialog, 700., 850.);
    rig.live();
    let mut d = bracket();
    d.stops = vec![
        step_at(Kind::Stop, "118.00", "50"),
        step_at(Kind::Stop, "117.00", "50"),
    ];
    rig.open(d);
    rig.read_review();
    rig.save("multiple-stop-review");
    rig.s.state = State::Lost("Gateway disconnected".into());
    rig.save("lost-review");
    rig.s.state = State::ReadOnly("Read-Only API".into());
    rig.save("readonly-review");
    let mut rig = Rig::new(Surface::Dialog, 600., 1050.);
    let d = Draft {
        method: Method::Alerts,
        ..bracket()
    };
    rig.open(d);
    rig.save("alerts-review");
    let mut rig = Rig::new(Surface::Dialog, 600., 1120.);
    let b = Arc::make_mut(&mut rig.s.book);
    b.position.held = Number::ZERO;
    b.position.protected = Number::ZERO;
    b.position.reserved = Number::ZERO;
    let d = Draft {
        session: Session::Extended,
        side: Side::Sell,
        ..draft()
    };
    rig.order(d);
    let p = Arc::make_mut(rig.s.reply.as_mut().unwrap());
    let initial = &mut p.extended.as_mut().unwrap().initial;
    initial.change = Some(n("34000"));
    initial.after = Some(n("49500"));
    let p = rig.s.reply.clone().unwrap();
    rig.ticket.open(&rig.s, p.clone(), p.request.clone());
    rig.save("extended-short");
    let mut rig = Rig::new(Surface::Dialog, 600., 1040.);
    let c = &mut Arc::make_mut(&mut rig.s.market).contract;
    c.expiry = Some("20261218".into());
    c.last_trade = Some(rig.s.now + 3 * 86_400_000);
    c.product = Product::Future;
    c.exchange = "CME".into();
    c.multiplier = n("50");
    rig.open(Draft {
        amount: "1".into(),
        ..draft()
    });
    rig.save("futures-review");
    let mut rig = Rig::new(Surface::Dialog, 700., 1050.);
    theme::apply(&rig.screen.ctx, theme::AppTheme::Light);
    rig.s.header_account = Some("OTHER".into());
    rig.open(draft());
    rig.save("paper-light");
    rig.s.privacy = true;
    rig.save("private-review");
}

#[test]
#[ignore = "PNG gallery"]
fn chart_sizes_and_states() {
    let _restore = theme::RestoreDefaultTheme;
    for (name, w, h) in [("small", 320., 220.), ("full", 760., 460.)] {
        let mut rig = Rig::new(Surface::Header, w, 64.);
        rig.live();
        rig.settle();
        rig.ticket.quick.quantity = "100".into();
        rig.save(&format!("{name}-header"));
        rig.s.instant = Some(rig.s.book.identity.clone());
        rig.save(&format!("{name}-header-armed"));
        let mut rig = Rig::new(Surface::Header, w, h);
        rig.live();
        rig.settle();
        rig.click("Qty");
        rig.save(&format!("{name}-header-quantity"));
        rig.frame(vec![super::tests::key(egui::Key::Escape, true)]);
        rig.frame(vec![super::tests::key(egui::Key::Escape, false)]);
        rig.ticket.quick.quantity = "20".into();
        rig.settle();
        let out = rig.click("BUY 121.45");
        let [Action::Review { request, .. }] = &out[..] else {
            panic!("Expected a quick review")
        };
        let mut reply = accepted(&rig.s, (**request).clone());
        reply.requested = rig.s.now;
        reply.arrived = rig.s.now;
        reply.decision = Decision::Refused {
            code: 201,
            reason: "Market permission required".into(),
        };
        rig.s.reply = Some(Arc::new(reply));
        rig.save(&format!("{name}-header-refused"));
        let mut rig = Rig::new(Surface::Chart, w, h);
        rig.live();
        working(&mut rig.s);
        rig.ticket.visibility.trades = true;
        rig.s.trades = vec![Trade {
            side: Side::Buy,
            quantity: n("6.75"),
            price: n("120.25"),
            at: rig.s.now - 3000,
            commission: None,
            realized: None,
        }]
        .into();
        rig.save(&format!("{name}-chart"));
        rig.order(bracket());
        rig.ticket.drag_on_chart = true;
        rig.save(&format!("{name}-ghosts"));
        rig.ticket.drag_on_chart = false;
        // In the smallest plot the first target captures a click at y=63.
        let at = pos2(40., 20.);
        for pressed in [true, false] {
            rig.frame(vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        rig.save(&format!("{name}-chart-menu"));
        rig.frame(vec![super::tests::key(egui::Key::Escape, true)]);
        let b = Arc::make_mut(&mut rig.s.book);
        b.position.protected = n("60");
        b.orders.update(|orders| {
            orders[0].status = Status::PendingChange;
            orders[0].proposed = Some(n("128.25"));
            orders[1].status = Status::TriggeredUnfilled;
            orders[2].status = Status::Unconfirmed;
        });
        rig.save(&format!("{name}-warning"));
        rig.s.state = State::Lost("Disconnected".into());
        rig.save(&format!("{name}-offline"));
        let mut rig = Rig::new(Surface::Chart, w, h);
        super::chart::tests::trailing(&mut rig.s);
        rig.save(&format!("{name}-trailing"));
        let mut rig = Rig::new(Surface::Eye, w, h);
        rig.settle();
        rig.click("Eye");
        rig.save(&format!("{name}-visibility"));
    }
}
