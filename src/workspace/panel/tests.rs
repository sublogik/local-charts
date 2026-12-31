use super::change::SlotChange;
use super::draw::SlotAsk;
use super::moving::Request;
use super::view::PanelAction;
use super::*;
use crate::host::portfolio::PortfolioHost;
use crate::host::portfolio::card::PortfolioCardEnv;
use crate::model::drawings::synced::Reach;
use crate::model::panel::slot::SlotLink;
use crate::model::portfolio::format::MASK;
use crate::model::tab::link::{LinkSignal, LinkToggles, MemberId};
use crate::model::{DrawingCommand, PersistedChart};
use crate::service::fx::FxRateService;
use crate::service::portfolio::quotes::PortfolioQuoteFeed;
use crate::service::watchlist_quotes::{Config, QuoteProvider, Supply};
use crate::workspace::WorkspaceAction;
use crate::workspace::chart::snapshot::select_tests::Rig;
use crate::workspace::test_support::empty_workspace;
use local_charts_market::error::ProviderError;
use local_charts_market::venue::quotes::{Outcome, QuoteRequest};
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, InstrumentId, Listing, Timeframe};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the app's own tests do to a tab, without its controls.
impl ChartWorkspace {
    pub(crate) fn add_panel(&mut self, kind: PanelKind, ctx: &egui::Context) {
        self.change_slots(SlotChange::Add(kind), ctx);
    }

    pub(crate) fn stack_panel(&mut self, place: u64, kind: PanelKind, ctx: &egui::Context) {
        self.change_slots(SlotChange::Stack { place, kind }, ctx);
    }

    pub(crate) fn link_place(&mut self, place: u64, group: u32, ctx: &egui::Context) {
        let link = SlotLink::Group(group);
        self.change_slots(SlotChange::Link { place, link }, ctx);
    }

    /// Whether a change waits for an answer.
    pub(crate) fn is_asking(&self) -> bool {
        self.panels.asking.is_some()
    }

    pub(crate) fn answer_with_new_layout(&mut self, name: &str, ctx: &egui::Context) {
        self.save_apart_and_change(name.into(), ctx);
    }

    pub(crate) fn answer_with_conversion(&mut self, ctx: &egui::Context) {
        self.convert_and_change(ctx);
    }

    pub(crate) fn save_as(&mut self, name: &str) -> u64 {
        assert!(self.save_named(name.into(), None));
        self.layout.active_view_id().expect("saved")
    }

    pub(crate) fn save_open_layout(&mut self) -> bool {
        self.save_active(crate::workspace::layout::SaveMode::Manual)
    }

    pub(crate) fn open_layout(&mut self, id: u64, ctx: &egui::Context) {
        self.request_open_saved_view(id, ctx);
    }

    pub(crate) fn save_template(&mut self, name: &str) {
        self.save_as_template(name.into());
    }

    pub(crate) fn open_template(&mut self, id: u64, ctx: &egui::Context) {
        self.request_template(id, ctx);
    }

    pub(crate) fn panel_ids(&self) -> Vec<u64> {
        self.panels.slots.panels().map(|panel| panel.id).collect()
    }

    pub(crate) fn chart_ids(&self) -> Vec<u64> {
        self.charts.iter().map(|chart| chart.id).collect()
    }

    pub(crate) fn arrangement(&self) -> Arrangement {
        self.panels.slots.clone()
    }

    pub(crate) fn shown_shared_ids(&self) -> Vec<u64> {
        let drawings = self.charts[0].drawings.iter();
        drawings.map(|drawing| drawing.id()).collect()
    }

    pub(crate) fn shown_shared(&self) -> usize {
        self.shown_shared_ids().len()
    }

    pub(crate) fn remove_shown(&mut self, id: u64) {
        let chart = self.charts[0].id;
        self.apply_planned_drawings(chart, vec![DrawingCommand::Remove(id)], 0);
    }

    pub(crate) fn make_global(&mut self, id: u64) {
        let chart = self.charts[0].id;
        self.share_drawings(chart, &[id], Some(Reach::Global));
    }

    pub(crate) fn has_own_window(&self) -> bool {
        self.panels.own_window
    }

    /// The requests filed with the app since it last looked.
    pub(crate) fn take_panel_requests(&mut self) -> Vec<Request> {
        let filed = std::mem::take(&mut self.error_outbox);
        filed
            .into_iter()
            .filter_map(|action| match action {
                WorkspaceAction::Panel(request) => Some(request),
                _ => None,
            })
            .collect()
    }
}

fn btc() -> InstrumentId {
    InstrumentId::new(DataSource::Binance, "BTCUSDT")
}

fn item(symbol: &str) -> WatchlistInstrument {
    WatchlistInstrument::from_market(DataSource::Binance, symbol, symbol)
}

/// Nothing asks the network for a price.
struct NoNetwork;

impl QuoteProvider for NoNetwork {
    fn supply(&self, _: Listing) -> Supply {
        Supply::Polled
    }

    fn quotes(&self, _: Listing, _: &[QuoteRequest]) -> Result<Outcome, ProviderError> {
        Ok(Outcome::default())
    }

    fn batch_size(&self, _: Listing) -> usize {
        usize::MAX
    }

    fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
        None
    }
}

fn quiet(rig: &mut Rig) {
    let book = rig.workspace.quote_book.clone();
    let config = Config::default();
    rig.workspace.quote_coordinator = WatchlistQuoteCoordinator::with_provider(
        book,
        Arc::new(|| {}),
        Arc::new(NoNetwork),
        config,
    );
}

fn symbols(workspace: &ChartWorkspace) -> Vec<&str> {
    workspace.charts.iter().map(|c| c.symbol.as_str()).collect()
}

fn places(workspace: &ChartWorkspace) -> Vec<u64> {
    let columns = workspace.columns.iter();
    columns
        .flat_map(|column| column.chart_ids().iter().copied())
        .collect()
}

#[test]
fn a_panel_stands_in_the_grid_and_leaves_no_trace_when_closed() {
    let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT"]);
    let ctx = rig.ctx.clone();
    let before = rig.workspace.persisted();
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    assert_eq!(places(&rig.workspace).len(), 3);
    assert!(rig.workspace.is_dirty(), "a panel is part of the layout");
    rig.settle();
    let panel = rig.workspace.panel_ids()[0];

    rig.workspace
        .stack_panel(rig.ids[0], PanelKind::Performance, &ctx);
    rig.settle();
    let stacked = rig.workspace.panel_ids()[1];
    assert!(rig.workspace.is_behind(rig.ids[0]));
    assert_eq!(
        places(&rig.workspace).len(),
        3,
        "it took no place of its own"
    );
    // The chart is still one of the tab's, and going to it brings it forward.
    rig.workspace.focus_chart(rig.ids[0]);
    assert!(!rig.workspace.is_behind(rig.ids[0]));

    rig.workspace.close_content(panel);
    rig.workspace.close_content(stacked);
    let after = rig.workspace.persisted();
    assert_eq!(after.columns, before.columns);
    assert_eq!(after.panels, None);
    assert!(!rig.workspace.is_dirty());
}

#[test]
fn closing_a_stacked_chart_shows_what_is_beside_it_and_keeps_the_place() {
    let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT"]);
    let ctx = rig.ctx.clone();
    let [first, second] = [rig.ids[0], rig.ids[1]];
    let join = SlotChange::Join {
        content: second,
        place: first,
    };
    rig.workspace.change_slots(join, &ctx);
    rig.settle();
    assert_eq!(places(&rig.workspace).len(), 1);
    assert_eq!(rig.workspace.resolved_focused_id(), Some(second));
    assert_eq!(rig.workspace.charts_by_place(), [first, second]);
    rig.workspace.remove_chart(second);
    assert_eq!(symbols(&rig.workspace), ["BTCUSDT"]);
    assert_eq!(rig.workspace.resolved_focused_id(), Some(first));
    // One chart and nothing else: written as it always was.
    assert_eq!(places(&rig.workspace), [first]);
    assert_eq!(rig.workspace.persisted().panels, None);
}

#[test]
fn a_saved_chart_layout_takes_no_panel_before_the_person_has_answered() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    let old = rig.workspace.save_as("Mine");
    let stored = |rig: &Rig| lock(&rig.workspace.store).saved_view(old).unwrap();
    let before = stored(&rig);

    rig.workspace.add_panel(PanelKind::Screener, &ctx);
    assert!(rig.workspace.is_asking());
    assert!(!rig.workspace.has_panels());
    rig.workspace.drop_panel_question();
    assert!(!rig.workspace.is_dirty());

    rig.workspace.add_panel(PanelKind::Screener, &ctx);
    rig.workspace
        .answer_with_new_layout("Mine with a screener", &ctx);
    assert!(rig.workspace.has_panels() && !rig.workspace.is_dirty());
    let new = rig.workspace.layout.active_view_id().unwrap();
    assert_ne!(new, old);
    assert_eq!(stored(&rig), before, "the old layout is as it was");
    // The layout holds panels now: the next one asks nothing.
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    assert!(!rig.workspace.is_asking());

    rig.workspace.save_open_layout();
    rig.workspace.open_layout(old, &ctx);
    assert!(!rig.workspace.has_panels());
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    rig.workspace.answer_with_conversion(&ctx);
    assert_eq!(rig.workspace.layout.active_view_id(), Some(old));
    assert!(rig.workspace.save_open_layout());
    assert_eq!(stored(&rig).panels.unwrap().panels().count(), 1);
    assert_eq!(lock(&rig.workspace.store).layouts().len(), 2);
}

#[test]
fn a_tab_that_opened_the_layout_before_its_panel_does_not_save_the_panel_away() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    let id = rig.workspace.save_as("Shared");
    let mut other = ChartWorkspace::empty(
        2,
        Timeframe::DAY_1,
        rig.workspace.watchlist.clone(),
        rig.workspace.quote_book.clone(),
        rig.workspace.quote_coordinator.clone(),
        rig.workspace.store.clone(),
    );
    other.open_layout(id, &ctx);
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    rig.workspace.answer_with_conversion(&ctx);
    rig.workspace.save_open_layout();
    let panels = rig.workspace.panel_ids();

    other.shared_timeframe = Timeframe::HOUR_4;
    assert!(other.save_open_layout());
    let saved = lock(&other.store).saved_view(id).unwrap();
    assert_eq!(saved.timeframe, Timeframe::HOUR_4);
    let kept: Vec<u64> = saved.panels.unwrap().panels().map(|p| p.id).collect();
    assert_eq!(kept, panels);
    assert!(other.has_panels());
}

#[test]
fn a_template_opens_as_a_new_layout_without_drawings() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    rig.workspace.add_panel(PanelKind::Performance, &ctx);
    rig.workspace.save_template("Desk");
    let template = lock(&rig.workspace.store).layout_templates()[0].clone();
    assert_eq!(lock(&rig.workspace.store).layouts().len(), 0);

    let mut other = empty_workspace(5);
    other.store = rig.workspace.store.clone();
    other.open_template(template.id, &ctx);
    assert!(other.has_panels());
    assert_eq!(other.layout.active_view_id(), None);
    other.save_as("From the desk");
    assert_eq!(
        lock(&other.store).layout_template(template.id),
        Some(template),
        "a layout made from it leaves it alone"
    );
}

// MARK: Links

#[test]
fn a_slot_with_a_link_of_its_own_is_out_of_the_layouts_links() {
    let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT", "XRPUSDT"]);
    let ctx = rig.ctx.clone();
    let [first, _, third] = [rig.ids[0], rig.ids[1], rig.ids[2]];
    rig.workspace.sync.symbol = true;
    rig.workspace.sync.timeframe = true;
    rig.workspace.link_place(third, 12, &ctx);
    rig.workspace.focus_chart(first);

    rig.workspace
        .open_watchlist_instrument(&item("ADAUSDT"), &ctx);
    assert_eq!(symbols(&rig.workspace), ["ADAUSDT", "ADAUSDT", "XRPUSDT"]);
    rig.workspace.apply_timeframe(Timeframe::HOUR_4, &ctx);
    let frames = |rig: &Rig| -> Vec<Timeframe> {
        let shared = rig.workspace.shared_timeframe;
        let charts = rig.workspace.charts.iter();
        charts.map(|c| c.timeframe_in(shared)).collect()
    };
    let (new, old) = (Timeframe::HOUR_4, Timeframe::DAY_1);
    assert_eq!(frames(&rig), [new, new, old]);

    // And the other way round.
    rig.workspace.focus_chart(third);
    rig.workspace
        .open_watchlist_instrument(&item("SOLUSDT"), &ctx);
    assert_eq!(symbols(&rig.workspace), ["ADAUSDT", "ADAUSDT", "SOLUSDT"]);
    rig.workspace.apply_timeframe(Timeframe::MINUTE_5, &ctx);
    assert_eq!(frames(&rig), [new, new, Timeframe::MINUTE_5]);

    let reached: Vec<u64> = rig
        .workspace
        .charts_a_pick_reaches()
        .map(|c| c.id)
        .collect();
    assert_eq!(reached, [third]);

    // Back in the tab's links it takes the tab's interval.
    let link = SlotLink::AsTab;
    let back = SlotChange::Link { place: third, link };
    rig.workspace.change_slots(back, &ctx);
    assert_eq!(frames(&rig), [new, new, new]);
    assert_eq!(rig.workspace.persisted().panels, None);
}

#[test]
fn a_row_clicked_in_a_panel_goes_to_its_group_and_nowhere_when_unlinked() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    let panel = rig.workspace.panel_ids()[0];
    let click = |rig: &mut Rig, symbol: &str| {
        let action = PanelAction::Open(item(symbol));
        let ask = SlotAsk::Panel { id: panel, action };
        rig.workspace.apply_slot_asks(vec![ask], &rig.ctx.clone());
    };
    // As the tab: it opens on the tab's chart.
    click(&mut rig, "ETHUSDT");
    assert_eq!(symbols(&rig.workspace), ["ETHUSDT"]);

    rig.workspace.link_place(panel, 3, &ctx);
    rig.workspace.take_all_link_signals();
    click(&mut rig, "SOLUSDT");
    assert_eq!(symbols(&rig.workspace), ["ETHUSDT"]);
    let said = rig.workspace.take_all_link_signals();
    let slot = rig.workspace.panels.slots.place_of(panel);
    assert_eq!(said.len(), 1);
    assert_eq!(said[0].0, MemberId::Slot { tab: 1, slot });
    assert!(matches!(&said[0].1[..], [LinkSignal::Market(m)] if m.instrument.symbol == "SOLUSDT"));

    let link = SlotLink::Unlinked;
    let unlink = SlotChange::Link { place: panel, link };
    rig.workspace.change_slots(unlink, &ctx);
    click(&mut rig, "ADAUSDT");
    assert_eq!(symbols(&rig.workspace), ["ETHUSDT"]);
    assert!(rig.workspace.take_all_link_signals().is_empty());
}

#[test]
fn a_group_tells_the_content_in_front_alone() {
    let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT"]);
    let ctx = rig.ctx.clone();
    let [first, second] = [rig.ids[0], rig.ids[1]];
    let join = SlotChange::Join {
        content: second,
        place: first,
    };
    rig.workspace.change_slots(join, &ctx);
    rig.workspace.link_place(second, 1, &ctx);
    let slot = rig.workspace.panels.slots.place_of(second);
    let target = MemberId::Slot { tab: 1, slot };
    let signal = LinkSignal::Market(Box::new(item("SOLUSDT")));
    assert!(rig.workspace.deliver_link(target, 1, &signal, &ctx));
    assert_eq!(symbols(&rig.workspace), ["BTCUSDT", "SOLUSDT"]);
    assert!(
        !rig.workspace.deliver_link(target, 1, &signal, &ctx),
        "the same event is applied once"
    );
}

// MARK: Moving

#[test]
fn a_content_leaves_and_comes_back_as_itself() {
    let mut home = Rig::new(&["BTCUSDT", "ETHUSDT"]);
    let ctx = home.ctx.clone();
    let chart = home.ids[1];
    let index = home.workspace.chart_index(chart).unwrap();
    let own = Some(Timeframe::HOUR_4);
    home.workspace.charts[index].own_timeframe = own;
    home.workspace.link_place(chart, 11, &ctx);
    let toggles = LinkToggles {
        interval: false,
        ..LinkToggles::default()
    };
    home.workspace.set_group_toggles(11, toggles);
    let before: PersistedChart = home.workspace.charts[index].persisted();

    let parcel = home.workspace.give_up(chart).expect("free to go");
    assert_eq!(symbols(&home.workspace), ["BTCUSDT"]);
    let mut own_tab = empty_workspace(9);
    own_tab.open_alone(parcel, &ctx);
    assert!(own_tab.is_alone() && !own_tab.is_dirty());
    assert_eq!(symbols(&own_tab), ["ETHUSDT"]);
    assert_eq!(
        own_tab.chart_ids(),
        [chart],
        "drawings and undo name it by id"
    );
    let member = own_tab.link_members().pop().unwrap();
    assert_eq!(member.id, MemberId::Window(9));
    assert_eq!(
        member.group,
        Some(crate::model::tab::link::GroupKey::Layout { tab: 1, number: 11 }),
        "still in the group of the layout it left"
    );
    assert!(!own_tab.group_toggles()[&11].interval);

    let content = own_tab.chart_ids()[0];
    let parcel = own_tab.give_up(content).unwrap();
    assert!(own_tab.is_spent());
    assert_eq!(own_tab.take_panel_requests(), [Request::CloseTab]);
    home.workspace.receive(parcel, &ctx);
    let index = home.workspace.chart_index(chart).expect("its old id");
    assert_eq!(home.workspace.charts[index].persisted(), before);
}

#[test]
fn a_chart_with_a_script_alert_stays() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let source = "//@version=6\nindicator(\"S\")";
    let alert = crate::model::alert::pine::PineAlertSubscription {
        id: 7,
        workspace_id: Some(1),
        chart_id: rig.ids[0],
        instance_id: None,
        script_id: None,
        script_name: "S".into(),
        source: source.into(),
        inputs: Default::default(),
        source_hash: crate::store::scripts::hash_source(source),
        symbol_key: "binance:BTCUSDT".into(),
        timeframe: "1d".into(),
        note: String::new(),
        state: crate::model::alert::pine::PineAlertState::Active,
        created_at_ms: 0,
        webhook_endpoint_ids: vec![],
        snapshot: None,
    };
    lock(&rig.workspace.store)
        .replace_pine_subscriptions(&[alert])
        .unwrap();
    assert!(rig.workspace.give_up(rig.ids[0]).is_none());
    assert_eq!(rig.workspace.charts.len(), 1);
}

// MARK: Sleep

/// The panels a tab alone can sleep with: each in turn, 100 times to sleep and awake again.
#[test]
fn a_hundred_sleeps_neither_grow_nor_lose_a_panel_and_wake_in_time() {
    for kind in PanelKind::OFFERED {
        let mut rig = Rig::new(&["BTCUSDT"]);
        let ctx = rig.ctx.clone();
        {
            let mut lists = lock(&rig.workspace.watchlist);
            let list = lists.lists()[0].id;
            for symbol in ["ETHUSDT", "SOLUSDT", "ADAUSDT"] {
                lists.add_to_list(list, item(symbol)).unwrap();
            }
        }
        quiet(&mut rig);
        let larder = SharedLarder::default();
        rig.workspace.set_larder(&larder);
        rig.workspace.watchlist_pane.set_visible(false);
        rig.workspace.add_panel(kind.clone(), &ctx);
        let panel = rig.workspace.panel_ids()[0];
        rig.settle();
        let settings = rig.workspace.arrangement();
        let mut now = Instant::now();
        let mut slowest = Duration::ZERO;
        let mut sizes = Vec::new();
        for _ in 0..100 {
            rig.workspace.rest_hidden(now);
            assert_ne!(
                rig.workspace.panels.seats[&panel].state,
                Wakefulness::Asleep
            );
            now += WARM_AND_A_BIT;
            rig.workspace.rest_hidden(now);
            assert_eq!(
                rig.workspace.panels.seats[&panel].state,
                Wakefulness::Asleep
            );
            sizes.push(larder.size());
            let woken = Instant::now();
            rig.frame(Vec::new());
            slowest = slowest.max(woken.elapsed());
            assert_ne!(
                rig.workspace.panels.seats[&panel].state,
                Wakefulness::Asleep
            );
            assert_eq!(larder.count(), 0, "what it kept is handed back");
            rig.settle();
        }
        assert_eq!(sizes.first(), sizes.last(), "{kind:?} grew: {sizes:?}");
        assert_eq!(rig.workspace.arrangement(), settings);
        println!(
            "{}: kept {} bytes asleep, slowest first frame {slowest:?}",
            kind.key(),
            sizes[0]
        );
        // The target is 100 ms in the app as built for people; a debug build is slower.
        assert!(
            slowest < Duration::from_millis(500),
            "{kind:?}: {slowest:?}"
        );
    }
}

const WARM_AND_A_BIT: Duration = Duration::from_secs(31);

#[test]
fn adopting_a_saved_watchlist_updates_the_already_open_view() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    quiet(&mut rig);
    let ctx = rig.ctx.clone();
    rig.workspace.watchlist_pane.set_visible(false);
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    let panel = rig.workspace.panel_ids()[0];
    rig.settle();
    let detail = |rig: &mut Rig| {
        let seat = rig.workspace.panels.seats.get_mut(&panel).unwrap();
        seat.view.lists().unwrap().shows_detail()
    };
    assert!(!detail(&mut rig));

    let mut slots = rig.workspace.arrangement();
    slots.panel_mut(panel).unwrap().set("detail", true);
    let columns = rig.workspace.columns.clone();
    rig.workspace.adopt_slots(slots, &columns);
    rig.settle();
    assert!(detail(&mut rig));
}

#[test]
fn a_hidden_panel_asks_for_nothing_at_once_and_a_closed_one_leaves_nothing() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    quiet(&mut rig);
    let list = lock(&rig.workspace.watchlist).lists()[0].id;
    let added = lock(&rig.workspace.watchlist).add_to_list(list, item("ETHUSDT"));
    added.unwrap();
    let larder = SharedLarder::default();
    rig.workspace.set_larder(&larder);
    rig.workspace.watchlist_pane.set_visible(false);
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    let panel = rig.workspace.panel_ids()[0];
    rig.settle();
    let asks = |rig: &Rig| rig.workspace.quote_coordinator.has_subscriptions();
    assert!(asks(&rig));
    let now = Instant::now();
    rig.workspace.rest_hidden(now);
    assert!(!asks(&rig), "warm keeps the data, not the requests");
    rig.frame(Vec::new());
    assert!(asks(&rig));
    rig.workspace.rest_hidden(now);
    assert!(!asks(&rig));
    rig.workspace.rest_hidden(now + WARM_AND_A_BIT);
    assert_eq!(larder.count(), 1);
    rig.workspace.close_content(panel);
    assert_eq!((larder.count(), larder.size()), (0, 0));
    assert!(rig.workspace.panels.seats.is_empty());

    // Closing a whole tab must retire its cached rows too, even if other tabs
    // keep using the same larder.
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    rig.settle();
    let now = Instant::now();
    rig.workspace.rest_hidden(now);
    rig.workspace.rest_hidden(now + WARM_AND_A_BIT);
    assert_eq!(larder.count(), 1);
    drop(rig);
    assert_eq!((larder.count(), larder.size()), (0, 0));
}

/// A panel whose data is not back yet.
struct StillLoading(Box<dyn PanelView>);

impl PanelView for StillLoading {
    fn wants(&self) -> view::Wants {
        self.0.wants()
    }
    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        self.0.show(ui, shots)
    }
    fn release(&mut self, quotes: &WatchlistQuoteCoordinator) {
        self.0.release(quotes);
    }
    fn sleep(&mut self, shots: &Snapshots<'_>) -> Kept {
        self.0.sleep(shots)
    }
    fn wake(&mut self, kept: Option<&Kept>) {
        self.0.wake(kept);
    }
    fn censor(&self, kept: &mut Kept, shots: &Snapshots<'_>) {
        self.0.censor(kept, shots);
    }
    fn is_ready(&mut self, _: &Snapshots<'_>, _: &egui::Context) -> bool {
        false
    }
}

/// The app's portfolios, as the cards see them.
fn card_env(workspace: &ChartWorkspace) -> (PortfolioCardEnv, Arc<Mutex<PortfolioHost>>) {
    let host = Arc::new(Mutex::new(PortfolioHost::load(workspace.store.clone())));
    let quotes = PortfolioQuoteFeed::new(
        workspace.quote_book.clone(),
        workspace.quote_coordinator.clone(),
        Arc::new(FxRateService::live(None)),
        Arc::new(|| {}),
    );
    (PortfolioCardEnv::new(host.clone(), quotes), host)
}

#[test]
fn amounts_hidden_while_the_performance_slept_stay_hidden_as_it_wakes() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    let (env, host) = card_env(&rig.workspace);
    rig.workspace.add_panel(PanelKind::Performance, &ctx);
    let id = rig.workspace.panel_ids()[0];
    let panel = rig.workspace.panel(id).unwrap().clone();
    let view = view::open(&panel, &rig.workspace.store, &rig.workspace.watchlist).unwrap();
    let said = Kept {
        rows: vec![vec!["All portfolios".into(), "$1,234,567".into()]],
        ..Kept::default()
    };
    let shown = |rig: &Rig| {
        let mut kept = said.clone();
        rig.workspace
            .with_shots(id, |shots| view.censor(&mut kept, shots));
        kept.rows[0].clone()
    };
    assert_eq!(
        shown(&rig),
        ["All portfolios", MASK],
        "no portfolio host yet"
    );
    rig.workspace.set_card_env(&env);
    assert_eq!(shown(&rig), said.rows[0]);
    lock(&host).set_privacy_mode(true);
    assert_eq!(shown(&rig), ["All portfolios", MASK]);

    // A newer preference format cannot authorize an old cached amount either.
    lock(&rig.workspace.store)
        .set_setting("portfolio.privacyMode", &"unknown")
        .unwrap();
    assert_eq!(shown(&rig), ["All portfolios", MASK]);
    // And so it is drawn while its data is not back.
    let view = Box::new(StillLoading(view));
    rig.workspace.panels.seats.insert(
        id,
        Seat {
            view,
            state: Wakefulness::Live,
            kept: Some(said.clone()),
        },
    );
    rig.frame(Vec::new());
    assert!(rig.words.iter().any(|word| word == MASK), "{:?}", rig.words);
    assert!(!rig.words.iter().any(|word| word.contains("1,234,567")));
}

#[test]
fn one_watchlist_of_a_tab_is_live_and_the_others_offer_to_be() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    rig.workspace.watchlist_pane.set_visible(false);
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    rig.settle();
    rig.workspace.add_panel(PanelKind::Watchlist, &ctx);
    rig.settle();
    let [first, second] = rig.workspace.panel_ids()[..] else {
        panic!("two panels")
    };
    let live = |rig: &Rig| -> Vec<u64> { rig.workspace.panels.seats.keys().copied().collect() };
    assert_eq!(live(&rig), [first]);
    assert!(rig.words.iter().any(|word| word == "Show here"));
    let kind = PanelKind::Watchlist;
    let here = SlotAsk::Here { id: second, kind };
    rig.workspace.apply_slot_asks(vec![here], &ctx);
    rig.frame(Vec::new());
    assert!(live(&rig).contains(&second));
    assert_eq!(rig.workspace.panels.front[&PanelKind::Watchlist], second);
}

#[test]
fn a_kind_of_a_newer_version_says_so_and_is_kept() {
    let mut rig = Rig::new(&["BTCUSDT"]);
    let ctx = rig.ctx.clone();
    rig.workspace
        .add_panel(PanelKind::Unknown("heatmap".into()), &ctx);
    rig.workspace.add_panel(PanelKind::BookTrader, &ctx);
    rig.settle();
    let unsupported = |word: &&String| word.starts_with("A newer version of the app");
    assert_eq!(rig.words.iter().filter(unsupported).count(), 2);
    let row = serde_json::to_value(rig.workspace.persisted().panels).unwrap();
    assert_eq!(
        row["panels"]["slots"][0]["tabs"][0]["panel"]["kind"],
        "heatmap"
    );
    assert_eq!(
        rig.workspace.market_for(rig.workspace.panel_ids()[0]),
        Some(btc())
    );
}

/// Pictures of the slots, their menus and the question, to look at.
#[test]
#[ignore = "writes pictures"]
fn gallery_of_the_slots() {
    use crate::ui::render_tests::Clicker;
    let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT"]);
    quiet(&mut rig);
    let ctx = rig.ctx.clone();
    let list = lock(&rig.workspace.watchlist).lists()[0].id;
    for symbol in ["ETHUSDT", "SOLUSDT", "ADAUSDT", "XRPUSDT"] {
        let added = lock(&rig.workspace.watchlist).add_to_list(list, item(symbol));
        added.unwrap();
    }
    let workspace = &mut rig.workspace;
    workspace.watchlist_pane.set_visible(false);
    workspace.add_panel(PanelKind::Watchlist, &ctx);
    let watchlist = workspace.panel_ids()[0];
    workspace.stack_panel(watchlist, PanelKind::Performance, &ctx);
    workspace.panels.slots.bring_forward(watchlist);
    workspace.link_place(watchlist, 1, &ctx);
    workspace.link_place(rig.ids[1], 12, &ctx);
    workspace.add_panel(PanelKind::Screener, &ctx);
    let paper = std::sync::Arc::new(std::sync::Mutex::new(rig.paper));
    let mut workspace = rig.workspace;
    let slot = workspace.panels.slots.place_of(watchlist);

    let mut screen = Clicker::new(egui::vec2(1500.0, 900.0));
    let mut body = |ui: &mut egui::Ui| {
        workspace.ui(ui, &paper);
    };
    for _ in 0..6 {
        screen.frame(vec![], &mut body);
    }
    screen.save("slots", &mut body);
    let id = egui::Id::unique(("slot-bar", 1_u64, slot));
    for name in ["more", "link", "add"] {
        let at = screen
            .context()
            .read_response(id.with(name))
            .map(|r| r.rect.center());
        screen.click_at(at.expect("the button"), &mut body);
        screen.save(&format!("slots-{name}"), &mut body);
        screen.press_key(egui::Key::Escape, &mut body);
    }
    drop(body);
    let mut own = empty_workspace(9);
    own.store = workspace.store.clone();
    own.watchlist = workspace.watchlist.clone();
    own.quote_coordinator = workspace.quote_coordinator.clone();
    let parcel = workspace.give_up(watchlist).unwrap();
    own.open_alone(parcel, &ctx);
    let mut alone = Clicker::new(egui::vec2(420.0, 620.0));
    let mut body = |ui: &mut egui::Ui| {
        own.ui(ui, &paper);
    };
    for _ in 0..4 {
        alone.frame(vec![], &mut body);
    }
    alone.save("slots-own-window", &mut body);
    let kept = Kept {
        at_ms: 1_789_392_600_000,
        columns: ["Symbol", "Last", "Change"].map(str::to_owned).to_vec(),
        rows: vec![
            ["BTCUSDT", "65,000.00", "+1.20%"]
                .map(str::to_owned)
                .to_vec();
            5
        ],
        ..Kept::default()
    };
    alone.save("slots-kept", &mut |ui| {
        crate::ui::panel::kept::show(ui, egui::Id::unique("kept"), &kept, Some("Run again"));
    });
    let mut asked = Clicker::new(egui::vec2(700.0, 400.0));
    let mut body = |ui: &mut egui::Ui| {
        crate::ui::panel::question::show(ui.ctx(), "Mine", true);
    };
    for _ in 0..3 {
        asked.frame(vec![], &mut body);
    }
    asked.save("slots-question", &mut body);
}

// MARK: Generalized grid slot panel switching & combining/splitting

const TEN_SYMBOLS: [&str; 10] = [
    "BTCUSDT", "ETHUSDT", "SOLUSDT", "ADAUSDT", "XRPUSDT", "DOGEUSDT", "AVAXUSDT", "LINKUSDT",
    "DOTUSDT", "ATOMUSDT",
];

fn ten_chart_rig() -> Rig {
    let mut rig = Rig::new(&TEN_SYMBOLS);
    let ctx = rig.ctx.clone();
    rig.workspace.watchlist_pane.set_visible(false);
    rig.workspace.sync.timeframe = false;
    rig.workspace.pick_preset(grid::PRESETS[9], &ctx);
    assert_eq!(rig.workspace.current_preset(), Some(grid::PRESETS[9]));
    // Give the two right-hand charts rich individual state (timeframes, indicators, scripts,
    // drawings, scale mode) to verify lossless round-trip across span/undo/save/restart/restore.
    let col4 = rig.workspace.columns[4].chart_ids().to_vec();
    let (top_right, bottom_right) = (col4[0], col4[1]);
    let tr_idx = rig.workspace.chart_index(top_right).unwrap();
    rig.workspace.charts[tr_idx].own_timeframe = Some(Timeframe::HOUR_4);
    rig.workspace.charts[tr_idx].indicators.show_ema = true;
    rig.workspace.charts[tr_idx].scale_mode =
        crate::model::chart::price_scale::PriceScaleMode::Logarithmic;
    *rig.workspace.charts[tr_idx].drawings.shown_mut() =
        vec![crate::workspace::test_support::rectangle(101, 10_000)];
    rig.workspace.charts[tr_idx]
        .chart
        .add_pine_instance(None, "TR Script", "//@version=6\nindicator(\"TR\")");

    let br_idx = rig.workspace.chart_index(bottom_right).unwrap();
    rig.workspace.charts[br_idx].own_timeframe = Some(Timeframe::MINUTE_15);
    rig.workspace.charts[br_idx].indicators.show_bollinger = true;
    rig.workspace.charts[br_idx].scale_mode =
        crate::model::chart::price_scale::PriceScaleMode::Percent;
    *rig.workspace.charts[br_idx].drawings.shown_mut() =
        vec![crate::workspace::test_support::rectangle(202, 20_000)];
    rig.workspace.charts[br_idx]
        .chart
        .add_pine_instance(None, "BR Script", "//@version=6\nindicator(\"BR\")");

    // Apply custom column widths and custom row heights in column 0 and column 4.
    let col0_id = rig.workspace.columns[0].id;
    let col4_id = rig.workspace.columns[4].id;
    grid::set_widths(
        &mut rig.workspace.columns,
        &[180_000, 220_000, 200_000, 150_000, 250_000],
    );
    grid::set_row_heights(&mut rig.workspace.columns, col0_id, &[600_000, 400_000]);
    grid::set_row_heights(&mut rig.workspace.columns, col4_id, &[350_000, 650_000]);
    rig.workspace.mark_clean();
    rig
}

fn synthetic_news_host() -> crate::host::news::NewsHost {
    use crate::host::news::NewsHost;
    use crate::model::news::{
        Code, Context, Cursor, Headline, Page, Provider, Scope, Settings, Snapshot, Source, State,
        StoryId, Topic,
    };
    use crate::service::notify::Notify;
    use crate::store::Store;

    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let host = NewsHost::new(store, Notify::new(|| {}));
    let now = 1_796_654_460_000_i64;
    let rows = vec![
        Headline {
            key: StoryId::new(Source::Finnhub, "n1").unwrap(),
            cursor: Cursor {
                published: Some(now - 120_000),
                row: 1,
            },
            title: "NVDA announces next-generation AI data center platform".into(),
            topics: vec![Topic::Us("NVDA".into())].into(),
            link: None,
            read: false,
        },
        Headline {
            key: StoryId::new(Source::Sec, "n2").unwrap(),
            cursor: Cursor {
                published: Some(now - 480_000),
                row: 2,
            },
            title: "AAPL files Form 8-K quarterly update with SEC".into(),
            topics: vec![Topic::Us("AAPL".into())].into(),
            link: None,
            read: false,
        },
        Headline {
            key: StoryId::new(Source::Ibkr(Code::new("BRFG").unwrap()), "n3").unwrap(),
            cursor: Cursor {
                published: Some(now - 900_000),
                row: 3,
            },
            title: "Fed officials reiterate data-dependent path on rates".into(),
            topics: vec![Topic::Us("SPY".into())].into(),
            link: true.then(|| crate::model::news::Link::sedar()),
            read: true,
        },
        Headline {
            key: StoryId::new(Source::Finnhub, "n4").unwrap(),
            cursor: Cursor {
                published: Some(now - 1_500_000),
                row: 4,
            },
            title: "BTC and ETH spot inflows rise across major venues".into(),
            topics: vec![Topic::Us("COIN".into())].into(),
            link: None,
            read: false,
        },
    ];
    let snap = Snapshot {
        state: State::Ready,
        settings: Settings {
            scope: Scope::Market,
            ..Settings::default()
        },
        providers: vec![
            Provider {
                source: Source::Finnhub,
                name: "Finnhub".into(),
            },
            Provider {
                source: Source::Sec,
                name: "SEC".into(),
            },
        ]
        .into(),
        page: Page {
            rows: rows.into(),
            ..Page::default()
        },
        context: Context::default(),
        now,
        ..Snapshot::default()
    };
    // Seed a snapshot for the next several grid News panel page ids (1 << 58 ..).
    let base = 1_u64 << 58;
    for offset in 0..32 {
        host.pretend(base + offset, snap.clone());
    }
    host
}

#[test]
fn ten_chart_grid_panel_top_right_both_right_undo_redo_and_restore() {
    use crate::model::panel::RightSlotSpan;

    for kind in [PanelKind::News, PanelKind::Screener, PanelKind::Watchlist] {
        let mut rig = ten_chart_rig();
        quiet(&mut rig);
        let ctx = rig.ctx.clone();
        let before_columns = rig.workspace.columns.clone();
        let before_charts: Vec<PersistedChart> = rig
            .workspace
            .charts
            .iter()
            .map(crate::workspace::chart::Chart::persisted)
            .collect();
        let col4 = rig.workspace.columns[4].chart_ids().to_vec();
        let (top_right, bottom_right) = (col4[0], col4[1]);

        assert_eq!(rig.workspace.right_slot_menu(), Some(None));

        // 1. Open tool in top-right slot (1 cell).
        rig.workspace
            .set_right_slot(Some((kind.clone(), RightSlotSpan::TopRight)), None, &ctx);
        assert_eq!(
            rig.workspace.right_slot_menu(),
            Some(Some((kind.clone(), RightSlotSpan::TopRight)))
        );
        assert_eq!(rig.workspace.columns[4].chart_ids().len(), 2);
        assert_eq!(rig.workspace.columns[4].chart_ids()[1], bottom_right);
        assert!(rig.workspace.is_behind(top_right));
        assert!(!rig.workspace.is_behind(bottom_right));
        assert_eq!(
            grid::column_shares(&rig.workspace.columns),
            grid::column_shares(&before_columns)
        );
        assert_eq!(
            rig.workspace.columns[4].row_shares(),
            before_columns[4].row_shares()
        );
        let cols_top_right = rig.workspace.columns.clone();

        // 2. Expand to both right-hand slots (2 cells).
        rig.workspace
            .set_right_slot(Some((kind.clone(), RightSlotSpan::BothRight)), None, &ctx);
        assert_eq!(
            rig.workspace.right_slot_menu(),
            Some(Some((kind.clone(), RightSlotSpan::BothRight)))
        );
        assert_eq!(rig.workspace.columns[4].chart_ids().len(), 1);
        assert!(rig.workspace.is_behind(top_right));
        assert!(rig.workspace.is_behind(bottom_right));
        assert_eq!(
            grid::column_shares(&rig.workspace.columns),
            grid::column_shares(&before_columns)
        );
        let cols_both_right = rig.workspace.columns.clone();

        // 3. Switch tool in place across the 2-cell right-hand slot -> back to `kind`.
        let alternate = if kind == PanelKind::News {
            PanelKind::Screener
        } else {
            PanelKind::News
        };
        let slot_place = rig.workspace.columns[4].chart_ids()[0];
        rig.workspace
            .set_place_panel(slot_place, alternate.clone(), None, &ctx);
        assert_eq!(
            rig.workspace.right_slot_menu(),
            Some(Some((alternate, RightSlotSpan::BothRight)))
        );
        assert_eq!(rig.workspace.columns[4].chart_ids().len(), 1);

        // 4. Shrink back from 2 cells -> 1 cell (top-right).
        rig.workspace.shrink_place(slot_place, &ctx);
        assert_eq!(rig.workspace.columns[4].chart_ids().len(), 2);
        assert_eq!(rig.workspace.columns[4].chart_ids()[1], bottom_right);
        assert_eq!(
            rig.workspace.columns[4].row_shares(),
            before_columns[4].row_shares(),
            "shrinking 2->1 must restore exact right-column row heights"
        );
        assert!(!rig.workspace.is_behind(bottom_right));

        // 5. Close / restore original charts and sizes.
        rig.workspace.set_right_slot(None, None, &ctx);
        assert_eq!(rig.workspace.right_slot_menu(), Some(None));
        assert_eq!(rig.workspace.columns, before_columns);
        assert!(rig.workspace.panels.slots.is_plain());
        assert_eq!(rig.workspace.persisted().panels, None);
        let restored_charts: Vec<PersistedChart> = rig
            .workspace
            .charts
            .iter()
            .map(crate::workspace::chart::Chart::persisted)
            .collect();
        assert_eq!(
            restored_charts, before_charts,
            "every chart (symbol, timeframe, studies, Pine scripts, drawings, scale) must match"
        );
        assert!(!rig.workspace.is_dirty());

        // 6. Undo all the way back through every step and Redo forward again.
        assert!(rig.workspace.history.can_undo());
        rig.workspace.undo(&ctx); // back to shrunk 1-slot alternate
        assert_eq!(rig.workspace.columns[4].chart_ids().len(), 2);
        rig.workspace.undo(&ctx); // back to 2-slot alternate
        assert_eq!(rig.workspace.columns[4].chart_ids().len(), 1);
        rig.workspace.undo(&ctx); // back to 2-slot `kind`
        assert_eq!(rig.workspace.columns, cols_both_right);
        assert_eq!(
            rig.workspace.right_slot_menu(),
            Some(Some((kind.clone(), RightSlotSpan::BothRight)))
        );
        rig.workspace.undo(&ctx); // back to 1-slot `kind`
        assert_eq!(rig.workspace.columns, cols_top_right);
        assert_eq!(
            rig.workspace.right_slot_menu(),
            Some(Some((kind.clone(), RightSlotSpan::TopRight)))
        );
        rig.workspace.undo(&ctx); // back to original 10-chart grid
        assert_eq!(rig.workspace.columns, before_columns);
        assert!(rig.workspace.panels.slots.is_plain());
        assert!(!rig.workspace.is_dirty());

        // Redo 5 steps back to fully restored state, verifying intermediate states too.
        rig.workspace.redo(&ctx);
        assert_eq!(rig.workspace.columns, cols_top_right);
        rig.workspace.redo(&ctx);
        assert_eq!(rig.workspace.columns, cols_both_right);
        rig.workspace.redo(&ctx);
        rig.workspace.redo(&ctx);
        rig.workspace.redo(&ctx);
        assert_eq!(rig.workspace.columns, before_columns);
        assert!(rig.workspace.panels.slots.is_plain());
    }
}

#[test]
fn any_cell_anywhere_in_any_grid_switches_tools_and_combines_vertically_or_horizontally() {
    use crate::model::panel::slot::SpanDirection;

    // 1. Ten-chart grid: left column, middle column (combining two charts + switching tools),
    //    and horizontal combining across adjacent columns.
    let mut rig = ten_chart_rig();
    quiet(&mut rig);
    let ctx = rig.ctx.clone();
    let before_columns = rig.workspace.columns.clone();
    let col0 = rig.workspace.columns[0].chart_ids().to_vec();
    let col2 = rig.workspace.columns[2].chart_ids().to_vec();
    let col3 = rig.workspace.columns[3].chart_ids().to_vec();
    let col4 = rig.workspace.columns[4].chart_ids().to_vec();

    // Left column (0, 0) -> Watchlist -> combine down with (0, 1).
    rig.workspace
        .set_place_panel(col0[0], PanelKind::Watchlist, None, &ctx);
    let left_slot = rig.workspace.columns[0].chart_ids()[0];
    rig.workspace
        .expand_place(left_slot, SpanDirection::NextInColumn, &ctx);
    assert_eq!(rig.workspace.columns[0].chart_ids(), [left_slot]);
    assert!(rig.workspace.is_behind(col0[0]) && rig.workspace.is_behind(col0[1]));

    // Middle column bottom (2, 1) -> combine UP with (2, 0) as two combined Charts!
    rig.workspace
        .expand_place(col2[1], SpanDirection::PrevInColumn, &ctx);
    let mid_slot = rig.workspace.columns[2].chart_ids()[0];
    assert_eq!(rig.workspace.columns[2].chart_ids(), [mid_slot]);
    assert_eq!(
        rig.workspace.panels.slots.shown_at(mid_slot),
        Content::Chart(col2[1])
    );
    assert!(rig.workspace.is_behind(col2[0]));

    // Switch that combined tall middle slot to Screener, then back to Chart, then split back!
    rig.workspace
        .set_place_panel(mid_slot, PanelKind::Screener, None, &ctx);
    assert!(matches!(
        rig.workspace.panels.slots.shown_at(mid_slot),
        Content::Panel(p) if p.kind == PanelKind::Screener
    ));
    rig.workspace.switch_place_to_chart(mid_slot, &ctx);
    assert_eq!(
        rig.workspace.panels.slots.shown_at(mid_slot),
        Content::Chart(col2[1])
    );
    rig.workspace.shrink_place(mid_slot, &ctx);
    assert_eq!(
        rig.workspace.columns[2].chart_ids(),
        col2.as_slice(),
        "splitting PrevInColumn must put top chart back at row 0 and bottom chart at row 1"
    );

    // Combine column 4 vertically (News across both right-hand slots), then expand HORIZONTALLY
    // left across column 3 (`PrevColumn`)!
    rig.workspace
        .set_place_panel(col4[0], PanelKind::News, None, &ctx);
    let right_slot = rig.workspace.columns[4].chart_ids()[0];
    rig.workspace
        .expand_place(right_slot, SpanDirection::NextInColumn, &ctx);
    assert_eq!(rig.workspace.columns.len(), 5);
    let widths_before_horiz = grid::column_shares(&rig.workspace.columns);
    rig.workspace
        .expand_place(right_slot, SpanDirection::PrevColumn, &ctx);
    assert_eq!(rig.workspace.columns.len(), 4);
    assert_eq!(
        grid::column_shares(&rig.workspace.columns)[3],
        widths_before_horiz[3] + widths_before_horiz[4],
        "horizontal combine adds the two columns' width shares so other columns do not shift"
    );
    assert!(rig.workspace.is_behind(col3[0]) && rig.workspace.is_behind(col3[1]));

    // Split horizontal combine back -> column 3 and its 2 charts and all 5 widths return!
    rig.workspace.shrink_place(right_slot, &ctx);
    assert_eq!(rig.workspace.columns.len(), 5);
    assert_eq!(rig.workspace.columns[3].chart_ids(), col3.as_slice());
    assert_eq!(
        grid::column_shares(&rig.workspace.columns),
        widths_before_horiz
    );

    // Restore both left_slot and right_slot -> exact original 10-chart grid and all custom sizes!
    assert!(rig.workspace.restore_place(right_slot, Some(&ctx)));
    assert!(rig.workspace.restore_place(left_slot, Some(&ctx)));
    assert_eq!(rig.workspace.columns, before_columns);
    assert!(rig.workspace.panels.slots.is_plain());

    // 2. Horizontal bands grid (`bands(&[2, 1])`): combine horizontally within band 0 and split back.
    let mut bands = Rig::new(&["BTCUSDT", "ETHUSDT", "SOLUSDT"]);
    let bctx = bands.ctx.clone();
    bands.workspace.pick_preset(grid::PRESET_GROUPS[2][4], &bctx);
    assert!(bands.workspace.is_horizontal_grid());
    let before_bands = bands.workspace.columns.clone();
    let first = bands.workspace.columns[0].chart_ids()[0];
    bands
        .workspace
        .set_place_panel(first, PanelKind::Performance, None, &bctx);
    let slot = bands.workspace.columns[0].chart_ids()[0];
    bands
        .workspace
        .expand_place(slot, SpanDirection::NextInColumn, &bctx);
    assert_eq!(bands.workspace.columns[0].chart_ids(), [slot]);
    assert!(bands.workspace.restore_place(slot, Some(&bctx)));
    assert_eq!(bands.workspace.columns, before_bands);
    assert!(bands.workspace.panels.slots.is_plain());
}

#[test]
fn saved_layout_and_session_restart_round_trip_and_restore_for_1_and_2_slots() {
    use crate::model::panel::RightSlotSpan;

    for (kind, span) in [
        (PanelKind::News, RightSlotSpan::TopRight),
        (PanelKind::News, RightSlotSpan::BothRight),
        (PanelKind::Screener, RightSlotSpan::TopRight),
        (PanelKind::Screener, RightSlotSpan::BothRight),
    ] {
        let mut rig = ten_chart_rig();
        quiet(&mut rig);
        let ctx = rig.ctx.clone();
        let before_columns = rig.workspace.columns.clone();
        let before_charts: Vec<PersistedChart> = rig
            .workspace
            .charts
            .iter()
            .map(crate::workspace::chart::Chart::persisted)
            .collect();

        rig.workspace
            .set_right_slot(Some((kind.clone(), span)), None, &ctx);
        let placed_columns = rig.workspace.columns.clone();

        // A. Saved layout round-trip (SQLite `panel_layout` table).
        let layout_id = rig.workspace.save_as("Ten Grid Panels");
        let mut reopened = ChartWorkspace::empty(
            20,
            Timeframe::DAY_1,
            rig.workspace.watchlist.clone(),
            rig.workspace.quote_book.clone(),
            rig.workspace.quote_coordinator.clone(),
            rig.workspace.store.clone(),
        );
        reopened.open_layout(layout_id, &ctx);
        assert_eq!(reopened.columns, placed_columns);
        assert_eq!(reopened.right_slot_menu(), Some(Some((kind.clone(), span))));
        // Restoring on the freshly opened saved layout (empty undo stack!) restores all 10 charts
        // and exact original column widths and row heights.
        reopened.set_right_slot(None, None, &ctx);
        assert_eq!(reopened.columns, before_columns);
        assert!(reopened.panels.slots.is_plain());
        let after_layout_charts: Vec<PersistedChart> = reopened
            .charts
            .iter()
            .map(crate::workspace::chart::Chart::persisted)
            .collect();
        assert_eq!(after_layout_charts, before_charts);

        // B. Full session restart round-trip (`PersistedWorkspace` + `TabPanels` JSON).
        let saved = rig.workspace.persisted();
        let panels_json = serde_json::to_string(&saved.panels).unwrap();
        let ws_json = serde_json::to_string(&saved).unwrap();
        let mut decoded: crate::workspace::PersistedWorkspace =
            serde_json::from_str(&ws_json).unwrap();
        decoded.panels = serde_json::from_str(&panels_json).unwrap();
        let mut restarted = ChartWorkspace::restored(
            decoded,
            rig.workspace.watchlist.clone(),
            rig.workspace.quote_book.clone(),
            rig.workspace.quote_coordinator.clone(),
            rig.workspace.store.clone(),
            &ctx,
        );
        assert_eq!(restarted.columns, placed_columns);
        assert_eq!(
            restarted.right_slot_menu(),
            Some(Some((kind.clone(), span)))
        );
        restarted.set_right_slot(None, None, &ctx);
        assert_eq!(restarted.columns, before_columns);
        assert!(restarted.panels.slots.is_plain());
        let after_restart_charts: Vec<PersistedChart> = restarted
            .charts
            .iter()
            .map(crate::workspace::chart::Chart::persisted)
            .collect();
        assert_eq!(after_restart_charts, before_charts);
    }
}

#[test]
fn discoverable_controls_work_end_to_end_in_offscreen_clicker() {
    use crate::model::panel::RightSlotSpan;
    use crate::ui::render_tests::Clicker;

    let mut rig = ten_chart_rig();
    quiet(&mut rig);
    let news_host = synthetic_news_host();
    rig.workspace.set_news(&news_host);
    let before_columns = rig.workspace.columns.clone();
    let tr_id = rig.workspace.columns[4].chart_ids()[0];
    let tr_symbol = rig
        .workspace
        .charts
        .iter()
        .find(|c| c.id == tr_id)
        .unwrap()
        .symbol
        .clone();
    let paper = Arc::new(Mutex::new(rig.paper));
    let mut workspace = rig.workspace;

    let mut screen = Clicker::new(egui::vec2(1500.0, 900.0));
    for _ in 0..4 {
        screen.frame(vec![], &mut |ui| {
            workspace.ui(ui, &paper);
        });
    }

    // 1. Click the discoverable corner "Slot options: <top-right>" button on the top-right chart,
    //    then pick "News" to open News in the top-right slot!
    let tr_button = format!("Slot options: {tr_symbol}");
    screen.click(&tr_button, &mut |ui| {
        workspace.ui(ui, &paper);
    });
    assert!(screen.popup_open(), "Slot options menu should open");
    screen.click_text("News", &mut |ui| {
        workspace.ui(ui, &paper);
    });
    assert_eq!(
        workspace.right_slot_menu(),
        Some(Some((PanelKind::News, RightSlotSpan::TopRight)))
    );

    // 2. Click the slot bar's one-click "Combine with slot below" button -> expands across both
    //    right-hand slots!
    screen.click("Combine with slot below", &mut |ui| {
        workspace.ui(ui, &paper);
    });
    assert_eq!(
        workspace.right_slot_menu(),
        Some(Some((PanelKind::News, RightSlotSpan::BothRight)))
    );
    assert_eq!(workspace.columns[4].chart_ids().len(), 1);

    // 3. Click the slot bar's "More" button -> switch in place to Screener!
    screen.click("More", &mut |ui| {
        workspace.ui(ui, &paper);
    });
    screen.click_text("Replace with Screener", &mut |ui| {
        workspace.ui(ui, &paper);
    });
    assert_eq!(
        workspace.right_slot_menu(),
        Some(Some((PanelKind::Screener, RightSlotSpan::BothRight)))
    );

    // 4. Click the slot bar's one-click "Split back into original slots" button -> back to 1 cell!
    screen.click("Split back into original slots", &mut |ui| {
        workspace.ui(ui, &paper);
    });
    assert_eq!(
        workspace.right_slot_menu(),
        Some(Some((PanelKind::Screener, RightSlotSpan::TopRight)))
    );
    assert_eq!(workspace.columns[4].chart_ids().len(), 2);

    // 5. Click the slot bar's one-click "Close and restore original charts" button!
    screen.click("Close and restore original charts", &mut |ui| {
        workspace.ui(ui, &paper);
    });
    assert_eq!(workspace.columns, before_columns);
    assert!(workspace.panels.slots.is_plain());

    // 6. Verify the toolbar's "Chart grid" menu exposes "Right-hand slots" / "Top-right slot" /
    //    "Both right-hand slots".
    screen.click("Chart grid", &mut |ui| {
        workspace.ui(ui, &paper);
    });
    let words = screen.words();
    assert!(
        words.iter().any(|w| w.eq_ignore_ascii_case("Right-hand slots")),
        "missing Right-hand slots heading: {words:?}"
    );
    assert!(
        words.iter().any(|w| w == "Top-right slot"),
        "missing Top-right slot item: {words:?}"
    );
    assert!(
        words.iter().any(|w| w == "Both right-hand slots"),
        "missing Both right-hand slots item: {words:?}"
    );
}

#[test]
fn nested_combines_preserve_absorbed_spans_and_ratios() {
    use crate::model::panel::RightSlotSpan;
    use crate::model::panel::slot::SpanDirection;

    let mut rig = ten_chart_rig();
    let ctx = egui::Context::default();
    let original_columns = rig.workspace.columns.clone();
    let col3_top = original_columns[3].chart_ids()[0];
    let col3_bot = original_columns[3].chart_ids()[1];
    let col4_top = original_columns[4].chart_ids()[0];
    let col4_bot = original_columns[4].chart_ids()[1];

    // (a) Combine col 3 vertically (C3_top + C3_bot -> tall C3), combine col 4 vertically into
    //     News, then combine col 4 horizontally with col 3 (PrevColumn).
    rig.workspace.expand_place(col3_top, SpanDirection::NextInColumn, &ctx);
    rig.workspace
        .set_right_slot(Some((PanelKind::News, RightSlotSpan::BothRight)), None, &ctx);
    let col4_slot = rig.workspace.columns[4].chart_ids()[0];
    rig.workspace.expand_place(col4_slot, SpanDirection::PrevColumn, &ctx);
    assert_eq!(rig.workspace.columns.len(), 4);

    // Verify JSON round-trip while nested preserves nested `AbsorbedPlace.span`.
    let encoded = serde_json::to_string(&rig.workspace.panels.slots).unwrap();
    let decoded: Arrangement = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, rig.workspace.panels.slots);

    // Split col 4 horizontally -> col 3 returns with its own vertical SlotSpan intact!
    rig.workspace.shrink_place(col4_slot, &ctx);
    assert_eq!(rig.workspace.columns.len(), 5);
    assert_eq!(rig.workspace.columns[3].chart_ids().len(), 1);
    let restored_col3_slot = rig.workspace.columns[3].chart_ids()[0];
    assert!(
        rig.workspace
            .slot_span_at(restored_col3_slot)
            .is_some_and(|s| s.is_combined()),
        "restored col 3 must keep its vertical SlotSpan"
    );
    // Now split col 3 and restore col 4 -> ALL 4 original charts & exact ratios come back!
    rig.workspace.shrink_place(restored_col3_slot, &ctx);
    rig.workspace.restore_place(col4_slot, Some(&ctx));
    assert_eq!(rig.workspace.columns, original_columns);
    assert_eq!(rig.workspace.columns[3].chart_ids(), &[col3_top, col3_bot]);
    assert_eq!(rig.workspace.columns[4].chart_ids(), &[col4_top, col4_bot]);
    assert!(rig.workspace.panels.slots.is_plain());

    // (b) 2-row column: News on bottom-right (`span: Some`), top-right combines down
    //     (`NextInColumn`), then splits back -> bottom-right News keeps its SlotSpan and restores
    //     `col4_bot` cleanly when closed.
    rig.workspace
        .set_place_panel(col4_bot, PanelKind::News, None, &ctx);
    rig.workspace
        .expand_place(col4_top, SpanDirection::NextInColumn, &ctx);
    let combined_top = rig.workspace.columns[4].chart_ids()[0];
    rig.workspace.shrink_place(combined_top, &ctx);
    assert_eq!(rig.workspace.columns[4].chart_ids().len(), 2);
    let bottom_after = rig.workspace.columns[4].chart_ids()[1];
    assert!(
        rig.workspace
            .slot_span_at(bottom_after)
            .is_some_and(|s| s.panel_covering),
        "bottom-right News must retain its SlotSpan after being split back out"
    );
    rig.workspace.restore_place(bottom_after, Some(&ctx));
    assert_eq!(rig.workspace.columns, original_columns);
    assert!(rig.workspace.panels.slots.is_plain());

    // (c) 3-row column [A, B, C]: combine B+C, then A with (B+C), then split twice.
    let mut rig3 = Rig::new(&["BTCUSDT", "ETHUSDT", "SOLUSDT"]);
    let a = rig3.workspace.charts[0].id;
    let b = rig3.workspace.charts[1].id;
    let c = rig3.workspace.charts[2].id;
    rig3.workspace.columns = vec![local_charts_chart_core::grid::ChartColumn::new(
        1,
        vec![a, b, c],
    )];
    local_charts_chart_core::grid::set_row_heights(&mut rig3.workspace.columns, 1, &[2, 3, 5]);
    let before_3 = rig3.workspace.columns.clone();
    rig3.workspace.expand_place(b, SpanDirection::NextInColumn, &ctx);
    rig3.workspace.expand_place(a, SpanDirection::NextInColumn, &ctx);
    assert_eq!(rig3.workspace.columns[0].chart_ids().len(), 1);
    let top3 = rig3.workspace.columns[0].chart_ids()[0];
    rig3.workspace.shrink_place(top3, &ctx);
    assert_eq!(rig3.workspace.columns[0].chart_ids().len(), 2);
    let mid3 = rig3.workspace.columns[0].chart_ids()[1];
    assert!(rig3.workspace.slot_span_at(mid3).is_some_and(|s| s.is_combined()));
    rig3.workspace.shrink_place(mid3, &ctx);
    assert_eq!(rig3.workspace.columns, before_3);
    assert!(rig3.workspace.panels.slots.is_plain());
}

#[test]
fn managed_slot_invariants_hold_on_close_popout_drag_move_here_and_repair() {
    use crate::model::panel::RightSlotSpan;
    use crate::model::panel::slot::SpanDirection;

    // (a) Closing a combined chart (`panel_covering == false`) unwinds first so the displaced
    //     chart is restored cleanly and never trapped with a stale `SlotSpan`.
    let mut rig = ten_chart_rig();
    let ctx = egui::Context::default();
    let col3_top = rig.workspace.columns[3].chart_ids()[0];
    let col3_bot = rig.workspace.columns[3].chart_ids()[1];
    rig.workspace.expand_place(col3_top, SpanDirection::NextInColumn, &ctx);
    assert_eq!(rig.workspace.columns[3].chart_ids().len(), 1);
    rig.workspace.remove_chart(col3_top);
    assert_eq!(rig.workspace.columns[3].chart_ids(), &[col3_bot]);
    assert!(rig.workspace.panels.slots.is_plain());

    // (b) Popping out / moving (`give_up`) a combined chart restores the displaced chart cleanly.
    let mut rig = ten_chart_rig();
    let col3_top = rig.workspace.columns[3].chart_ids()[0];
    let col3_bot = rig.workspace.columns[3].chart_ids()[1];
    rig.workspace.expand_place(col3_top, SpanDirection::NextInColumn, &ctx);
    let parcel = rig.workspace.give_up(col3_top);
    assert!(parcel.is_some());
    assert_eq!(rig.workspace.columns[3].chart_ids(), &[col3_bot]);
    assert!(rig.workspace.panels.slots.is_plain());

    // (c) Stacking/joining onto a managed slot bar is refused, `contents_beside` hides parked
    //     charts inside managed slots, and dragging OUT of a managed slot onto an unmanaged slot
    //     unwinds the managed slot cleanly first.
    let mut rig = ten_chart_rig();
    let col0_top = rig.workspace.columns[0].chart_ids()[0];
    let col1_top = rig.workspace.columns[1].chart_ids()[0];
    let col4_top = rig.workspace.columns[4].chart_ids()[0];
    let col4_bot = rig.workspace.columns[4].chart_ids()[1];
    rig.workspace
        .set_right_slot(Some((PanelKind::News, RightSlotSpan::BothRight)), None, &ctx);
    let managed_place = rig.workspace.columns[4].chart_ids()[0];
    let news_id = rig.workspace.panels.slots.shown_at(managed_place).id();

    // `contents_beside` must not leak parked charts (`col4_top`, `col4_bot`) as "Move here" targets.
    let beside = rig.workspace.contents_beside(col0_top);
    assert!(!beside.iter().any(|(id, _)| *id == col4_top || *id == col4_bot));

    // Joining another chart onto the managed News slot must be a no-op.
    rig.workspace.change_slots(
        SlotChange::Join {
            content: col1_top,
            place: managed_place,
        },
        &ctx,
    );
    assert_eq!(rig.workspace.panels.slots.shown_at(managed_place).id(), news_id);
    assert_eq!(rig.workspace.columns[1].chart_ids()[0], col1_top);

    // Dragging/joining the covering News panel OUT onto an unmanaged slot (`col0_top`) restores
    // `col4_top` + `col4_bot` cleanly and stacks News onto `col0_top`.
    rig.workspace.change_slots(
        SlotChange::Join {
            content: news_id,
            place: col0_top,
        },
        &ctx,
    );
    assert_eq!(rig.workspace.columns[4].chart_ids(), &[col4_top, col4_bot]);
    assert!(rig.workspace.slot_span_at(col4_top).is_none());
    let col0_slot = rig.workspace.columns[0].chart_ids()[0];
    assert_eq!(rig.workspace.panels.slots.shown_at(col0_slot).id(), news_id);

    // (d) `Arrangement::repair` clears an invalidated `SlotSpan` when a chart is missing.
    let mut broken = rig.workspace.panels.slots.clone();
    let mut slot = crate::model::panel::slot::Slot::new(900, Content::Chart(10));
    slot.tabs.push(Content::Chart(11));
    slot.span = Some(crate::model::panel::slot::SlotSpan {
        original_count: 1,
        original_active: 0,
        original_link: SlotLink::AsTab,
        panel_covering: false,
        saved_widths: vec![],
        saved_heights: vec![],
        saved_column_count: 0,
        saved_row_count: 0,
        absorbed: vec![crate::model::panel::slot::Absorbed {
            direction: SpanDirection::NextInColumn,
            places: vec![crate::model::panel::slot::AbsorbedPlace {
                count: 1,
                active: 0,
                link: SlotLink::AsTab,
                span: None,
            }],
            column_heights: vec![],
            absorbed_column_heights: vec![],
            absorbed_column_id: 0,
            column_widths: vec![],
        }],
    });
    broken.slots.push(slot);
    broken.repair(&[10]); // chart 11 is missing!
    let repaired = broken.slot(900).unwrap();
    assert!(
        repaired.span.is_none(),
        "repair must drop invalidated SlotSpan when a parked chart is pruned"
    );
}

#[test]
fn set_right_slot_top_right_after_bottom_up_combine_leaves_no_duplicate_panel() {
    use crate::model::panel::RightSlotSpan;
    use crate::model::panel::slot::SpanDirection;

    let mut rig = ten_chart_rig();
    let ctx = egui::Context::default();
    let original_columns = rig.workspace.columns.clone();
    let col4_top = original_columns[4].chart_ids()[0];
    let col4_bot = original_columns[4].chart_ids()[1];

    // Open News on bottom-right and combine UP (`PrevInColumn`) with top-right.
    rig.workspace
        .set_place_panel(col4_bot, PanelKind::News, None, &ctx);
    let bot_slot = rig.workspace.columns[4].chart_ids()[1];
    rig.workspace
        .expand_place(bot_slot, SpanDirection::PrevInColumn, &ctx);
    assert_eq!(
        rig.workspace.right_slot_menu(),
        Some(Some((PanelKind::News, RightSlotSpan::BothRight)))
    );

    // Switch via menu to TopRight -> News must be ONLY in row 0, and row 1 must be plain `col4_bot`!
    rig.workspace
        .set_right_slot(Some((PanelKind::News, RightSlotSpan::TopRight)), None, &ctx);
    assert_eq!(rig.workspace.columns[4].chart_ids().len(), 2);
    assert_eq!(
        rig.workspace.right_slot_menu(),
        Some(Some((PanelKind::News, RightSlotSpan::TopRight)))
    );
    assert_eq!(
        rig.workspace.columns[4].chart_ids()[1],
        col4_bot,
        "bottom-right must be restored to its original chart with no duplicate News panel"
    );
    assert!(rig.workspace.slot_span_at(col4_bot).is_none());

    // Restoring right-hand slots brings back both original charts and exact sizes.
    rig.workspace.set_right_slot(None, None, &ctx);
    assert_eq!(rig.workspace.columns, original_columns);
    assert_eq!(rig.workspace.columns[4].chart_ids(), &[col4_top, col4_bot]);
    assert!(rig.workspace.panels.slots.is_plain());
}

/// Offscreen visual verification gallery for generalized panel grid slots (News, Screener,
/// Watchlist, combined cells, and restored ten-chart grid) in Dark and Light themes.
#[test]
#[ignore = "writes pictures"]
fn gallery_of_panel_grid_slots() {
    use crate::model::app_theme::AppTheme;
    use crate::model::panel::RightSlotSpan;
    use crate::model::panel::slot::SpanDirection;
    use crate::ui::render_tests::Clicker;
    use crate::ui::theme;

    for (tag, mode) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut rig = ten_chart_rig();
        quiet(&mut rig);
        let news_host = synthetic_news_host();
        rig.workspace.set_news(&news_host);
        let paper = Arc::new(Mutex::new(rig.paper));
        let mut workspace = rig.workspace;

        let mut screen = Clicker::new(egui::vec2(1600.0, 960.0));
        theme::apply(&screen.context(), mode);
        let ctx = screen.context();

        let render = |screen: &mut Clicker, workspace: &mut ChartWorkspace, name: &str| {
            let mut body = |ui: &mut egui::Ui| {
                workspace.ui(ui, &paper);
            };
            for _ in 0..4 {
                screen.frame(vec![], &mut body);
            }
            screen.save(name, &mut body);
        };

        // 1. News in top-right slot (1 cell).
        workspace.set_right_slot(Some((PanelKind::News, RightSlotSpan::TopRight)), None, &ctx);
        render(&mut screen, &mut workspace, &format!("{tag}-10grid-news-top-right"));

        // 2. News across both right-hand slots (2 cells).
        workspace.set_right_slot(Some((PanelKind::News, RightSlotSpan::BothRight)), None, &ctx);
        render(&mut screen, &mut workspace, &format!("{tag}-10grid-news-both-right"));

        // 3. Screener across both right-hand slots + combined middle chart column!
        workspace.set_right_slot(
            Some((PanelKind::Screener, RightSlotSpan::BothRight)),
            None,
            &ctx,
        );
        let mid_top = workspace.columns[2].chart_ids()[0];
        workspace.expand_place(mid_top, SpanDirection::NextInColumn, &ctx);
        render(
            &mut screen,
            &mut workspace,
            &format!("{tag}-10grid-screener-and-combined"),
        );

        // 4. Restore everything -> exact original 10-chart grid and sizes.
        let mid_slot = workspace.columns[2].chart_ids()[0];
        workspace.restore_place(mid_slot, Some(&ctx));
        workspace.set_right_slot(None, None, &ctx);
        render(&mut screen, &mut workspace, &format!("{tag}-10grid-restored"));
    }
}
