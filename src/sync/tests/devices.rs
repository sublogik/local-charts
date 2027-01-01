//! Three devices that draw, edit lists and templates, delete, switch the layouts category, leave the
//! workspace and join it again, go offline, lose answers, restart and are killed half way, at random,
//! over the test cloud, the real journal and the PC hub. Whatever way it goes:
//!
//! * What somebody made is there at the end unless someone who had seen it deleted it. A layout that
//!   survives its deletion has its drawings.
//! * What everyone who changed it had deleted does not come back.
//! * A version never gives way to one it replaced, and a layout is copied only where there was a
//!   conflict.
//! * Every device shows the same.

use super::apply::{drawings_of, layout, put, rows, symbols, template, watchlist};
use super::asset::picture;
use super::away::{approve, pair_again, switch, unpair};
use super::core::{Mac, Raw, mac};
use super::fuzz::Dice;
use super::synced::{held, put as put_shared, remove as remove_shared, shared};
use crate::model::drawings::synced::{Scope, SyncedDrawing};
use crate::store::sync::OutboxOp;
use crate::sync::engine::core::Phase;
use crate::sync::record::policy::{Category, EntityKind};
use crate::sync::transport::ErrorKind;
use crate::sync::transport::mock::{Fault, MockCloud};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const NAMES: [&str; 3] = ["Mac A", "Mac B", "Mac C"];
/// Layouts, lists and templates people make have ids below this. Copies the app makes are above.
const MADE: u64 = 1_000_000;

#[derive(Clone, Copy, PartialEq)]
enum Pairing {
    Joined,
    /// The merge is not approved yet.
    Reviewing,
    Removed,
}

/// A thing somebody changes, by the id every device knows it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Item {
    Layout(u64),
    Drawing(u64),
    Shared(u64),
    List(u64),
    /// A market in a list.
    Row(u64),
    Template(u64),
    /// Pictures are never deleted.
    Picture(u8),
}

/// The content of an item. Each change makes one that never was before.
type Version = String;
type Seen = BTreeSet<(Item, Version)>;

struct Device {
    mac: Mac,
    pairing: Pairing,
    offline: bool,
    category_on: bool,
    /// What it has queued, or had when it left.
    unsent: BTreeSet<Item>,
}

/// A layout or list somebody deleted, and all they had seen by then.
struct Fallen {
    what: Item,
    by: usize,
    seen: Seen,
}

#[derive(Debug, Clone, Copy)]
enum Transport {
    Cloud,
    Journal,
    Hub,
}

struct World {
    cloud: MockCloud,
    devices: Vec<Device>,
    /// The latest version made of each item, and the device it was made on.
    latest: BTreeMap<Item, (Version, usize)>,
    /// Every version each device has shown.
    seen: Vec<Seen>,
    /// What the ones who deleted an item, for itself, had seen of it, and who that was.
    deleted: BTreeMap<(Item, Version), usize>,
    /// The same for a drawing deleted on a copy of its layout, which says nothing of the original.
    deleted_on_copies: Seen,
    /// What arrived from a device that has yet to hear so: to that device nobody else knows of it,
    /// and a deletion elsewhere does not count.
    unconfirmed: BTreeSet<(Item, usize)>,
    fallen: Vec<Fallen>,
    /// What each device deleted along with its layout, and has not shown again since.
    dropped: Vec<Seen>,
    /// What somebody who had seen it replaced, and with what.
    replaced: BTreeMap<(Item, Version), Vec<Version>>,
    /// Layouts as they were before a later version, back from a deletion by the device that says so,
    /// which never saw a later one.
    returned: BTreeSet<(Item, Version, usize)>,
    /// Copies already judged.
    copies: BTreeSet<Version>,
    /// Every version the cloud has held. Not kept for the journal.
    landed: Seen,
    /// The change tags of those.
    versions: BTreeSet<Vec<u8>>,
    /// All that was made on each layout or list, and by whom.
    made_on: BTreeMap<Item, Vec<(Item, Version, usize)>>,
    /// What an item is on, and the chart there.
    place: BTreeMap<Item, (Item, Option<u64>)>,
    most_layouts: usize,
    imported: bool,
    next: u64,
    trace: Vec<String>,
}

fn item_of(kind: EntityKind, id: &str) -> Option<Item> {
    let last = id.rsplit('.').next()?.parse().ok();
    Some(match kind {
        EntityKind::Layout => Item::Layout(last?),
        EntityKind::LayoutDrawing => Item::Drawing(last?),
        EntityKind::SyncedDrawing => Item::Shared(last?),
        EntityKind::Watchlist => Item::List(last?),
        EntityKind::ChartTemplate => Item::Template(last?),
        _ => return None,
    })
}

/// Everything a device shows. A drawing can be on the copies of a layout as well.
fn shown(mac: &Mac) -> HashMap<Item, Vec<Version>> {
    let mut shown: HashMap<Item, Vec<Version>> = HashMap::new();
    let mut add = |item, version| shown.entry(item).or_default().push(version);
    let named = |row: &Value| {
        let name = row["name"].as_str().unwrap().to_owned();
        (row["id"].as_u64().unwrap(), name)
    };
    for row in rows(mac, "saved_view") {
        let (id, name) = named(&row);
        add(Item::Layout(id), name);
        for (_, id, price) in all_drawings(&row) {
            add(Item::Drawing(id), price.to_string());
        }
    }
    for drawing in held(mac) {
        add(Item::Shared(drawing.id), drawing.z.to_string());
    }
    for row in rows(mac, "watchlist") {
        let (id, name) = named(&row);
        add(Item::List(id), name);
        for symbol in symbols(&row) {
            add(Item::Row(symbol[1..].parse().unwrap()), symbol);
        }
    }
    for row in rows(mac, "chart_template") {
        let (id, name) = named(&row);
        add(Item::Template(id), name);
    }
    let kept = mac.store.lock().unwrap().asset_ids().unwrap();
    for seed in 0..PICTURES {
        if kept.contains(&picture_id(seed)) {
            add(Item::Picture(seed), String::new());
        }
    }
    shown
}

const PICTURES: u8 = 3;

fn picture_id(seed: u8) -> String {
    static IDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    IDS.get_or_init(|| (0..PICTURES).map(|seed| picture(seed).id).collect())[seed as usize].clone()
}

/// The chart, id and price of each drawing.
fn all_drawings(row: &Value) -> Vec<(u64, u64, f64)> {
    let charts = row["charts"].as_array().unwrap();
    let ids = charts.iter().map(|chart| chart["id"].as_u64().unwrap());
    ids.flat_map(|chart| {
        let drawings = drawings_of(row, chart).into_iter();
        drawings.map(move |(id, price)| (chart, id, price))
    })
    .collect()
}

/// All that has to be the same everywhere.
fn holds(mac: &Mac) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for row in rows(mac, "saved_view") {
        let charts = row["charts"].as_array().unwrap();
        let charts: Vec<_> = charts
            .iter()
            .map(|chart| {
                let mut drawings = drawings_of(&row, chart["id"].as_u64().unwrap());
                drawings.sort_by_key(|(id, _)| *id);
                format!("{} {} {drawings:?}", chart["id"], chart["symbol"])
            })
            .collect();
        all.insert(format!("layout {} {} {charts:?}", row["id"], row["name"]));
    }
    for d in held(mac) {
        all.insert(format!("shared {} {:?} {}", d.id, d.scope, d.z));
    }
    for row in rows(mac, "watchlist") {
        let markets = symbols(&row);
        all.insert(format!("list {} {} {markets:?}", row["id"], row["name"]));
    }
    for row in rows(mac, "chart_template") {
        all.insert(format!("template {} {}", row["id"], row["name"]));
    }
    for id in mac.store.lock().unwrap().asset_ids().unwrap() {
        all.insert(format!("picture {id}"));
    }
    all
}

/// The name of the version a copy was made of.
fn copied_from(name: &str) -> Option<&str> {
    let (from, _) = name.split_once(" (conflict").or(name.split_once(" · "))?;
    Some(from)
}

impl World {
    fn new(transport: Transport, dice: &mut Dice) -> Self {
        let cloud = match transport {
            Transport::Cloud => MockCloud::new(),
            Transport::Journal => MockCloud::journal(),
            Transport::Hub => {
                MockCloud::direct(crate::sync::hub::Hub::memory(crate::clock::now_ms))
            }
        };
        let devices = NAMES
            .iter()
            .map(|name| {
                let mut mac = mac(&cloud, name, "acct", Some("acct"));
                mac.apply = true;
                mac.core.transport_mut().checks_deletes = true;
                mac.core.start();
                mac.run();
                Device {
                    mac,
                    pairing: Pairing::Joined,
                    offline: false,
                    category_on: true,
                    unsent: BTreeSet::new(),
                }
            })
            .collect();
        let mut world = Self {
            cloud,
            devices,
            latest: BTreeMap::new(),
            seen: vec![BTreeSet::new(); NAMES.len()],
            deleted: BTreeMap::new(),
            deleted_on_copies: BTreeSet::new(),
            unconfirmed: BTreeSet::new(),
            fallen: Vec::new(),
            dropped: vec![Seen::new(); NAMES.len()],
            replaced: BTreeMap::new(),
            returned: BTreeSet::new(),
            copies: BTreeSet::new(),
            landed: BTreeSet::new(),
            versions: BTreeSet::new(),
            made_on: BTreeMap::new(),
            place: BTreeMap::new(),
            most_layouts: if dice.roll(3) == 0 { 7 } else { 4 },
            imported: false,
            next: 100,
            trace: Vec::new(),
        };
        world.new_layout(0);
        world.new_layout(0);
        world.settle().unwrap();
        world
    }

    fn fresh(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn say(&mut self, who: usize, what: impl std::fmt::Display) {
        self.trace.push(format!("{}: {what}", NAMES[who]));
    }

    fn made(&mut self, who: usize, item: Item, version: impl ToString) {
        let version = version.to_string();
        let seen = self.seen[who].iter();
        let before = seen.filter(|(of, was)| *of == item && *was != version);
        for it in before {
            let by = self.replaced.entry(it.clone()).or_default();
            by.push(version.clone());
        }
        let on = match item {
            Item::Layout(_) | Item::List(_) => Some(item),
            _ => self.place.get(&item).map(|(on, _)| *on),
        };
        if let Some(on) = on {
            let made = self.made_on.entry(on).or_default();
            made.push((item, version.clone(), who));
        }
        self.latest.insert(item, (version, who));
    }

    fn draws(&mut self, who: usize, on: (u64, u64), id: u64, price: f64) {
        let item = Item::Drawing(id);
        if on.0 < MADE {
            self.place.insert(item, (Item::Layout(on.0), Some(on.1)));
            self.made(who, item, price);
        } else {
            let price = price.to_string();
            let made = self.made_on.entry(Item::Layout(on.0)).or_default();
            made.push((item, price.clone(), who));
            self.latest.insert(item, (price, who));
        }
    }

    fn deletes(&mut self, who: usize, item: Item) {
        let seen = self.seen[who].iter().filter(|(of, _)| *of == item);
        self.deleted.extend(seen.map(|it| (it.clone(), who)));
    }

    fn deletes_on(&mut self, who: usize, layout: u64, drawing: u64) {
        let item = Item::Drawing(drawing);
        if layout < MADE {
            return self.deletes(who, item);
        }
        let seen = self.seen[who].iter().filter(|(of, _)| *of == item);
        self.deleted_on_copies.extend(seen.cloned());
    }

    fn new_layout(&mut self, who: usize) {
        let (id, n) = (self.fresh(), self.fresh());
        let name = format!("L{n}");
        let symbol = format!("S{n}");
        let (one, two) = ((self.fresh(), n as f64), (self.fresh(), n as f64));
        let mut layouts = self.layouts(who);
        layouts.push(layout(id, &name, &[(1, &symbol, &[one]), (2, "ETH", &[two])]).0);
        self.save(who, layouts);
        self.made(who, Item::Layout(id), &name);
        self.draws(who, (id, 1), one.0, one.1);
        self.draws(who, (id, 2), two.0, two.1);
        self.say(
            who,
            format!("makes layout {id} {name} with {one:?} {two:?}"),
        );
    }

    fn layouts(&self, who: usize) -> Vec<Value> {
        rows(&self.devices[who].mac, "saved_view")
    }

    /// As the app does it: what is shared on a layout goes with it.
    fn save(&self, who: usize, layouts: Vec<Value>) {
        let mac = &self.devices[who].mac;
        let mut gone: BTreeSet<_> = self.layouts(who).iter().map(|l| l["id"].as_u64()).collect();
        for layout in &layouts {
            gone.remove(&layout["id"].as_u64());
        }
        let on =
            |d: &SyncedDrawing| matches!(d.scope, Scope::Layout(id) if gone.contains(&Some(id)));
        let gone: Vec<u64> = held(mac).iter().filter(|d| on(d)).map(|d| d.id).collect();
        let layouts: Vec<Raw> = layouts.into_iter().map(Raw).collect();
        let store = mac.store.lock().unwrap();
        store
            .in_transaction(|| {
                store.replace_documents("saved_view", &layouts)?;
                store.remove_synced_drawings(&gone)
            })
            .unwrap();
    }

    fn delete_layouts(&mut self, who: usize, gone: &[u64]) {
        let mut layouts = self.layouts(who);
        layouts.retain(|row| !gone.contains(&row["id"].as_u64().unwrap()));
        for &layout in gone {
            let seen = self.seen[who].clone();
            let what = Item::Layout(layout);
            let on_it = |(item, _): &&(Item, Version)| self.is_on(*item, Some(what));
            let on_it: Vec<_> = seen.iter().filter(on_it).cloned().collect();
            self.dropped[who].extend(on_it);
            self.fallen.push(Fallen {
                what,
                by: who,
                seen,
            });
            self.say(who, format!("deletes layout {layout}"));
        }
        self.save(who, layouts);
    }

    fn edit(&mut self, who: usize, dice: &mut Dice) {
        match dice.roll(10) {
            0 | 1 => return self.edit_list(who, dice),
            2 => return self.edit_template(who, dice),
            3 if dice.roll(6) == 0 => {
                let seed = dice.roll(PICTURES as usize) as u8;
                let store = self.devices[who].mac.store.lock().unwrap();
                store.put_asset(&picture(seed)).unwrap();
                drop(store);
                self.made(who, Item::Picture(seed), "");
                return self.say(who, format!("adds picture {seed}"));
            }
            _ => {}
        }
        let mut layouts = self.layouts(who);
        let few = layouts.len() < self.most_layouts;
        if layouts.is_empty() || (few && dice.roll(12) == 0) {
            return self.new_layout(who);
        }
        let at = dice.roll(layouts.len());
        let id = layouts[at]["id"].as_u64().unwrap();
        let charts = layouts[at]["charts"].as_array().unwrap().len();
        if charts == 0 {
            return;
        }
        let chart = dice.roll(charts);
        let number = layouts[at]["charts"][chart]["id"].as_u64().unwrap();
        let n = self.fresh();
        let price = n as f64;
        let line = |id: u64| {
            let end = |time_ms| json!({"time_ms": time_ms, "price": price});
            json!({"TrendLine": {"id": id, "a": end(1), "b": end(2)}})
        };
        let list = layouts[at]["charts"][chart]["drawings"]
            .as_array_mut()
            .unwrap();
        match dice.roll(17) {
            0..=4 => {
                list.push(line(n));
                self.draws(who, (id, number), n, price);
                self.say(who, format!("draws {n} on {id}.{number}"));
            }
            5..=7 if !list.is_empty() => {
                let which = dice.roll(list.len());
                let drawn = list[which]["TrendLine"]["id"].as_u64().unwrap();
                list[which] = line(drawn);
                self.draws(who, (id, number), drawn, price);
                self.say(who, format!("moves {drawn} on {id}.{number} to {price}"));
            }
            8 if !list.is_empty() => {
                let gone = list.remove(dice.roll(list.len()));
                let gone = gone["TrendLine"]["id"].as_u64().unwrap();
                self.deletes_on(who, id, gone);
                self.say(who, format!("deletes {gone} on {id}.{number}"));
            }
            9 | 10 => {
                layouts[at]["name"] = json!(format!("L{n}"));
                self.made(who, Item::Layout(id), format!("L{n}"));
                self.say(who, format!("renames {id} to L{n}"));
            }
            11 => {
                layouts[at]["name"] = json!(format!("L{n}"));
                layouts[at]["charts"][chart]["symbol"] = json!(format!("S{n}"));
                self.made(who, Item::Layout(id), format!("L{n}"));
                self.say(who, format!("changes a symbol of {id}, now L{n}"));
            }
            12 if charts > 1 => {
                let gone = drawings_of(&layouts[at], number);
                let layout_id = id;
                for (id, _) in &gone {
                    self.deletes_on(who, layout_id, *id);
                }
                layouts[at]["charts"].as_array_mut().unwrap().remove(chart);
                layouts[at]["name"] = json!(format!("L{n}"));
                self.made(who, Item::Layout(id), format!("L{n}"));
                self.say(who, format!("removes {id}.{number}, now L{n}: {gone:?}"));
            }
            13 => {
                let drawing = shared(n, Scope::Layout(id), price);
                put_shared(&self.devices[who].mac, std::slice::from_ref(&drawing));
                let item = Item::Shared(drawing.id);
                self.place.insert(item, (Item::Layout(id), None));
                self.made(who, item, drawing.z);
                return self.say(who, format!("shares {} on {id}", drawing.id));
            }
            14 => {
                let on = held(&self.devices[who].mac);
                let Some(drawing) = on.first() else { return };
                self.deletes(who, Item::Shared(drawing.id));
                remove_shared(&self.devices[who].mac, std::slice::from_ref(drawing));
                return self.say(who, format!("deletes shared {}", drawing.id));
            }
            15 => {
                // Clearing most of many at once waits to be confirmed.
                let ids = layouts.iter().map(|row| row["id"].as_u64().unwrap());
                let ids: Vec<u64> = match layouts.len() >= 5 && dice.roll(2) == 0 {
                    true => ids.skip(1).collect(),
                    false => vec![id],
                };
                return self.delete_layouts(who, &ids);
            }
            16 if !self.imported && dice.roll(3) == 0 => {
                self.imported = true;
                for _ in 0..120 {
                    let n = self.fresh();
                    list.push(line(n));
                    self.draws(who, (id, number), n, price);
                }
                self.say(who, format!("draws 120 at {price} on {id}.{number}"));
            }
            _ => return,
        }
        self.save(who, layouts);
    }

    fn edit_list(&mut self, who: usize, dice: &mut Dice) {
        let mut lists: Vec<(u64, String, Vec<u64>)> = rows(&self.devices[who].mac, "watchlist")
            .iter()
            .map(|row| {
                let markets = symbols(row)
                    .iter()
                    .map(|s| s[1..].parse().unwrap())
                    .collect();
                let name = row["name"].as_str().unwrap().to_owned();
                (row["id"].as_u64().unwrap(), name, markets)
            })
            .collect();
        let n = self.fresh();
        let at = dice.roll(lists.len().max(1));
        match dice.roll(8) {
            _ if lists.is_empty() => {
                lists.push((n, format!("W{n}"), Vec::new()));
                self.made(who, Item::List(n), format!("W{n}"));
                self.say(who, format!("makes list {n}"));
            }
            0..=3 => {
                lists[at].2.push(n);
                let on = Item::List(lists[at].0);
                self.place.insert(Item::Row(n), (on, None));
                self.made(who, Item::Row(n), format!("S{n}"));
                self.say(who, format!("adds S{n} to list {}", lists[at].0));
            }
            4 | 5 if !lists[at].2.is_empty() => {
                let which = dice.roll(lists[at].2.len());
                let gone = lists[at].2.remove(which);
                self.deletes(who, Item::Row(gone));
                // It is a change of the list, which nobody who deletes the list has seen.
                let on = Item::List(lists[at].0);
                let made = self.made_on.entry(on).or_default();
                made.push((Item::Row(gone), "removed".into(), who));
                self.say(who, format!("removes S{gone} from list {}", lists[at].0));
            }
            6 => {
                lists[at].1 = format!("W{n}");
                self.made(who, Item::List(lists[at].0), format!("W{n}"));
                self.say(who, format!("renames list {} to W{n}", lists[at].0));
            }
            7 => {
                let (id, ..) = lists.remove(at);
                let seen = self.seen[who].clone();
                self.fallen.push(Fallen {
                    what: Item::List(id),
                    by: who,
                    seen,
                });
                self.say(who, format!("deletes list {id}"));
            }
            _ => return,
        }
        let lists: Vec<Raw> = lists
            .iter()
            .map(|(id, name, markets)| {
                let markets: Vec<_> = markets.iter().map(|m| (*m, format!("S{m}"))).collect();
                let markets: Vec<_> = markets.iter().map(|(m, s)| (*m, s.as_str())).collect();
                watchlist(*id, name, &markets, false)
            })
            .collect();
        put(&self.devices[who].mac, &lists);
    }

    fn edit_template(&mut self, who: usize, dice: &mut Dice) {
        let mut all: Vec<(u64, String)> = rows(&self.devices[who].mac, "chart_template")
            .iter()
            .map(|row| {
                let name = row["name"].as_str().unwrap().to_owned();
                (row["id"].as_u64().unwrap(), name)
            })
            .collect();
        let n = self.fresh() + 1_000;
        if all.is_empty() || dice.roll(3) == 0 {
            all.push((n, format!("T{n}")));
            self.made(who, Item::Template(n), format!("T{n}"));
            self.say(who, format!("makes template {n}"));
        } else {
            let at = dice.roll(all.len());
            let id = all[at].0;
            if dice.roll(3) == 0 {
                all.remove(at);
                self.deletes(who, Item::Template(id));
                self.say(who, format!("deletes template {id}"));
            } else {
                all[at].1 = format!("T{n}");
                self.made(who, Item::Template(id), format!("T{n}"));
                self.say(who, format!("renames template {id} to T{n}"));
            }
        }
        let all: Vec<Raw> = all.iter().map(|(id, name)| template(*id, name)).collect();
        let store = self.devices[who].mac.store.lock().unwrap();
        store.replace_documents("chart_template", &all).unwrap();
    }

    /// The app is quit and launched again.
    fn restart(&mut self, who: usize) {
        let device = &mut self.devices[who];
        if device.pairing == Pairing::Removed {
            return;
        }
        device.mac.relaunch(&self.cloud, NAMES[who]);
        device.mac.core.transport_mut().checks_deletes = true;
        device.mac.core.transport_mut().offline = device.offline;
        device.mac.start();
    }

    fn switch_category(&mut self, who: usize) {
        let device = &mut self.devices[who];
        device.category_on = !device.category_on;
        let on = device.category_on;
        if device.pairing == Pairing::Joined {
            switch(&mut device.mac, Category::Layouts, on);
        } else {
            // Only the selection changes before the merge.
            let store = device.mac.store.lock().unwrap();
            store.set_category_enabled(Category::Layouts, on).unwrap();
        }
        self.say(who, format!("layouts on: {on}"));
    }

    /// The next step of leaving the workspace and joining it again.
    fn change_pairing(&mut self, who: usize, dice: &mut Dice) -> Result<(), String> {
        let device = &mut self.devices[who];
        let next = match device.pairing {
            Pairing::Joined => {
                unpair(&mut device.mac);
                self.cloud.remove_device(NAMES[who]);
                Pairing::Removed
            }
            Pairing::Removed => {
                pair_again(&mut device.mac, &self.cloud, NAMES[who]);
                device.mac.core.transport_mut().checks_deletes = true;
                device.mac.core.transport_mut().offline = device.offline;
                device.mac.run();
                Pairing::Reviewing
            }
            Pairing::Reviewing if dice.roll(4) == 0 => {
                unpair(&mut device.mac);
                self.cloud.remove_device(NAMES[who]);
                Pairing::Removed
            }
            Pairing::Reviewing if device.mac.phase() == Phase::AwaitingJoin => {
                approve(&mut device.mac);
                // What is merged is what was reviewed: anything later comes with the next fetch.
                self.look()?;
                self.devices[who].mac.run();
                Pairing::Joined
            }
            Pairing::Reviewing => return Ok(()),
        };
        self.devices[who].pairing = next;
        self.say(
            who,
            match next {
                Pairing::Joined => "approves the merge",
                Pairing::Reviewing => "pairs again",
                Pairing::Removed => "leaves",
            },
        );
        Ok(())
    }

    fn sync(&mut self, who: usize) {
        let device = &mut self.devices[who];
        if device.pairing != Pairing::Removed {
            device.mac.core.request_sync();
            device.mac.run();
            device.mac.batches.clear();
            device.mac.effects.clear();
            device.mac.reports.clear();
        }
    }

    /// The app dies in the middle of a sync: with answers unread, or with what it fetched saved but
    /// not the position it fetched to.
    fn kill(&mut self, who: usize, dice: &mut Dice) {
        let device = &mut self.devices[who];
        if device.pairing == Pairing::Removed {
            return;
        }
        if dice.roll(3) == 0 {
            device.mac.hold_applies = true;
            device.mac.core.request_sync();
            device.mac.run();
            let unapplied = std::mem::take(&mut device.mac.unapplied);
            for batch in std::mem::take(&mut device.mac.batches) {
                if unapplied.contains(&batch.id) {
                    device.mac.apply_to_store(&batch);
                }
            }
            device.mac.hold_applies = false;
        } else {
            device.mac.sync_until_killed(dice.roll(7));
        }
        self.restart(who);
        self.say(who, "is killed while it syncs");
    }

    fn step(&mut self, dice: &mut Dice) -> Result<(), String> {
        let who = dice.roll(self.devices.len());
        match dice.roll(49) {
            0..=15 => self.edit(who, dice),
            16..=27 => {
                self.sync(who);
                self.say(who, "syncs");
            }
            28 | 29 => {
                self.devices[who].mac.advance(dice.roll(600) as i64 * 1000);
                self.devices[who].mac.run();
            }
            30..=32 => {
                let device = &mut self.devices[who];
                device.offline = !device.offline;
                let offline = device.offline;
                device.mac.core.transport_mut().offline = offline;
                self.say(who, format!("offline: {offline}"));
            }
            33 => {
                self.restart(who);
                self.say(who, "restarts");
            }
            34 | 35 => {
                let fault = match dice.roll(4) {
                    0 => Fault::Send(ErrorKind::Network, None),
                    1 => Fault::Fetch(ErrorKind::Network),
                    _ => Fault::ReplyLost,
                };
                self.trace.push(format!("fault: {fault:?}"));
                self.cloud.inject(fault);
            }
            36 | 37 => self.switch_category(who),
            38 | 39 => self.kill(who, dice),
            43..=48 => {
                // What was just edited goes at once, before anything is asked for.
                self.edit(who, dice);
                if self.devices[who].pairing != Pairing::Removed {
                    self.devices[who].mac.run();
                    self.say(who, "uploads");
                }
            }
            40 => {
                let store = self.devices[who].mac.store.lock().unwrap();
                store.release_held().unwrap();
                drop(store);
                self.say(who, "confirms the deletions");
            }
            _ => self.change_pairing(who, dice)?,
        }
        self.look()
    }

    /// The device that made the latest version of an item shows it, or one that replaced it.
    /// A version that nobody who saw it deleted never vanishes from there, unless another device
    /// holds it, in a copy it has yet to send: what comes of that is seen at the end.
    fn look(&mut self) -> Result<(), String> {
        let shown: Vec<_> = self.devices.iter().map(|d| shown(&d.mac)).collect();
        for (seen, shown) in self.seen.iter_mut().zip(&shown) {
            for (item, versions) in shown {
                for version in versions {
                    if !seen.contains(&(*item, version.clone())) {
                        seen.insert((*item, version.clone()));
                    }
                }
            }
        }
        for (dropped, shown) in self.dropped.iter_mut().zip(&shown) {
            dropped.retain(|(item, version)| {
                let shown = shown.get(item);
                shown.is_none_or(|versions| !versions.contains(version))
            });
        }
        // Before the copies are judged: one can be made of what has just arrived.
        let mut again = Seen::new();
        for record in self.cloud.records() {
            if let Some((kind, id)) = record.name.split_once('.')
                && let Some(item) = EntityKind::from_prefix(kind).and_then(|k| item_of(k, id))
                && self.versions.insert(record.system_fields)
            {
                let it = (item, version_in(&record.payload));
                if !self.landed.insert(it.clone()) {
                    again.insert(it);
                }
            }
        }
        self.note_returned(&shown, &again);
        self.check_copies()?;
        for (who, device) in self.devices.iter_mut().enumerate() {
            // After leaving, what was queued then is still not known to have arrived.
            if device.pairing == Pairing::Joined {
                let queued = device.mac.outbox().into_iter();
                device.unsent = queued
                    .filter(|row| row.op == OutboxOp::Upsert)
                    .filter_map(|row| item_of(row.kind, &row.sync_id))
                    .collect();
            }
            for item in &device.unsent {
                let mut elsewhere = (0..NAMES.len()).filter(|other| *other != who);
                if elsewhere.any(|other| self.seen[other].iter().any(|(of, _)| of == item)) {
                    self.unconfirmed.insert((*item, who));
                }
            }
        }
        for (item, (version, by)) in &mut self.latest {
            match shown[*by].get(item) {
                Some(versions) if versions.contains(version) => {}
                Some(versions) => version.clone_from(&versions[0]),
                None => {
                    let it = (*item, version.clone());
                    let known = self.deleted.contains_key(&it)
                        || self.deleted_on_copies.contains(&it)
                        || self.fallen.iter().any(|f| f.seen.contains(&it))
                        || went_as_copy(&self.fallen, *item, version)
                        || shown.iter().any(|on| is_kept_elsewhere(on, *item, version));
                    if !known {
                        return Err(format!("{item:?} {version} vanished from {}", NAMES[*by]));
                    }
                }
            }
        }
        Ok(())
    }

    /// Everyone paired, online, with the category on, until nothing moves.
    fn settle(&mut self) -> Result<(), String> {
        for who in 0..self.devices.len() {
            self.devices[who].offline = false;
            self.devices[who].mac.core.transport_mut().offline = false;
            self.devices[who].mac.advance(3_600_000);
            if !self.devices[who].category_on {
                self.switch_category(who);
            }
            // A roll that never leaves at the review again.
            let mut dice = Dice(1);
            for _ in 0..40 {
                if self.devices[who].pairing == Pairing::Joined {
                    break;
                }
                self.sync(who);
                self.change_pairing(who, &mut dice)?;
                self.look()?;
            }
            assert!(self.devices[who].pairing == Pairing::Joined);
        }
        for _ in 0..10 {
            for who in 0..self.devices.len() {
                let device = &mut self.devices[who];
                device.mac.store.lock().unwrap().release_held().unwrap();
                device.mac.advance(3_600_000);
                self.sync(who);
                self.look()?;
                self.sync(who);
                self.look()?;
            }
        }
        Ok(())
    }

    fn check_end(&self) -> Result<(), String> {
        let first = holds(&self.devices[0].mac);
        for (who, device) in self.devices.iter().enumerate() {
            let queued = device.mac.outbox();
            if !queued.is_empty() {
                let status = device.mac.core.status();
                return Err(format!(
                    "{} still queues: {status:?} {queued:?}",
                    NAMES[who]
                ));
            }
            let theirs = holds(&device.mac);
            if theirs != first {
                let here: Vec<_> = first.difference(&theirs).collect();
                let there: Vec<_> = theirs.difference(&first).collect();
                let name = NAMES[who];
                return Err(format!(
                    "Mac A and {name} differ:\n only on A {here:?}\n only there {there:?}"
                ));
            }
        }
        let layouts = self.layouts(0);
        let shown = shown(&self.devices[0].mac);
        for (item, (version, _)) in &self.latest {
            if !shown.contains_key(item)
                && !self.may_be_gone(&layouts, *item, version)
                && !is_kept_elsewhere(&shown, *item, version)
            {
                return Err(format!("{item:?} {version} is gone at the end"));
            }
        }
        self.check_nothing_came_back(&layouts, &shown)
    }

    /// Whether someone who had seen this version deleted it. With a layout only counts while the
    /// layout, and the chart, are gone too.
    fn may_be_gone(&self, layouts: &[Value], item: Item, version: &str) -> bool {
        let it = (item, version.to_owned());
        if self.deleted.contains_key(&it) || self.deleted_on_copies.contains(&it) {
            return true;
        }
        // Of two versions of a template the later stays, and that one can have been deleted.
        if matches!(item, Item::Template(_)) && self.deleted.keys().any(|(of, _)| *of == item) {
            return true;
        }
        let fallen = self.fallen.iter().filter(|f| f.seen.contains(&it));
        if matches!(item, Item::Layout(_) | Item::List(_)) {
            return fallen.into_iter().any(|f| f.what == item)
                || went_as_copy(&self.fallen, item, version);
        }
        // One can be on a copy only, and go with that.
        let on_copy = |f: &Fallen| matches!(f.what, Item::Layout(id) if id >= MADE);
        if self
            .fallen
            .iter()
            .any(|f| on_copy(f) && f.seen.contains(&it))
        {
            return true;
        }
        let Some((on, chart)) = self.place.get(&item) else {
            return false;
        };
        let survives = match on {
            Item::Layout(on) => layouts.iter().any(|row| {
                let charts = row["charts"].as_array().unwrap();
                let has = |chart| charts.iter().any(|c| c["id"] == chart);
                row["id"] == *on && chart.is_none_or(has)
            }),
            // A list that comes back has what the one who changed it saw.
            _ => false,
        };
        fallen.into_iter().filter(|f| f.what == *on).any(|f| {
            // The journal says what went with the layout, and all that was sent is back with it.
            if self.cloud.is_journal() {
                let mut others = (0..NAMES.len()).filter(|other| *other != f.by);
                return !survives || !others.any(|other| self.seen[other].contains(&it));
            }
            // In the cloud it comes back as the ones who changed it since had it. One that had not
            // seen this brings it back without, and to the rest that is a deletion like any other.
            let too = |who| self.fallen.iter().any(|f| f.what == *on && f.by == who);
            let others: BTreeSet<_> = self.made_on[on]
                .iter()
                .map(|(item, version, who)| ((*item, version.clone()), *who))
                .filter(|(it, who)| {
                    !f.seen.contains(it) && (!too(*who) || self.landed.contains(it))
                })
                .map(|(_, who)| who)
                .collect();
            // Nor does one that deleted it with the layout too, and then changed the layout again
            // when that was back without this.
            let had_it = |who: &usize| !self.dropped[*who].contains(&it);
            let known =
                others.iter().any(had_it) && others.iter().all(|who| self.seen[*who].contains(&it));
            !survives || !known
        })
    }

    fn check_nothing_came_back(
        &self,
        layouts: &[Value],
        shown: &HashMap<Item, Vec<Version>>,
    ) -> Result<(), String> {
        let mut main: BTreeSet<(Item, Version)> = BTreeSet::new();
        for (item, versions) in shown {
            if !matches!(item, Item::Drawing(_)) {
                main.extend(versions.iter().map(|version| (*item, version.clone())));
            }
        }
        for row in layouts.iter().filter(|row| row["id"].as_u64() < Some(MADE)) {
            for (_, id, price) in all_drawings(row) {
                main.insert((Item::Drawing(id), price.to_string()));
            }
        }
        for it in &main {
            let (item, version) = it;
            let on = match item {
                Item::Layout(id) if *id >= MADE => continue,
                Item::Layout(_) | Item::List(_) => Some(*item),
                _ => self.place.get(item).map(|(on, _)| *on),
            };
            // A layout that comes back brings what was deleted on it just before.
            let fell = self.fallen.iter().filter(|f| Some(f.what) == on);
            let fell: Vec<_> = fell.collect();
            let excused = |by: usize| {
                let mut waiting = self.unconfirmed.iter().filter(|(_, who)| *who != by);
                waiting.any(|(of, _)| of == item || on == Some(*of) || self.is_on(*of, on))
            };
            if fell.is_empty() && self.deleted.get(it).is_some_and(|by| !excused(*by)) {
                return Err(format!("{item:?} {version} came back"));
            }
            let unheard = self.unconfirmed.iter().any(|(of, _)| of == item);
            if fell.is_empty() && !unheard && self.replaced.contains_key(it) {
                return Err(format!(
                    "{item:?} {version} is back in place of a later one"
                ));
            }
            let made = on.and_then(|on| self.made_on.get(&on));
            for fallen in fell {
                let all_seen = made
                    .into_iter()
                    .flatten()
                    .all(|(item, version, _)| fallen.seen.contains(&(*item, version.clone())));
                if all_seen && !excused(fallen.by) {
                    return Err(format!(
                        "{item:?} {version} came back after all it was on went"
                    ));
                }
            }
        }
        Ok(())
    }

    fn is_on(&self, item: Item, on: Option<Item>) -> bool {
        on.is_some() && self.place.get(&item).map(|(on, _)| *on) == on
    }

    /// Notes who brought an earlier version of a layout back. In the cloud it has to have arrived
    /// `again` for that. The journal does not say.
    fn note_returned(&mut self, shown: &[HashMap<Item, Vec<Version>>], again: &Seen) {
        for fallen in &self.fallen {
            let item = fallen.what;
            for (who, shown) in shown.iter().enumerate() {
                for version in shown.get(&item).into_iter().flatten() {
                    let it = (item, version.clone());
                    let later = self.replaced.get(&it).into_iter().flatten();
                    let mut later = later.map(|later| (item, later.clone())).peekable();
                    if later.peek().is_some()
                        && !later.any(|later| self.seen[who].contains(&later))
                        && (self.cloud.is_journal() || again.contains(&it))
                    {
                        self.returned.insert((item, version.clone(), who));
                    }
                }
            }
        }
    }

    /// Whether another device brought a layout back as `version`.
    fn is_back(&self, who: usize, version: &str) -> bool {
        let mut returned = self.returned.iter();
        returned.any(|(_, was, by)| was == version && *by != who)
    }

    /// A copy is made of a version that nobody had replaced, as far as the device that makes it
    /// knows, or to keep a drawing. Others get it from there.
    fn check_copies(&mut self) -> Result<(), String> {
        for who in 0..NAMES.len() {
            let layouts = self.layouts(who);
            for copy in &layouts {
                let name = copy["name"].as_str().unwrap();
                let Some(from) = copied_from(name) else {
                    continue;
                };
                if !self.copies.insert(name.to_owned()) {
                    continue;
                }
                let knows = |(it, by): (&(Item, Version), &Vec<Version>)| {
                    let seen = |v: &Version| self.seen[who].contains(&(it.0, v.clone()));
                    let heard = !self.unconfirmed.contains(&(it.0, who));
                    heard && matches!(it.0, Item::Layout(_)) && it.1 == from && by.iter().any(seen)
                };
                let others: Vec<_> = layouts
                    .iter()
                    .filter(|other| other["id"].as_u64() < Some(MADE))
                    .flat_map(all_drawings)
                    .collect();
                let alone = |(_, id, price): &(u64, u64, f64)| {
                    !others.iter().any(|(_, i, p)| (i, p) == (id, price))
                };
                if self.replaced.iter().any(knows)
                    && !all_drawings(copy).iter().any(alone)
                    && !self.is_back(who, from)
                {
                    return Err(format!("{name} is a copy of a version that was replaced"));
                }
            }
        }
        Ok(())
    }
}

/// Whether a layout was deleted, and this version of it, which was kept in a copy, with the copy.
fn went_as_copy(fallen: &[Fallen], item: Item, version: &str) -> bool {
    let of_it = |f: &Fallen| {
        let mut names = f.seen.iter().filter(|(of, _)| *of == f.what);
        names.any(|(_, name)| copied_from(name) == Some(version))
    };
    matches!(item, Item::Layout(_))
        && fallen.iter().any(|f| f.what == item)
        && fallen.iter().any(of_it)
}

/// The name or price in a record.
fn version_in(payload: &[u8]) -> Version {
    // Inspect the same unwrapped document the receiving engine validates.
    let bytes = crate::sync::record::from_wire(payload.to_vec()).unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    let price = value.pointer("/drawing/TrendLine/a/price");
    match (price.and_then(Value::as_f64), &value["z"], &value["name"]) {
        (Some(price), ..) => price.to_string(),
        (_, Value::Number(z), _) => z.to_string(),
        (.., name) => name.as_str().unwrap_or_default().to_owned(),
    }
}

/// Whether a version is there under another id: in the copy of a layout, or a drawing that moved
/// to an id of its own.
fn is_kept_elsewhere(shown: &HashMap<Item, Vec<Version>>, item: Item, version: &str) -> bool {
    shown.iter().any(|(other, versions)| {
        let named = |v: &Version| v == version || copied_from(v) == Some(version);
        std::mem::discriminant(other) == std::mem::discriminant(&item) && versions.iter().any(named)
    })
}

/// One step. It starts with the dice as they were when it was first taken, and numbers what it makes
/// from a place of its own, so it does much the same without another one before it.
#[derive(Clone, Copy)]
struct Step {
    dice: Option<u64>,
    numbers: u64,
}

struct Failure {
    why: String,
    trace: Vec<String>,
    steps: Vec<Step>,
}

impl Failure {
    /// The same whatever the items are called.
    fn kind(&self) -> String {
        let first = self.why.split([':', '\n']).next().unwrap_or_default();
        first.chars().filter(|c| !c.is_ascii_digit()).collect()
    }
}

fn play(seed: u64, steps: Vec<Step>, transport: Transport) -> Result<(), Failure> {
    let mut dice = Dice(seed.wrapping_mul(7919) + 1);
    let mut world = World::new(transport, &mut dice);
    let mut result = Ok(());
    let mut taken = Vec::new();
    for step in steps {
        dice.0 = step.dice.unwrap_or(dice.0);
        world.next = step.numbers;
        taken.push(Step {
            dice: Some(dice.0),
            ..step
        });
        result = world.step(&mut dice);
        if result.is_err() {
            break;
        }
    }
    result
        .and_then(|()| {
            world.trace.push("everyone settles".into());
            world.settle()?;
            world.check_end()
        })
        .map_err(|why| Failure {
            why,
            trace: world.trace,
            steps: taken,
        })
}

/// Leaves out every step that the failure happens without.
fn shrink(seed: u64, transport: Transport, mut failure: Failure) -> Failure {
    let kind = failure.kind();
    let mut size = failure.steps.len().div_ceil(2);
    while size > 0 {
        let (mut at, mut fewer) = (0, false);
        while at < failure.steps.len() {
            let mut steps = failure.steps.clone();
            steps.drain(at..(at + size).min(steps.len()));
            match play(seed, steps, transport) {
                Err(still) if still.kind() == kind => (failure, fewer) = (still, true),
                _ => at += size,
            }
        }
        if size > 1 || !fewer {
            size /= 2;
        }
    }
    failure
}

fn run(seed: u64, steps: usize, transport: Transport) -> Result<(), Failure> {
    let steps = (0..steps as u64).map(|n| Step {
        dice: None,
        // More than one step uses, and as many digits for each.
        numbers: 100_000 + n * 200,
    });
    play(seed, steps.collect(), transport)
}

fn seeds(range: std::ops::Range<u64>, steps: usize, transport: Transport) {
    let count = range.end - range.start;
    let mut summary = Vec::new();
    let mut shortest = None;
    for seed in range {
        let result = std::panic::catch_unwind(|| run(seed, steps, transport));
        let why = match result {
            Ok(Ok(())) => continue,
            Ok(Err(failure)) => {
                let why = failure.why.clone();
                shortest.get_or_insert_with(|| {
                    // A long run can spend several minutes reducing this case.
                    // Give its seed while it is still possible to replay it.
                    let reason: String = why.chars().take(400).collect();
                    eprintln!("Shrinking {transport:?} case {seed}: {reason}");
                    shrink(seed, transport, failure)
                });
                why
            }
            Err(_) => "panicked".into(),
        };
        summary.push(format!("seed {seed} {transport:?}: {why}"));
    }
    assert!(
        summary.is_empty(),
        "{} of {count} seeds failed\n{}\n\nThe first that did not panic, as short as it gets:\n{}",
        summary.len(),
        summary.join("\n"),
        shortest.map_or_else(String::new, |f: Failure| f.trace.join("\n") + "\n" + &f.why)
    );
}

#[test]
fn no_change_is_lost_and_devices_agree_whatever_they_do() {
    seeds(0..4, 120, Transport::Cloud);
}

#[test]
fn the_same_holds_over_the_real_session_and_journal() {
    seeds(0..4, 120, Transport::Journal);
}

#[test]
fn the_same_holds_over_the_pc_hub() {
    seeds(0..4, 120, Transport::Hub);
}

/// Far more, by hand: `SYNC_FUZZ_FROM` and `SYNC_FUZZ_SEEDS` choose which seeds, `SYNC_FUZZ_STEPS`
/// how much happens in each, `SYNC_FUZZ_JOURNAL` the real session, `SYNC_FUZZ_HUB` the PC hub.
/// `cargo test -p local-charts --lib many_devices_at_random -- --ignored`
#[test]
#[ignore]
fn many_devices_at_random() {
    let number = |name: &str, default: u64| {
        let value = std::env::var(name).ok();
        value.and_then(|v| v.parse().ok()).unwrap_or(default)
    };
    let from = number("SYNC_FUZZ_FROM", 0);
    let steps = number("SYNC_FUZZ_STEPS", 200) as usize;
    let transport = if std::env::var_os("SYNC_FUZZ_HUB").is_some() {
        Transport::Hub
    } else if std::env::var_os("SYNC_FUZZ_JOURNAL").is_some() {
        Transport::Journal
    } else {
        Transport::Cloud
    };
    seeds(
        from..from + number("SYNC_FUZZ_SEEDS", 1000),
        steps,
        transport,
    );
}
