use super::*;
use crate::model::ticket::fixtures::*;
use crate::ui::{chart::card::PriceScale, render_tests::Screen, theme};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, vec2};

#[derive(Clone, Copy)]
pub(super) enum Surface {
    Panel,
    Sidebar,
    Chart,
    Eye,
    Header,
    Dialog,
}

pub(super) struct Rig {
    pub screen: Screen,
    pub ticket: Ticket,
    pub s: Snapshot,
    pub surface: Surface,
    pub output: egui::FullOutput,
    pub chart_high: f64,
}

pub(super) fn pointer(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

pub(super) fn key(key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

impl Rig {
    pub fn new(surface: Surface, w: f32, h: f32) -> Self {
        let mut screen = Screen::new(vec2(w, h));
        screen.run(vec![], |_| {});
        screen.ctx.set_pixels_per_point(1.);
        Self {
            screen,
            ticket: Default::default(),
            s: sample(),
            surface,
            output: Default::default(),
            chart_high: 140.,
        }
    }

    pub fn order(&mut self, d: Draft) {
        let req = d.request(&self.s, false).unwrap();
        self.s.reply = Some(Arc::new(accepted(&self.s, req)));
        self.ticket.load(&self.s, d);
    }

    pub fn open(&mut self, d: Draft) {
        self.order(d);
        let p = self.s.reply.clone().unwrap();
        self.ticket.open(&self.s, p.clone(), p.request.clone());
        assert!(self.ticket.review.is_some());
    }

    pub fn frame(&mut self, events: Vec<Event>) -> Vec<Action> {
        let mut actions = vec![];
        let s = &self.s;
        let t = &mut self.ticket;
        self.output = self.screen.run(events, |ui| {
            theme::sync(ui.ctx());
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(kit::window()).inner_margin(6))
                .show(ui, |ui| {
                    let mut out = match self.surface {
                        Surface::Panel => t.show(ui, s),
                        Surface::Sidebar => t.sidebar(ui, s),
                        Surface::Header => t.quick_header(ui, s),
                        Surface::Chart => {
                            let plot = ui.available_rect_before_wrap();
                            let (_, response) =
                                ui.allocate_exact_size(plot.size(), egui::Sense::click());
                            let scale = PriceScale::linear(
                                105.,
                                self.chart_high,
                                plot.top(),
                                plot.height(),
                            );
                            let mut x = t.show_markers(ui, s, plot, &scale, |_| {
                                Some(TradeBar {
                                    x: plot.left() + 56.,
                                    low: 119.,
                                    high: 124.,
                                })
                            });
                            x.extend(t.context_menu(ui, &response, s, 122.064));
                            x
                        }
                        Surface::Eye => {
                            let response = ui.button("Eye");
                            t.visibility_menu(ui, &response, s)
                        }
                        Surface::Dialog => vec![],
                    };
                    out.extend(t.dialogs(ui, s));
                    actions.extend(out);
                });
        });
        actions
    }

    pub fn settle(&mut self) {
        for _ in 0..4 {
            assert!(self.frame(vec![]).is_empty());
        }
    }

    pub fn words(&self) -> Vec<String> {
        Screen::words(&self.output)
    }

    #[track_caller]
    pub fn at(&self, word: &str) -> Pos2 {
        Screen::rect_of(&self.output, word)
            .unwrap_or_else(|| panic!("No {word:?} in {:?}", self.words()))
            .center()
    }

    pub fn press(&mut self, at: Pos2) {
        assert!(self.frame(vec![Event::PointerMoved(at)]).is_empty());
        assert!(self.frame(vec![pointer(at, true)]).is_empty());
    }

    pub fn click(&mut self, word: &str) -> Vec<Action> {
        let at = self.at(word);
        self.press(at);
        self.frame(vec![pointer(at, false)])
    }

    pub fn scroll(&mut self, at: Pos2, points: f32) {
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            delta: vec2(0., points),
            modifiers: Modifiers::NONE,
        };
        assert!(self.frame(vec![Event::PointerMoved(at), wheel]).is_empty());
        self.settle();
    }
}

pub(super) fn working(s: &mut Snapshot) {
    let mut target = order(s, 41, Role::Target(1), Kind::Limit, "129.00");
    target.group = Some("pair".into());
    let mut stop = order(s, 42, Role::Stop(1), Kind::Stop, "117.50");
    stop.group = target.group.clone();
    let mut entry = order(s, 43, Role::Entry, Kind::Limit, "121.40");
    entry.side = Side::Buy;
    entry.total = n("50");
    let mut outside = order(s, 44, Role::Unknown, Kind::Limit, "134.25");
    outside.owner = false;
    outside.total = n("21.385");
    outside.plan = None;
    Arc::make_mut(&mut s.book).orders = vec![target, stop, entry, outside].into();
}

#[test]
fn off_sleep_privacy_and_symbol_changes_never_inherit_instructions() {
    let mut rig = Rig::new(Surface::Panel, 320., 220.);
    rig.open(bracket());
    rig.s.instant = Some(rig.s.book.identity.clone());
    rig.settle();
    assert!(rig.ticket.armed);
    rig.s.privacy = true;
    rig.settle();
    assert!(!rig.ticket.armed);
    let text = rig.words().join(" ");
    assert!(!text.contains("DEMO") && !text.contains("121.40"), "{text}");
    rig.s.privacy = false;
    rig.s.state = State::Off;
    rig.settle();
    assert!(rig.words().is_empty());
    assert!(rig.ticket.wants(&rig.s).is_none());
    assert!(rig.ticket.review.is_none());
    rig.s.state = State::Ready;
    rig.order(bracket());
    Arc::make_mut(&mut rig.s.market).contract.conid = 100;
    rig.settle();
    assert_eq!(rig.ticket.draft, Draft::default());
    rig.s.state = State::Asleep;
    assert!(rig.ticket.wants(&rig.s).is_none());
}

#[test]
fn a_quick_press_binds_the_previous_frame_and_every_intermediate_quote() {
    for change in 0..4 {
        let mut rig = Rig::new(Surface::Header, 550., 70.);
        rig.settle();
        rig.ticket.quick.quantity = "25".into();
        rig.settle();
        let at = rig.at("BUY 121.45");
        let old = rig.s.quote.clone();
        let moved =
            |s: &mut Snapshot| Arc::make_mut(&mut s.quote).ask.as_mut().unwrap().price = n("122");
        assert!(rig.frame(vec![Event::PointerMoved(at)]).is_empty());
        if change == 1 {
            moved(&mut rig.s);
        }
        assert!(rig.frame(vec![pointer(at, true)]).is_empty());
        if change == 2 {
            moved(&mut rig.s);
            assert!(rig.frame(vec![]).is_empty());
            rig.s.quote = old;
        }
        if change == 3 {
            moved(&mut rig.s);
        }
        let actions = rig.frame(vec![pointer(at, false)]);
        if change == 0 {
            assert!(
                matches!(&actions[..],[Action::Review{request,approval:Approval::ShowConfirmation}] if request.quantity==25 && request.reference==n("121.45"))
            );
        } else {
            assert!(actions.is_empty(), "changed in phase {change}");
        }
    }
}

#[test]
fn chart_drag_proposes_a_snapped_change_unless_interrupted() {
    for interrupt in 0..19 {
        let mut rig = Rig::new(Surface::Chart, 580., 362.);
        working(&mut rig.s);
        rig.settle();
        let label = rig.words().into_iter().find(|l| l.contains("TP1")).unwrap();
        let at = rig.at(&label);
        let end = at - vec2(0., 20.);
        rig.press(at);
        if interrupt == 1 {
            Arc::make_mut(&mut rig.s.book).revision += 1;
        }
        if interrupt == 2 {
            Arc::make_mut(&mut rig.s.book)
                .orders
                .update(|v| v[0].filled = n("25"));
        }
        if interrupt >= 5 {
            let saved = rig.s.clone();
            match interrupt {
                5 => Arc::make_mut(&mut rig.s.book).revision += 1,
                6 => rig.s.synthetic = true,
                7 => Arc::make_mut(&mut rig.s.book)
                    .orders
                    .update(|v| v[0].owner = false),
                8 => rig.ticket.visibility.targets = false,
                9 => rig.chart_high = 145.,
                10 => rig.ticket.visibility.enabled = false,
                11 => Arc::make_mut(&mut rig.s.book).position.reserved = n("4"),
                12 => rig.s.now += 6_000,
                13 => Arc::make_mut(&mut rig.s.book).period = TradingPeriod::Extended,
                14 => Arc::make_mut(&mut rig.s.book).position.protected = Number::ONE,
                15 => Arc::make_mut(&mut rig.s.book).position.held = Number::ONE,
                16 => Arc::make_mut(&mut rig.s.book)
                    .orders
                    .update(|r| r[1].filled = Number::ONE),
                17 => Arc::make_mut(&mut rig.s.book).unconfirmed = true,
                _ => Arc::make_mut(&mut rig.s.market).proof.early = false,
            }
            assert!(rig.frame(vec![]).is_empty());
            rig.s = saved;
            rig.ticket.visibility.targets = true;
            rig.ticket.visibility.enabled = true;
            rig.chart_high = 140.;
        }
        assert!(rig.frame(vec![Event::PointerMoved(end)]).is_empty());
        if interrupt == 3 {
            assert!(rig.frame(vec![key(Key::Escape, true)]).is_empty());
        }
        if interrupt == 4 {
            rig.s.state = State::Lost("Offline".into());
        }
        let actions = rig.frame(vec![pointer(end, false)]);
        if interrupt == 0 {
            assert!(
                matches!(&actions[..],[Action::Change{before,after,..}] if before.terms.limit==Some(n("129")) && after.limit==Some(n("131")))
            );
        } else {
            assert!(actions.is_empty(), "interrupt {interrupt}");
        }
        assert_eq!(rig.s.book.orders[0].terms.limit, Some(n("129")));
    }
}
fn header() -> Rig {
    let mut rig = Rig::new(Surface::Header, 620., 510.);
    rig.settle();
    rig.ticket.quick.quantity = "20".into();
    rig.settle();
    rig
}

#[test]
fn the_view_needs_acknowledgment_before_it_can_request_instant_review() {
    let mut rig = header();
    assert!(rig.click("Instant OFF").is_empty());
    rig.settle();
    assert!(rig.ticket.arming);
    assert!(rig.frame(vec![key(Key::Enter, true)]).is_empty());
    assert!(rig.frame(vec![key(Key::Enter, false)]).is_empty());
    assert!(!rig.ticket.armed);
    let enabled = rig.click("Enable");
    assert!(
        matches!(enabled.as_slice(),[Action::Arm{identity,enabled:true}] if identity==&rig.s.book.identity)
    );
    rig.settle();
    assert!(!rig.ticket.armed);
    rig.s.instant = Some(rig.s.book.identity.clone());
    rig.settle();
    assert!(rig.words().iter().any(|t| t == "Instant ON"));
    let buy = rig.click("BUY 121.45");
    assert!(
        matches!(buy.as_slice(),[Action::Review{request,approval:Approval::Instant}] if request.quantity==20 && request.entry.unwrap().limit==Some(n("121.45")))
    );
    assert!(rig.ticket.review.is_none());
    let disable = rig.click("Instant ON");
    assert!(matches!(
        disable.as_slice(),
        [Action::Arm { enabled: false, .. }]
    ));
    rig.settle();
    assert!(!rig.ticket.armed);
    assert!(matches!(
        rig.click("BUY 121.45").as_slice(),
        [Action::Review {
            approval: Approval::ShowConfirmation,
            ..
        }]
    ));
}

#[test]
fn a_narrow_header_can_turn_instant_sending_off_without_opening_an_order() {
    let mut r = Rig::new(Surface::Header, 310., 240.);
    r.s.instant = Some(r.s.book.identity.clone());
    r.settle();
    assert!(matches!(
        r.click("Instant ON").as_slice(),
        [Action::Arm { enabled: false, .. }]
    ));
    r.settle();
    assert!(!r.ticket.armed);
}

#[test]
fn an_old_arm_cannot_survive_a_disconnect_account_change_or_session_switch() {
    for which in 0..5 {
        let mut rig = header();
        let id = rig.s.book.identity.clone();
        rig.s.instant = Some(id.clone());
        rig.settle();
        assert!(rig.ticket.armed);
        let saved = rig.s.clone();
        match which {
            0 => rig.s.state = State::Lost("Lost".into()),
            1 => Arc::make_mut(&mut rig.s.book).identity.generation += 1,
            2 => Arc::make_mut(&mut rig.s.book).identity.account.code = "SECOND".into(),
            3 => rig.s.state = State::Off,
            _ => rig.s.privacy = true,
        }
        rig.settle();
        assert!(!rig.ticket.armed);
        rig.s = saved;
        rig.settle();
        assert!(!rig.ticket.armed, "case {which}");
        rig.s.instant = None;
        rig.settle();
        assert!(rig.click("Instant OFF").is_empty());
        rig.settle();
        assert!(
            rig.ticket.arming,
            "must allow explicit rearming after disarm"
        );
    }
    for warning in 0..2 {
        let mut rig = header();
        rig.s.instant = Some(rig.s.book.identity.clone());
        if warning == 0 {
            rig.s.header_account = Some("OTHER".into());
        } else {
            Arc::make_mut(&mut rig.s.book).period = TradingPeriod::Extended;
        }
        rig.settle();
        assert!(matches!(
            &rig.click("BUY 121.45")[..],
            [Action::Review {
                approval: Approval::ShowConfirmation,
                ..
            }]
        ));
    }
    for short in [false, true] {
        let mut rig = header();
        if short {
            Arc::make_mut(&mut rig.s.book).position.held = Number::ZERO;
        }
        rig.s.instant = Some(rig.s.book.identity.clone());
        rig.settle();
        let sell = rig.click("SELL 121.42");
        assert!(
            matches!(sell.as_slice(),[Action::Review{request,approval:Approval::ShowConfirmation}] if request.short()==short)
        );
    }
}

#[test]
fn a_pending_review_only_accepts_a_matching_answer_requested_after_the_press() {
    for which in 0..9 {
        let mut rig = header();
        let request = match &rig.click("BUY 121.45")[..] {
            [
                Action::Review {
                    request,
                    approval: Approval::ShowConfirmation,
                },
            ] => request.clone(),
            _ => panic!("Expected one review request"),
        };
        assert!(rig.ticket.pending.is_some());
        let mut p = accepted(&rig.s, (*request).clone());
        rig.s.reply = Some(Arc::new(p.clone()));
        rig.settle();
        assert!(rig.ticket.review.is_none() && rig.ticket.pending.is_some());
        p.requested = rig.s.now;
        p.arrived = rig.s.now;
        p.id += 1;
        match which {
            0 => (),
            1 => rig.ticket.quick.quantity = "21".into(),
            2 => rig.ticket.quick.dollars = true,
            3 => Arc::make_mut(&mut rig.s.quote).bid.as_mut().unwrap().price = n("121.41"),
            4 => Arc::make_mut(&mut rig.s.quote).delayed = true,
            5 => Arc::make_mut(&mut rig.s.book).revision += 1,
            6 => Arc::make_mut(&mut rig.s.market).contract.conid += 1,
            7 => rig.s.synthetic = true,
            _ => {
                p.decision = Decision::Refused {
                    code: 201,
                    reason: "Rejected".into(),
                }
            }
        }
        rig.s.reply = Some(Arc::new(p));
        rig.settle();
        assert!(rig.ticket.pending.is_none(), "case {which}");
        assert_eq!(rig.ticket.review.is_some(), which == 0, "case {which}");
    }
}

#[test]
fn a_changed_quantity_prevents_an_armed_press_even_when_restored_before_release() {
    let mut rig = header();
    rig.s.instant = Some(rig.s.book.identity.clone());
    rig.settle();
    let at = rig.at("BUY 121.45");
    rig.press(at);
    rig.ticket.quick.quantity = "100".into();
    assert!(rig.frame(vec![]).is_empty());
    rig.ticket.quick.quantity = "20".into();
    assert!(rig.frame(vec![pointer(at, false)]).is_empty());
    assert_eq!(rig.ticket.notice, Some(Issue::Moved));
}

#[test]
fn the_open_orders_button_requests_only_its_own_confirmed_cancel() {
    for which in 0..13 {
        let mut rig = Rig::new(Surface::Panel, 480., 730.);
        working(&mut rig.s);
        rig.ticket.mode = Mode::Open;
        rig.settle();
        assert!(rig.click("Cancel order").is_empty());
        rig.settle();
        assert!(rig.words().join(" ").contains("linked order"));
        // The dialog repeats the row action. Target the topmost painted button.
        rig.output.shapes.reverse();
        let at = rig.at("Cancel order");
        rig.press(at);
        let mut events = vec![pointer(at, false)];
        let b = Arc::make_mut(&mut rig.s.book);
        match which {
            0 => (),
            1 => b.revision += 1,
            2 => b.orders.update(|v| v[0].filled = Number::ONE),
            3 => events.push(key(Key::Enter, true)),
            4 => b.identity.generation += 1,
            5 => b.orders.update(|orders| orders[1].filled = Number::ONE),
            6 => b.position.held = Number::ONE,
            7 => b.position.protected = Number::ONE,
            8 => b.position.reserved = Number::ONE,
            9 => b.period = TradingPeriod::Closed,
            10 => rig.s.now += 6_000,
            11 => b.unconfirmed = true,
            _ => b.orders.update(|v| v[0].owner = false),
        }
        let result = rig.frame(events);
        if which == 0 {
            assert!(
                matches!(&result[..],[Action::Cancel{order,..}] if order.permanent_id==41 && order.group.is_some())
            );
        } else {
            assert!(result.is_empty(), "case {which}");
        }
    }
}

#[test]
fn editor_picks_only_permitted_terms_and_never_sends_on_return() {
    let mut rig = Rig::new(Surface::Panel, 430., 1030.);
    rig.order(draft());
    rig.settle();
    let actions = rig.click("Preview");
    let [Action::Preview(first)] = &actions[..] else {
        panic!("preview")
    };
    rig.settle();
    assert!(
        matches!(&rig.click("Preview")[..],[Action::Preview(second)] if Arc::ptr_eq(first,second))
    );
    rig.click("121.40");
    assert!(
        rig.frame(vec![key(Key::ArrowUp, true), key(Key::ArrowUp, false)])
            .is_empty()
    );
    assert_eq!(rig.ticket.draft.fields.limit, "121.41");
    assert!(
        rig.frame(vec![key(Key::Enter, true), key(Key::Enter, false)])
            .iter()
            .all(|a| matches!(a, Action::Preview(_)))
    );
    assert!(rig.click("Review Buy 100 SAMP").is_empty());
    let actions = rig.click("Preview");
    let [Action::Preview(second)] = &actions[..] else {
        panic!(
            "No preview after edit {:?} {:?}, actions {}",
            rig.ticket.draft,
            rig.words(),
            actions.len()
        )
    };
    assert_eq!(
        second.reference,
        n("121.41"),
        "draft {:?}",
        rig.ticket.draft
    );
    assert!(!Arc::ptr_eq(first, second));
    rig.click("More ▾");
    rig.settle();
    rig.click("Trailing stop");
    assert_eq!(rig.ticket.draft.fields.kind, Kind::Trail);
    assert!(rig.click("Preview").is_empty());
    rig.click("Limit");
    rig.click("24/7");
    assert_eq!(rig.ticket.draft.session, Session::Regular);
    rig.click("Extended hours");
    rig.settle();
    assert_eq!(rig.ticket.draft.session, Session::Extended);
    rig.click("Stop");
    assert_eq!(rig.ticket.draft.fields.kind, Kind::Limit);
    rig.click("GTC");
    rig.click("50");
    assert!(
        matches!(&rig.click("Preview")[..],[Action::Preview(r)] if r.quantity==50 && r.tif==Tif::Gtc && r.session==Session::Extended)
    );
    rig.ticket.drag_on_chart = true;
    rig.settle();
    rig.frame(vec![key(Key::Escape, true)]);
    assert!(!rig.ticket.drag_on_chart);
    Arc::make_mut(&mut rig.s.book).journal_ok = false;
    rig.settle();
    assert!(rig.click("Preview").is_empty());
}

#[test]
fn entry_and_exit_buttons_apply_the_displayed_unit_and_preserve_exact_holdings() {
    let mut rig = Rig::new(Surface::Panel, 430., 1150.);
    rig.order(draft());
    rig.settle();
    rig.click("USD");
    rig.settle();
    rig.click("1000");
    rig.settle();
    assert!(
        matches!(&rig.click("Preview")[..],[Action::Preview(r)] if r.quantity==8 && r.conversion.as_ref().unwrap().left==n("28.80"))
    );
    rig.click("Shares");
    let p = &mut Arc::make_mut(&mut rig.s.book).position;
    p.held = n("100.3");
    p.protected = n("20.4");
    p.reserved = n("20.4");
    rig.settle();
    rig.click("Add exits");
    rig.settle();
    assert!(rig.ticket.draft.existing);
    assert_eq!(rig.ticket.draft.amount, "79");
    rig.click("50%");
    rig.click("+ SL");
    assert_eq!(rig.ticket.draft.amount, "39");
    assert_eq!(rig.ticket.draft.stops.len(), 1);
    assert!(rig.click("Preview").is_empty());
    rig.ticket.draft.stops[0].fields.trigger = "116.80".into();
    rig.settle();
    assert!(
        matches!(&rig.click("Preview")[..],[Action::Preview(r)] if r.entry.is_none() && r.quantity==39 && r.held==n("100.3"))
    );
    rig.click("New order");
    assert_eq!(rig.ticket.draft, Draft::default());
}

#[test]
fn header_quantity_applies_only_on_accept_and_never_transmits() {
    for size in [320., 620.] {
        let mut r = Rig::new(Surface::Header, size, 300.);
        r.settle();
        assert!(r.click("Qty").is_empty());
        r.settle();
        assert!(r.frame(vec![Event::Text("23".into())]).is_empty());
        assert!(r.frame(vec![key(Key::Enter, true)]).is_empty());
        r.frame(vec![key(Key::Enter, false)]);
        assert_eq!(r.ticket.quick.quantity, "23");
        r.settle();
        assert!(r.click("23").is_empty());
        r.settle();
        assert!(
            r.frame(vec![Event::Text("4".into()), key(Key::Escape, true)])
                .is_empty()
        );
        r.frame(vec![key(Key::Escape, false)]);
        assert_eq!(r.ticket.quick.quantity, "23");
        r.settle();
        assert!(!r.words().iter().any(|w| w == "Apply"));
        r.settle();
        r.click("23");
        r.settle();
        assert!(r.click("BUY 121.45").is_empty(), "outside click buys");
        assert!(r.ticket.pending.is_none());
        r.settle();
        r.click("23");
        r.settle();
        assert!(r.click("50").is_empty());
        assert_eq!(r.ticket.quick.quantity, "50");
        r.settle();
        let result = r.click("BUY 121.45");
        assert!(matches!(&result[..],[Action::Review{request,..}] if request.quantity==50));
        r.settle();
        assert!(r.click("Cancel").is_empty());
        assert!(r.ticket.pending.is_none());
        Arc::make_mut(&mut r.s.market).contract.conid += 1;
        r.settle();
        assert!(r.ticket.quick.quantity.is_empty());
        r.click("Qty");
        r.settle();
        assert!(
            !r.words().iter().any(|t| t == "Apply"),
            "still waiting for the new book"
        );
        Arc::make_mut(&mut r.s.book).conid = r.s.market.contract.conid;
        r.settle();
        r.click("Qty");
        r.settle();
        assert!(r.click("Previous quantity · 50").is_empty());
        assert_eq!(r.ticket.quick.quantity, "50");
        let c = &mut Arc::make_mut(&mut r.s.market).contract;
        c.conid += 1;
        c.product = Product::Option;
        c.expiry = Some("20270115".into());
        Arc::make_mut(&mut r.s.book).conid = c.conid;
        r.settle();
        assert!(r.ticket.quick.quantity.is_empty());
        r.click("Qty");
        r.settle();
        assert!(!r.words().iter().any(|v| v.contains("Previous quantity")));
        assert!(r.click("2").is_empty());
        assert_eq!(r.ticket.quick.quantity, "2");
    }
}

#[test]
fn quick_press_is_void_after_any_interruption_even_if_restored() {
    for mode in 0..16 {
        let mut r = header();
        r.s.instant = Some(r.s.book.identity.clone());
        r.settle();
        let old = r.s.clone();
        let at = r.at("BUY 121.45");
        r.press(at);
        let events = match mode {
            0 => vec![key(Key::Enter, true)],
            1 => vec![key(Key::Escape, true)],
            _ => {
                match mode {
                    2 => r.ticket.visibility.quick = false,
                    3 => r.ticket.visibility.enabled = false,
                    4 => r.s.instant = None,
                    5 => r.s.now += 10_001,
                    6 => r.s.synthetic = true,
                    7 => Arc::make_mut(&mut r.s.quote).halted = true,
                    8 => Arc::make_mut(&mut r.s.book).revision += 1,
                    9 => Arc::make_mut(&mut r.s.book).period = TradingPeriod::Extended,
                    10 => Arc::make_mut(&mut r.s.book).position.held = Number::ZERO,
                    11 => r.s.header_account = Some("OTHER".into()),
                    12 => r.s.state = State::ReadOnly("Read-only API".into()),
                    13 => Arc::make_mut(&mut r.s.book).position.protected = Number::ONE,
                    14 => Arc::make_mut(&mut r.s.book).position.reserved = Number::ONE,
                    _ => Arc::make_mut(&mut r.s.market).contract.conid += 1,
                }
                vec![]
            }
        };
        assert!(r.frame(events).is_empty());
        r.ticket.visibility = Visibility::default();
        r.s = old;
        r.ticket.quick.quantity = "20".into();
        assert!(r.frame(vec![pointer(at, false)]).is_empty(), "mode {mode}");
    }
}

#[test]
fn a_refused_quick_review_keeps_the_broker_reason_and_draft() {
    let mut r = header();
    r.ticket.draft = bracket();
    let result = r.click("BUY 121.45");
    let [Action::Review { request, .. }] = &result[..] else {
        panic!("no review")
    };
    let mut p = accepted(&r.s, (**request).clone());
    p.requested = r.s.now;
    p.arrived = r.s.now;
    p.decision = Decision::Refused {
        code: 201,
        reason: "No permission".into(),
    };
    r.s.reply = Some(Arc::new(p));
    r.settle();
    assert!(r.words().join(" ").contains("No permission"));
    assert!(
        r.click("BUY 121.45").is_empty(),
        "refusal was still visible"
    );
    r.settle();
    assert!(r.click("Close").is_empty());
    assert_eq!(r.ticket.draft, bracket());
    assert!(r.ticket.review.is_none() && r.ticket.notice.is_none());
}

#[test]
fn a_linked_change_cannot_relabel_orders_or_balances_for_a_new_symbol_or_account() {
    let mut r = Rig::new(Surface::Sidebar, 380., 830.);
    working(&mut r.s);
    r.ticket.mode = Mode::Open;
    r.settle();
    let text = r.words().join(" ");
    assert!(text.contains("TP1") && text.contains("36,000"), "{text}");
    let contract = &mut Arc::make_mut(&mut r.s.market).contract;
    contract.conid = 92;
    contract.symbol = "NEW".into();
    r.settle();
    let text = r.words().join(" ");
    assert!(
        text.contains("NEW") && !text.contains("TP1") && !text.contains("121.44"),
        "{text}"
    );
    r.s = sample();
    let b = Arc::make_mut(&mut r.s.book);
    b.identity.account.code = "SECOND".into();
    r.s.accounts = vec![b.identity.account.clone()].into();
    r.settle();
    assert!(!r.words().join(" ").contains("36,000"));
    Arc::make_mut(&mut r.s.balances).identity = Some(r.s.book.identity.clone());
    r.settle();
    assert!(r.words().join(" ").contains("36,000"));
}

#[test]
fn the_quote_fields_only_copy_live_prices_into_an_editable_entry() {
    let mut r = Rig::new(Surface::Panel, 380., 820.);
    r.order(draft());
    r.settle();
    assert!(r.click("Bid 121.42").is_empty());
    assert_eq!(r.ticket.draft.fields.limit, "121.42");
    r.ticket.draft.fields.kind = Kind::Stop;
    r.settle();
    assert!(r.click("Ask 121.45").is_empty());
    assert_eq!(r.ticket.draft.fields.trigger, "121.45");
    Arc::make_mut(&mut r.s.quote).delayed = true;
    r.settle();
    assert!(r.click("Bid 121.42").is_empty());
    assert_eq!(r.ticket.draft.fields.trigger, "121.45");
}

#[test]
fn a_hidden_header_cannot_keep_an_open_editor_or_a_press() {
    let mut r = header();
    r.click("20");
    r.settle();
    assert!(r.words().iter().any(|t| t == "Apply"));
    r.ticket.visibility.quick = false;
    r.settle();
    r.ticket.visibility.quick = true;
    r.settle();
    assert!(!r.words().iter().any(|t| t == "Apply"));
    let at = r.at("BUY 121.45");
    r.frame(vec![Event::PointerMoved(at)]);
    // One frame can contain both pointer events on a quick click.
    let click = vec![pointer(at, true), pointer(at, false)];
    let out = r.frame(click.clone());
    assert!(matches!(
        &out[..],
        [Action::Review {
            approval: Approval::ShowConfirmation,
            ..
        }]
    ));
    r.settle();
    r.click("Cancel");
    r.settle();
    r.frame(vec![Event::PointerMoved(at)]);
    r.ticket.quick.interrupt();
    assert!(
        r.frame(click).is_empty(),
        "requires a previously displayed quote"
    );
}

#[test]
fn instant_limits_need_the_visible_whole_quantity_and_no_closing_steps() {
    let mut panel = Rig::new(Surface::Panel, 360., 740.);
    panel.s.instant = Some(panel.s.book.identity.clone());
    panel.settle();
    panel.ticket.mode = Mode::Quick;
    panel.ticket.quick.quantity = "10".into();
    panel.settle();
    assert!(matches!(
        panel.click("Buy market").as_slice(),
        [Action::Review {
            approval: Approval::ShowConfirmation,
            ..
        }]
    ));
    let mut full = Rig::new(Surface::Panel, 360., 740.);
    full.s.instant = Some(full.s.book.identity.clone());
    full.order(draft());
    full.settle();
    assert!(matches!(
        full.click("Review Buy 100 SAMP").as_slice(),
        [Action::Review {
            approval: Approval::ShowConfirmation,
            ..
        }]
    ));
    for case in 0..6 {
        let mut rig = header();
        let b = Arc::make_mut(&mut rig.s.book);
        b.position.reserved = Number::ZERO;
        b.position.protected = Number::ZERO;
        match case {
            0 => (),
            1 => b.position.reserved = Number::ONE,
            2 => b.position.protected = Number::ONE,
            3 => b.position.held = n("100.5"),
            4 => working(&mut rig.s),
            _ => {
                rig.ticket.quick.dollars = true;
                rig.ticket.quick.quantity = "500".into();
            }
        }
        rig.s.instant = Some(rig.s.book.identity.clone());
        rig.settle();
        let action = rig.click("SELL 121.42");
        let [Action::Review { approval, request }] = action.as_slice() else {
            panic!("case {case}")
        };
        assert_eq!(
            *approval,
            if case == 0 {
                Approval::Instant
            } else {
                Approval::ShowConfirmation
            },
            "case {case}"
        );
        assert!(request.sale());
        assert_eq!(request.quantity, if case == 5 { 4 } else { 20 });
    }
}

#[test]
fn dollar_quick_orders_show_exactly_the_quantity_used_by_each_button() {
    for (button, price, qty) in [
        ("Buy market", "121.45", 1),
        ("Sell market", "121.45", 1),
        ("Buy ask 121.45", "121.45", 1),
        ("Sell bid 121.42", "121.42", 2),
    ] {
        let mut r = Rig::new(Surface::Panel, 380., 750.);
        r.s.instant = Some(r.s.book.identity.clone());
        r.settle();
        r.ticket.mode = Mode::Quick;
        r.ticket.quick.quantity = "242.85".into();
        r.ticket.quick.dollars = true;
        r.settle();
        let words = r.words().join(" ");
        assert!(
            words.contains("Market orders and buys at the ask · Whole shares 1 at 121.45")
                && words.contains("Sells at the bid · Whole shares 2 at 121.42"),
            "{words}"
        );
        let action = r.click(button);
        let [
            Action::Review {
                request,
                approval: Approval::ShowConfirmation,
            },
        ] = action.as_slice()
        else {
            panic!("{button}")
        };
        assert_eq!(request.quantity, qty);
        let conversion = request.conversion.as_ref().unwrap();
        assert_eq!(conversion.price, n(price));
        assert_eq!(conversion.left, n("242.85") - Number::from(qty) * n(price));
    }
}
