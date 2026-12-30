use super::*;
use crate::model::ticket::fixtures::*;
use crate::ui::trade::ticket::tests::{Rig, Surface, key, pointer};
use egui::{Event as Input, pos2, vec2};

const SEND: &str = "Transmit paper order";
const READ: &str = "Read the full review to continue.";

fn ready(draft: Draft) -> Rig {
    let mut rig = Rig::new(Surface::Dialog, 850., 860.);
    rig.open(draft);
    rig.read_review();
    rig
}

impl Rig {
    pub(in crate::ui::trade::ticket) fn read_review(&mut self) {
        self.settle();
        for _ in 0..64 {
            let r = self.ticket.review.as_ref().expect("review still open");
            if r.shown.is_some() {
                return;
            }
            assert!(self.click(READ).is_empty());
            self.settle();
        }
        panic!("Could not read to the end: {:?}", self.words());
    }

    pub(in crate::ui::trade::ticket) fn agree(&mut self, starts_with: &str) {
        let words = self
            .words()
            .into_iter()
            .find(|s| s.starts_with(starts_with))
            .unwrap_or_else(|| panic!("Missing consent for {starts_with}: {:?}", self.words()));
        let window = self.screen.ctx.content_rect();
        let center = window.center();
        let width = (window.width() - 16.).min(560.);
        let at = pos2(center.x + width * 0.5 - 44., self.at(&words).y);
        self.press(at);
        assert!(self.frame(vec![pointer(at, false)]).is_empty());
        self.settle();
    }
}

#[test]
fn cannot_confirm_by_jumping_past_pages_or_before_an_explicit_yes() {
    for height in [480., 220.] {
        let mut rig = Rig::new(Surface::Dialog, 320., height);
        rig.open(bracket());
        rig.settle();
        if height > 220. {
            assert!(rig.click(SEND).is_empty());
        }
        rig.scroll(pos2(150., height / 2.), -4000.);
        assert!(rig.ticket.review.as_ref().unwrap().shown.is_none());
        if height > 220. {
            assert!(rig.click(SEND).is_empty());
        }
        rig.read_review();
        assert!(rig.click(SEND).is_empty());
        rig.scroll(pos2(150., height / 2.), -4000.);
        rig.agree("I accept that up to");
        let actions = rig.click(SEND);
        assert!(
            matches!(actions.as_slice(), [Action::SendConfirmed(c)] if c.accepted_gap() == Some((30,100)) && !c.accepted_master())
        );
    }
}

#[test]
fn the_master_and_gap_get_separate_answers_for_the_same_single_use_plan() {
    let mut d = bracket();
    d.stops = vec![
        step_at(Kind::Stop, "118", "50"),
        step_at(Kind::Stop, "117", "50"),
    ];
    let mut rig = ready(d);
    let p = rig.s.reply.clone().unwrap();
    assert!(rig.click(SEND).is_empty());
    rig.agree("I accept the closest stop");
    assert!(rig.click(SEND).is_empty());
    rig.agree("I accept that up to");
    let actions = rig.click(SEND);
    assert!(
        matches!(actions.as_slice(),[Action::SendConfirmed(c)] if c.plan()==p.as_ref() && c.accepted_master() && c.accepted_gap()==Some((30,100)))
    );
    rig.ticket.open(&rig.s, p.clone(), p.request.clone());
    assert!(rig.ticket.review.is_none());
    assert_eq!(rig.ticket.notice, Some(Issue::Duplicate));
}

#[test]
fn a_shown_review_can_be_confirmed_by_click_but_never_by_enter() {
    let mut rig = ready(draft());
    assert!(rig.click(SEND).is_empty());
    rig.agree("I understand");
    assert!(rig.ticket.review.as_ref().unwrap().consent.unprotected);
    let at = rig.at(SEND);
    rig.press(at);
    assert!(
        rig.frame(vec![key(Key::Enter, true), pointer(at, false)])
            .is_empty()
    );
    for k in [
        Key::Enter,
        Key::Tab,
        Key::Enter,
        Key::Tab,
        Key::Enter,
        Key::Tab,
        Key::Enter,
    ] {
        assert!(rig.frame(vec![key(k, true)]).is_empty());
        assert!(rig.frame(vec![key(k, false)]).is_empty());
        if rig.ticket.review.is_none() {
            break;
        }
    }
    let mut rig = ready(draft());
    rig.agree("I understand");
    assert!(
        rig.ticket
            .review
            .as_ref()
            .unwrap()
            .allowed(&rig.s, rig.screen.ctx.cumulative_frame_nr()),
        "not allowed just before send"
    );
    let sent = rig.click(SEND);
    assert!(matches!(sent.as_slice(), [Action::SendConfirmed(c)] if c.accepted_unprotected()));
}

fn upset(s: &mut Snapshot, which: usize) {
    match which {
        0 => s.state = State::Loading,
        1 => s.state = State::Lost("Offline".into()),
        2 => s.state = State::ReadOnly("Read only".into()),
        3 => s.state = State::Asleep,
        4 => s.privacy = true,
        5 => s.replay = true,
        6 => s.reply = None,
        7 => s.now += 60_001,
        8 => Arc::make_mut(&mut s.market).contract.listing = Listing::Canadian,
        9 => Arc::make_mut(&mut s.market).contract.conid += 1,
        10 => Arc::make_mut(&mut s.book).identity.generation += 1,
        11 => Arc::make_mut(&mut s.book).position.held += Number::ONE,
        12 => Arc::make_mut(&mut s.book).position.reserved += Number::ONE,
        13 => Arc::make_mut(&mut s.book).journal_ok = false,
        14 => Arc::make_mut(&mut s.book).exercise_conflict = true,
        15 => Arc::make_mut(&mut s.book).unconfirmed = true,
        16 => Arc::make_mut(&mut s.book).revision += 1,
        17 => s.accounts = Arc::default(),
        18 => Arc::make_mut(s.reply.as_mut().unwrap()).id += 1,
        19 => {
            Arc::make_mut(s.reply.as_mut().unwrap())
                .regular
                .maintenance
                .after = None
        }
        20 => Arc::make_mut(s.reply.as_mut().unwrap()).decision = Decision::Incomplete,
        21 => {
            Arc::make_mut(s.reply.as_mut().unwrap()).decision =
                Decision::WarningOnly("Warning".into())
        }
        22 => Arc::make_mut(s.reply.as_mut().unwrap()).layout.legs = Arc::default(),
        23 => {
            Arc::make_mut(s.reply.as_mut().unwrap()).decision = Decision::Refused {
                code: 201,
                reason: "Refused".into(),
            }
        }
        24 => Arc::make_mut(&mut s.book).identity.account.environment = Some(Environment::Live),
        25 => Arc::make_mut(&mut s.market).contract.multiplier = Number::TEN,
        26 => s.header_account = Some("DIFFERENT".into()),
        27 => Arc::make_mut(&mut s.quote).delayed = true,
        28 => {
            let q = Arc::make_mut(&mut s.quote);
            q.bid.as_mut().unwrap().price = n("121.39");
            q.ask.as_mut().unwrap().price = n("121.40");
        }
        29 => Arc::make_mut(&mut s.quote).ask.as_mut().unwrap().price = n("140"),
        _ => unreachable!(),
    }
}

#[test]
fn a_transient_or_last_instant_change_permanently_invalidates_the_review() {
    for which in 0..30 {
        let mut rig = ready(draft());
        rig.agree("I understand");
        assert!(
            rig.ticket
                .review
                .as_ref()
                .unwrap()
                .allowed(&rig.s, rig.screen.ctx.cumulative_frame_nr())
        );
        let good = rig.s.clone();
        let at = rig.at(SEND);
        rig.press(at);
        upset(&mut rig.s, which);
        if which % 2 == 0 {
            assert!(rig.frame(vec![]).is_empty());
            rig.s = good;
        }
        assert!(
            rig.frame(vec![pointer(at, false)]).is_empty(),
            "case {which}"
        );
        assert!(rig.ticket.review.as_ref().is_none_or(|r| r.void.is_some()));
    }
}

struct Cases(u64);
impl Cases {
    fn pick(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 32) as usize) % n
    }
}

#[test]
fn random_attempts_require_a_prior_display_all_answers_and_the_unchanged_acceptance() {
    let mut rng = Cases(43);
    let mut s = sample();
    let mut passed = 0;
    for round in 0..20_000 {
        let mut d = match round % 3 {
            0 => draft(),
            _ => bracket(),
        };
        if round % 3 == 2 {
            d.stops = vec![
                step_at(Kind::Stop, "118", "50"),
                step_at(Kind::Stop, "116", "50"),
            ];
        }
        let req = d.request(&s, false).unwrap();
        let p = Arc::new(accepted(&s, req));
        s.reply = Some(p.clone());
        let mut r = Review::new(&s, p.clone(), p.request.clone()).unwrap();
        let mut changed = s.clone();
        let which = rng.pick(35);
        if which < 30 {
            upset(&mut changed, which);
        }
        let history = rng.pick(4);
        r.shown = match history {
            0 => None,
            1 => Some(10),
            2 => Some(11),
            _ => Some(9),
        };
        let flags = rng.pick(8);
        r.consent = Consent {
            gap: flags & 1 != 0,
            master: flags & 2 != 0,
            unprotected: flags & 4 != 0,
        };
        let was_valid = rng.pick(5) != 0;
        if !was_valid {
            r.void = Some(Issue::Changed);
        }
        let answers = match round % 3 {
            0 => flags & 4 != 0,
            1 => flags & 1 != 0,
            _ => flags & 3 == 3,
        };
        let should_pass = which >= 30 && was_valid && history == 3 && answers;
        let result = r.finish(&changed, 10);
        assert_eq!(
            result.is_some(),
            should_pass,
            "round {round}, change {which}, answers {flags}"
        );
        passed += usize::from(result.is_some());
    }
    assert!(passed > 100);
}

#[test]
fn random_pointer_and_keyboard_sequences_cannot_skip_the_review() {
    let mut rng = Cases(212);
    let mut rig = Rig::new(Surface::Dialog, 850., 860.);
    let mut pressed = None;
    for _ in 0..550 {
        if rig.ticket.review.is_none() {
            // New review, fresh book and a preview requested after the interruption.
            if let Some(at) = rig.ticket.preview_after {
                rig.s.now = at + 4_000;
                let b = Arc::make_mut(&mut rig.s.book);
                b.position.at = rig.s.now;
                b.complete_at = rig.s.now;
            }
            rig.open(bracket());
            pressed = None;
        }
        let before = rig.s.clone();
        let r = rig.ticket.review.as_ref().unwrap();
        let eligible = r.shown.is_some()
            && r.void.is_none()
            && r.consent.gap
            && r.plan.decision == Decision::Accepted;
        let mut input = vec![];
        let mut at = pos2(rng.pick(850) as f32, rng.pick(860) as f32);
        if rng.pick(3) == 0 && rig.words().iter().any(|t| t == SEND) {
            at = rig.at(SEND);
        }
        match rng.pick(10) {
            0..=3 => input.push(Input::PointerMoved(at)),
            4..=6 => {
                if let Some(first) = pressed.take() {
                    input.push(pointer(first, false));
                } else {
                    pressed = Some(at);
                    input.push(Input::PointerMoved(at));
                    input.push(pointer(at, true));
                }
            }
            7 => {
                let k = [Key::Enter, Key::Tab, Key::Space, Key::Escape][rng.pick(4)];
                input.extend([key(k, true), key(k, false)]);
            }
            8 => {
                input.push(Input::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    delta: vec2(0., rng.pick(1000) as f32 - 500.),
                    modifiers: egui::Modifiers::NONE,
                });
            }
            _ => {
                let change = rng.pick(30);
                if rig.s.reply.is_some() {
                    upset(&mut rig.s, change);
                }
            }
        }
        let enter = input.iter().any(|i| {
            matches!(
                i,
                Input::Key {
                    key: Key::Enter,
                    ..
                }
            )
        });
        let output = rig.frame(input);
        for a in output {
            if let Action::SendConfirmed(c) = a {
                assert!(eligible && !enter && c.accepted_gap() == Some((30, 100)));
                assert_eq!(rig.s.reply.as_deref(), Some(c.plan()));
                assert!(c.plan().check(&rig.s, &c.plan().request).is_ok());
            }
        }
        rig.s = before;
    }
}

#[test]
fn a_refusal_or_incomplete_answer_is_explained_without_a_plan() {
    let mut rig = Rig::new(Surface::Panel, 480., 880.);
    rig.order(draft());
    let p = Arc::make_mut(rig.s.reply.as_mut().unwrap());
    p.id = 0;
    p.decision = Decision::Refused {
        code: 201,
        reason: "Refused (fixture)".into(),
    };
    p.layout.legs = Arc::default();
    rig.settle();
    assert!(
        rig.words()
            .iter()
            .any(|t| t.contains("IBKR 201 · Refused (fixture)"))
    );
    assert!(rig.click("Review Buy 100 SAMP").is_empty());
    assert!(rig.ticket.review.is_none());
    let p = Arc::make_mut(rig.s.reply.as_mut().unwrap());
    p.decision = Decision::Incomplete;
    p.regular.maintenance.after = None;
    p.extended.as_mut().unwrap().equity.change = None;
    p.commission = None;
    p.rate = None;
    rig.settle();
    let words = rig.words();
    for label in [
        "Maintenance margin",
        "After",
        "Extended hours",
        "Equity with loan",
        "Change",
        "Commission",
        "Current FX rate · IBKR",
    ] {
        assert!(
            words.iter().any(|t| t == label),
            "{label} missing in {words:?}"
        );
    }
    assert!(rig.click("Review Buy 100 SAMP").is_empty());
    assert!(rig.ticket.review.is_none());
}

#[test]
fn account_warning_is_masked_and_a_disconnect_leaves_only_close() {
    let mut rig = Rig::new(Surface::Dialog, 650., 950.);
    rig.s.header_account = Some("FIXTURE9081".into());
    let b = Arc::make_mut(&mut rig.s.book);
    b.identity.account.code = "FIXTURE0643".into();
    rig.s.accounts = vec![b.identity.account.clone()].into();
    rig.open(draft());
    rig.settle();
    let words = rig.words().join(" ");
    assert!(!words.contains("FIXTURE"));
    assert!(words.contains("••9081") && words.contains("••0643"));
    rig.read_review();
    rig.s.state = State::Lost("No connection".into());
    rig.settle();
    let words = rig.words();
    assert!(words.iter().any(|t| t == "No connection"));
    assert!(
        words
            .iter()
            .all(|t| !matches!(t.as_str(), SEND | "Refresh preview" | "Back" | "Cancel"))
    );
    assert!(rig.click("Close").is_empty());
    assert!(rig.ticket.review.is_none());
}

#[test]
fn refresh_waits_for_a_new_plan_then_requires_a_new_read_and_consent() {
    for back in [false, true] {
        let mut rig = ready(bracket());
        rig.agree("I accept that up to");
        assert!(!rig.ticket.can_sleep());
        rig.s.now += 61_000;
        let b = Arc::make_mut(&mut rig.s.book);
        b.complete_at = rig.s.now;
        b.position.at = rig.s.now;
        rig.settle();
        let actions = rig.click("Refresh preview");
        let [Action::Preview(request)] = actions.as_slice() else {
            panic!("missing preview")
        };
        rig.settle();
        assert!(rig.words().iter().any(|t| t == "Waiting for IBKR preview…"));
        assert!(
            !rig.words()
                .iter()
                .any(|t| t == SEND || t == "Refresh preview")
        );
        assert!(!rig.ticket.can_sleep());
        assert!(rig.frame(vec![key(Key::Enter, true)]).is_empty());
        assert!(rig.frame(vec![key(Key::Enter, false)]).is_empty());
        rig.s.now += 3_000;
        let mut next = accepted(&rig.s, (**request).clone());
        // A changed timestamp on the previous plan is not a fresh plan.
        rig.s.reply = Some(Arc::new(next.clone()));
        rig.settle();
        assert!(rig.ticket.pending.is_some());
        if back {
            assert!(rig.click("Back").is_empty());
            assert!(rig.ticket.can_sleep());
        }
        next.id = 2;
        rig.s.reply = Some(Arc::new(next));
        rig.settle();
        if back {
            assert!(rig.ticket.review.is_none());
            continue;
        }
        let review = rig.ticket.review.as_ref().unwrap();
        assert_eq!(review.plan.id, 2);
        assert!(!review.consent.gap && review.shown.is_none());
        assert!(rig.click(SEND).is_empty());
        rig.read_review();
        assert!(rig.click(SEND).is_empty());
        rig.agree("I accept that up to");
        assert!(matches!(rig.click(SEND).as_slice(),[Action::SendConfirmed(c)] if c.plan().id==2));
        assert!(rig.ticket.can_sleep());
    }
}

#[test]
fn history_selection_asks_for_just_that_series_and_never_borrows_another() {
    let mut rig = Rig::new(Surface::Dialog, 800., 900.);
    rig.open(bracket());
    rig.settle();
    let s = &rig.s;
    let source = s.history.clone().unwrap();
    let stamp = labels::local(s, source.samples.last().unwrap().at).unwrap();
    let plotted = |r: &Rig| r.words().iter().any(|w| w.contains(&stamp));
    assert!(plotted(&rig));
    for (label, period) in [
        ("1W", Period::Week),
        ("1M", Period::Month),
        ("1Y", Period::Year),
        ("5Y", Period::FiveYears),
    ] {
        assert!(rig.click(label).is_empty());
        rig.settle();
        assert_eq!(rig.ticket.wants(&rig.s).unwrap().history, Some(period));
        assert!(!plotted(&rig));
        let mut h = (*source).clone();
        h.period = period;
        h.conid += 1;
        rig.s.history = Some(Arc::new(h.clone()));
        rig.settle();
        assert!(!plotted(&rig));
        h.conid -= 1;
        rig.s.history = Some(Arc::new(h.clone()));
        rig.settle();
        assert!(plotted(&rig));
        Arc::make_mut(&mut h.samples).last_mut().unwrap().at = rig.s.now + 1;
        rig.s.history = Some(Arc::new(h));
        rig.settle();
        assert!(rig.words().iter().any(|w| w == "No data"));
    }
    assert!(rig.click("Back").is_empty());
    assert!(rig.ticket.wants(&rig.s).unwrap().history.is_none());
}

#[test]
fn margin_picker_never_reuses_the_other_periods_figures() {
    for extended in [true, false] {
        let mut rig = Rig::new(Surface::Dialog, 790., 880.);
        rig.order(bracket());
        if !extended {
            Arc::make_mut(rig.s.reply.as_mut().unwrap()).extended = None;
        }
        let p = rig.s.reply.clone().unwrap();
        rig.ticket.open(&rig.s, p.clone(), p.request.clone());
        rig.read_review();
        let has = |rig: &Rig, n: i32| rig.words().contains(&labels::number(Some(n.into())));
        assert!(has(&rig, 14_000) && !has(&rig, 15_500));
        assert!(rig.click("Extended hours").is_empty());
        rig.settle();
        assert!(!has(&rig, 14_000));
        assert_eq!(has(&rig, 15_500), extended);
        assert_eq!(
            rig.words().iter().any(|t| t == "— Not provided by IBKR"),
            !extended
        );
        assert!(rig.click("Regular").is_empty());
        rig.settle();
        assert!(has(&rig, 14_000) && !has(&rig, 15_500));
    }
}

#[test]
fn transmit_takes_a_deliberate_space_only_after_tabbing_to_it() {
    let mut rig = ready(bracket());
    rig.agree("I accept that up to");
    let id = rig
        .screen
        .ctx
        .memory(|m| m.top_modal_layer().unwrap().id.with("transmit"));
    let focused = |r: &Rig| r.screen.ctx.memory(|m| m.has_focus(id));
    assert!(!focused(&rig));
    // Hold Space before moving focus. egui derives key repeat from key-down state.
    assert!(rig.frame(vec![key(Key::Space, true)]).is_empty());
    for _ in 0..20 {
        assert!(
            rig.frame(vec![key(Key::Tab, true), key(Key::Tab, false)])
                .is_empty()
        );
        if focused(&rig) {
            break;
        }
    }
    assert!(
        focused(&rig),
        "transmit must be reachable from the keyboard"
    );
    rig.settle();
    let repeat = key(Key::Space, true);
    let mut modified = key(Key::Space, true);
    if let Input::Key { modifiers, .. } = &mut modified {
        *modifiers = egui::Modifiers::CTRL;
    }
    for event in [repeat, modified, key(Key::Enter, true)] {
        assert!(
            rig.frame(vec![
                event.clone(),
                key(Key::Space, false),
                key(Key::Enter, false)
            ])
            .is_empty(),
            "{event:?}"
        );
    }
    let sent = rig.frame(vec![key(Key::Space, true), key(Key::Space, false)]);
    assert!(
        matches!(sent.as_slice(),[Action::SendConfirmed(c)] if c.accepted_gap()==Some((30,100)))
    );
    assert!(rig.frame(vec![key(Key::Space, true)]).is_empty());
}

#[test]
fn the_review_identifies_the_master_before_and_after_and_distinct_order_deadlines() {
    let mut rig = Rig::new(Surface::Dialog, 760., 1600.);
    let mut d = bracket();
    let expiry = rig.s.now + 7200_000;
    let later = expiry + 365 * 86400_000 + 21_000;
    d.tif = Tif::Gtd(expiry);
    d.exit_tif = Tif::Gtd(later);
    let route = &mut Arc::make_mut(&mut Arc::make_mut(&mut rig.s.market).routes)[0];
    let mut choices = route.choices.to_vec();
    choices.extend([
        (Kind::Limit, d.tif, Session::Regular),
        (Kind::Limit, d.exit_tif, Session::Regular),
        (Kind::Stop, d.exit_tif, Session::Regular),
    ]);
    route.choices = choices.into();
    rig.open(d);
    rig.settle();
    let words = rig.words().join(" | ");
    let events = [
        "Master stop",
        "Sell 100 · Stop 117.50",
        "After entry ends",
        "SL1 · OCA-2 #3",
        "TP3 · OCA-2 #3",
        "Retained stop · SL1 · #1",
        "Sell 50 · Stop 117.50",
    ];
    let mut tail = &*words;
    for text in events {
        tail = tail
            .split_once(text)
            .unwrap_or_else(|| panic!("{text} missing from {tail}"))
            .1;
    }
    for (year, at) in [("2026", expiry), ("2027", later)] {
        assert!(
            words.contains(year) && words.contains(&labels::clock(&rig.s, at)),
            "{words}"
        );
    }
    assert!(
        words.contains("-390.00 USD / -540.23 CAD") && words.contains("-195.00 USD / -270.11 CAD")
    );
}
