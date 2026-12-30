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
    rig.workspace.add_panel(PanelKind::Orders, &ctx);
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
