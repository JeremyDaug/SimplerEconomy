//! Market visualizer.
//!
//! Loads `data/world` then the firm-tester scenario (pops + firms + owners)
//! and opens an interactive window. Pops are circles, firms are squares.
//! Data refreshes after each completed turn.
//!
//! ```text
//! cargo run --example visualizer
//! ```

mod load;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use simpler_economy::game::actor::Actor;
use simpler_economy::game::actors::Actors;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::firm::Firm;
use simpler_economy::game::good::{GoodTag, TIME};
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::game::market::{OwnershipSubject, SimEvent};
use simpler_economy::game::pop::{market_price, Pop};
use simpler_economy::playstate::PlayState;

use load::load_scenario;

const WORLD_DIR: &str = "world";

/// Series id for the synthetic subsistence wage. No real good has this id.
const SUBSISTENCE_SERIES: usize = usize::MAX;
const SCENARIO_DIR: &str = "firm_tester";

/// How fast the simulation should run.
#[derive(Clone, Copy, PartialEq)]
enum Speed {
    VerySlow,  // 10 s / turn
    Slow,      // 5 s / turn
    Normal,    // 1 s / turn
    Fast,      // 2 turns / s
    VeryFast,  // 5 turns / s
    Blazing,   // as fast as possible
}

impl Speed {
    fn interval(&self) -> Option<Duration> {
        match self {
            Speed::VerySlow => Some(Duration::from_secs(10)),
            Speed::Slow => Some(Duration::from_secs(5)),
            Speed::Normal => Some(Duration::from_secs(1)),
            Speed::Fast => Some(Duration::from_millis(500)),
            Speed::VeryFast => Some(Duration::from_millis(200)),
            Speed::Blazing => None,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Speed::VerySlow => "very slow",
            Speed::Slow => "slow",
            Speed::Normal => "normal",
            Speed::Fast => "fast",
            Speed::VeryFast => "very fast",
            Speed::Blazing => "blazing",
        }
    }
}

/// Distinguishes pops from firms even when their numeric ids overlap.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ActorKey {
    Pop(usize),
    Firm(usize),
}

impl ActorKey {
    fn id(self) -> usize {
        match self {
            ActorKey::Pop(id) | ActorKey::Firm(id) => id,
        }
    }

    fn is_firm(self) -> bool {
        matches!(self, ActorKey::Firm(_))
    }
}

/// Screen position and motion state for one actor.
#[derive(Clone)]
struct Entity {
    pos: egui::Pos2,
    /// Wander angle for pops.
    angle: f64,
    /// Preferred distance from home (firm for owners, personal home otherwise).
    radius: f32,
    /// Current velocity for the lively motion.
    vel: egui::Vec2,
    /// Per-pop random force that changes every few seconds.
    force: egui::Vec2,
    /// Time until the next force change.
    force_timer: f32,
    /// True while the user is dragging this actor.
    dragging: bool,
    /// Which firm this pop owns, if any.
    owns: Option<usize>,
    /// Death pop timer. None while alive.
    dying: Option<f32>,
    /// Firms accept a pulse then stop.
    firm: bool,
}

/// Which popup is open.
#[derive(Clone, Copy, PartialEq)]
enum Popup {
    Actor(usize, bool), // id, is_firm
    OwnerLink(usize, usize), // pop, firm
    Inventory(usize, bool),
    PopDetails(usize),
    FirmDetails(usize),
}

/// One day's market snapshot for a good.
#[derive(Clone)]
struct GoodDay {
    day: u64,
    price: f64,
    supply: f64,
    demand: f64,
    trade: f64,
    /// Supply posted by pops.
    pop_supply: f64,
    /// Supply posted by firms.
    firm_supply: f64,
    /// Demand bid by pops.
    pop_demand: f64,
    /// Demand bid by firms.
    firm_demand: f64,
}

/// One day's market-wide totals, valued at each good's AMV.
#[derive(Clone, Default)]
struct AggDay {
    day: u64,
    pop_offers: f64,
    firm_offers: f64,
    pop_demand: f64,
    firm_demand: f64,
    pop_buys: f64,
    firm_buys: f64,
    pop_sells: f64,
    firm_sells: f64,
    pop_produced: f64,
    firm_produced: f64,
    pop_consumed: f64,
    firm_consumed: f64,
}

/// One day's principal-currency coin, split by holder, with the ledger's flows.
#[derive(Clone, Default)]
struct CoinDay {
    day: u64,
    /// Coin held by pops.
    pops: f64,
    /// Coin held by firms, live or dead.
    firms: f64,
    /// Coin made today by production.
    minted: f64,
    /// Coin removed today: destroyed, decayed, pruned or paid out of the market.
    removed: f64,
}

/// How the goods table is sorted.
#[derive(Clone, Copy, PartialEq)]
enum SortCol {
    Name,
    Price,
    Supply,
    Demand,
    Trade,
}

/// What a click on a comparative chart meant.
enum ChartAction {
    Select(usize),
    Hide(usize),
}

const HISTORY_DAYS: usize = 50;

/// One day's snapshot for a pop.
#[derive(Clone)]
struct PopDay {
    day: u64,
    income: f64,
    expenses: f64,
    savings: f64,
    size: f64,
    growth: f64,
    migration: f64,
    subsistence_pct: f64,
    subsistence_income: f64,
    craft_pct: f64,
    labor_pct: f64,
    sol: f64,
    basic: f64,
    common: f64,
    luxury: f64,
}

/// One day's snapshot for a firm.
#[derive(Clone)]
struct FirmDay {
    day: u64,
    income: f64,
    expenses: f64,
    savings: f64,
    reserve_rate: f64,
    profits: f64,
}

/// A founding or death. Ids can be reused, so this is a separate log.
#[derive(Clone)]
struct LifeEvent {
    day: u64,
    id: usize,
    kind: &'static str, // "founded" or "died"
    actor: &'static str, // "pop" or "firm"
}

/// A visual action playing out.
struct Anim {
    kind: AnimKind,
    life: f32,
}

enum AnimKind {
    Tug { a: ActorKey, b: ActorKey, money: bool },
    Birth { parent: ActorKey, child: ActorKey },
}

struct Visualizer {
    state: PlayState,
    entities: HashMap<ActorKey, Entity>,
    playing: bool,
    speed: Speed,
    last_tick: Instant,
    popups: Vec<Popup>,
    /// Actor currently being dragged, if any.
    drag_key: Option<ActorKey>,
    drag_offset: egui::Vec2,
    /// Previous world position during a drag, for throw velocity.
    drag_prev: Option<egui::Pos2>,
    /// Smoothed velocity from the drag so a flick still throws.
    drag_vel: egui::Vec2,
    /// Camera offset so we can pan the view.
    camera: egui::Vec2,
    /// True while the user is panning the background.
    panning: bool,
    pan_start: egui::Pos2,
    pan_camera_start: egui::Vec2,
    /// Soft screen current so pops don't clump forever.
    current: egui::Vec2,
    /// Time until the current shifts.
    current_timer: f32,
    /// View zoom. 1.0 is default. Scroll wheel changes it.
    zoom: f32,
    /// Last 50 days of price/supply/demand/trade per good.
    history: HashMap<usize, VecDeque<GoodDay>>,
    /// Last 50 days per pop.
    pop_history: HashMap<usize, VecDeque<PopDay>>,
    /// Last 50 days per firm.
    firm_history: HashMap<usize, VecDeque<FirmDay>>,
    /// Last 50 days of market-wide AMV totals.
    agg_history: VecDeque<AggDay>,
    /// Last 50 days of principal-currency coin by holder and the ledger's flows.
    coin_history: VecDeque<CoinDay>,
    /// Chart titles the user has collapsed.
    collapsed: HashSet<String>,
    /// Founding and death log. Separate because ids are recycled.
    life_events: Vec<LifeEvent>,
    /// Pop ids seen last turn, for founding/death detection.
    prev_pops: HashSet<usize>,
    /// Firm ids seen last turn.
    prev_firms: HashSet<usize>,
    /// Goods hidden from the history table.
    hidden_goods: HashSet<usize>,
    /// Search filter for the goods table.
    goods_search: String,
    /// Whether the goods history window is open.
    show_goods: bool,
    /// Whether the actor records window is open.
    show_actors: bool,
    /// Actor window rendered in its own OS window.
    actors_detached: bool,
    /// 0 = pops, 1 = firms.
    actor_tab: usize,
    /// Hide dead actors in the tables.
    hide_dead: bool,
    /// Selected actor for the detail charts. (id, is_firm)
    selected_actor: Option<(usize, bool)>,
    /// Pops hidden from charts and table.
    hidden_pops: HashSet<usize>,
    /// Firms hidden from charts and table.
    hidden_firms: HashSet<usize>,
    /// Actor table sort column index.
    actor_sort: usize,
    actor_sort_asc: bool,
    /// Good selected for the individual graphs.
    selected_good: Option<usize>,
    /// Goods window rendered in its own OS window.
    goods_detached: bool,
    /// Section titles floated into their own windows.
    floated: HashSet<String>,
    /// Table sort column.
    sort_col: SortCol,
    /// True = ascending.
    sort_asc: bool,
    /// Scale for chart size. Charts in a row share it.
    chart_scale: f32,
    /// Height of the goods table.
    table_height: f32,
    /// Tag names currently hidden from charts and table.
    tag_hide: HashSet<String>,
    /// Pull pulse: origin and remaining strength.
    pulse: Option<(egui::Pos2, f32)>,
    /// World position at the center of the current view.
    view_center: egui::Pos2,
    /// Action stepping instead of turn stepping.
    action_mode: bool,
    /// Animations still playing.
    anims: Vec<Anim>,
    /// Grouped events waiting in action mode. (turn, event)
    action_queue: Vec<(u64, SimEvent)>,
    /// Actions already played, newest last. Kept for about 10 turns.
    action_done: Vec<(u64, SimEvent)>,
}

impl Visualizer {
    fn new() -> Self {
        let state = stand_up(SCENARIO_DIR);
        let mut entities = HashMap::new();

        // Place firms in a loose grid first.
        let mut firm_ids: Vec<usize> = state.actors.firms.keys().copied().collect();
        firm_ids.sort_unstable();
        for (i, &id) in firm_ids.iter().enumerate() {
            let col = (i % 5) as f32;
            let row = (i / 5) as f32;
            entities.insert(
                ActorKey::Firm(id),
                Entity {
                    pos: egui::pos2(220.0 + col * 140.0, 160.0 + row * 120.0),
                    angle: 0.0,
                    radius: 0.0,
                    vel: egui::Vec2::ZERO,
                    force: egui::Vec2::ZERO,
                    force_timer: 0.0,
                    dragging: false,
                    owns: None,
                    dying: None,
                    firm: true,
                },
            );
        }

        // Place pops. Owners stay near their firm; others get a personal home.
        let mut pop_ids: Vec<usize> = state.actors.pops.keys().copied().collect();
        pop_ids.sort_unstable();
        for (i, &id) in pop_ids.iter().enumerate() {
            let owns = firm_ids.iter().find(|&&fid| {
                state.market.ownership_of(OwnershipSubject::Firm(fid), Actor::Pop(id)) > 0.0
            }).copied();

            let (home, radius) = if let Some(fid) = owns {
                (entities[&ActorKey::Firm(fid)].pos, 36.0)
            } else {
                let col = (i % 7) as f32;
                let row = (i / 7) as f32;
                (egui::pos2(100.0 + col * 80.0, 400.0 + row * 70.0), 28.0 + (i % 4) as f32 * 6.0)
            };

            entities.insert(
                ActorKey::Pop(id),
                Entity {
                    pos: home + egui::vec2(radius * 0.6, 0.0),
                    angle: (i as f64) * 0.9,
                    radius,
                    vel: egui::vec2((i as f32 * 0.3).sin() * 8.0, (i as f32 * 0.5).cos() * 8.0),
                    force: egui::vec2((i as f32 * 1.7).sin() * 12.0, (i as f32 * 2.1).cos() * 12.0),
                    force_timer: (i as f32 * 0.4) % 3.0,
                    dragging: false,
                    owns,
                    dying: None,
                    firm: false,
                },
            );
        }

        let mut vis = Self {
            state,
            entities,
            playing: false,
            speed: Speed::Normal,
            last_tick: Instant::now(),
            popups: Vec::new(),
            drag_key: None,
            drag_offset: egui::Vec2::ZERO,
            drag_prev: None,
            drag_vel: egui::Vec2::ZERO,
            camera: egui::Vec2::ZERO,
            panning: false,
            pan_start: egui::Pos2::ZERO,
            pan_camera_start: egui::Vec2::ZERO,
            current: egui::vec2(8.0, 4.0),
            current_timer: 4.0,
            zoom: 1.0,
            history: HashMap::new(),
            pop_history: HashMap::new(),
            firm_history: HashMap::new(),
            agg_history: VecDeque::new(),
            coin_history: VecDeque::new(),
            collapsed: HashSet::new(),
            life_events: Vec::new(),
            prev_pops: HashSet::new(),
            prev_firms: HashSet::new(),
            hidden_goods: HashSet::new(),
            goods_search: String::new(),
            show_goods: false,
            show_actors: false,
            actors_detached: false,
            actor_tab: 0,
            actor_sort: 0,
            actor_sort_asc: true,
            hide_dead: false,
            selected_actor: None,
            hidden_pops: HashSet::new(),
            hidden_firms: HashSet::new(),
            selected_good: None,
            goods_detached: false,
            floated: HashSet::new(),
            sort_col: SortCol::Name,
            sort_asc: true,
            chart_scale: 1.0,
            table_height: 360.0,
            tag_hide: HashSet::new(),
            pulse: None,
            view_center: egui::pos2(400.0, 300.0),
            action_mode: false,
            anims: Vec::new(),
            action_queue: Vec::new(),
            action_done: Vec::new(),
        };
        vis.seed_life_sets();
        vis
    }

    /// # Seed Life Sets
    ///
    /// Takes the pops and live firms at load as the previous turn's actors.
    ///
    /// Turn 1 is the first turn recorded, so without this every starting
    /// actor would log as founded on it.
    fn seed_life_sets(&mut self) {
        self.prev_pops = self.state.actors.pops.keys().copied().collect();
        self.prev_firms = self.live_firm_ids();
    }

    /// # Live Firm Ids
    ///
    /// Ids of the firms that are not flagged dead.
    ///
    /// A dead firm stays in `actors.firms`, so presence alone is not life.
    fn live_firm_ids(&self) -> HashSet<usize> {
        self.state.actors.firms.iter()
            .filter(|(_, f)| !f.dead)
            .map(|(id, _)| *id)
            .collect()
    }

    /// # Reset
    ///
    /// Reloads the scenario at turn 0.
    ///
    /// The simulation, the actors on screen, every history and every popup
    /// start over. Window layout, speed, chart sizes, sort order and the
    /// goods and tags the user hid carry over.
    fn reset(&mut self) {
        let mut fresh = Visualizer::new();
        fresh.speed = self.speed;
        fresh.collapsed = std::mem::take(&mut self.collapsed);
        fresh.hidden_goods = std::mem::take(&mut self.hidden_goods);
        fresh.goods_search = std::mem::take(&mut self.goods_search);
        fresh.show_goods = self.show_goods;
        fresh.show_actors = self.show_actors;
        fresh.actors_detached = self.actors_detached;
        fresh.goods_detached = self.goods_detached;
        fresh.actor_tab = self.actor_tab;
        fresh.actor_sort = self.actor_sort;
        fresh.actor_sort_asc = self.actor_sort_asc;
        fresh.hide_dead = self.hide_dead;
        fresh.floated = std::mem::take(&mut self.floated);
        fresh.sort_col = self.sort_col;
        fresh.sort_asc = self.sort_asc;
        fresh.chart_scale = self.chart_scale;
        fresh.table_height = self.table_height;
        fresh.tag_hide = std::mem::take(&mut self.tag_hide);
        fresh.action_mode = self.action_mode;
        fresh.zoom = self.zoom;
        *self = fresh;
    }

    fn advance(&mut self) {
        self.state.advance_turn();
        let events = std::mem::take(&mut *self.state.market.events.lock().unwrap());
        self.refresh_ownership();
        self.record_history();
        self.record_actors(&events);
        self.consume_events(events);
    }

    /// # Consume Events
    ///
    /// Plays the turn's events on screen and queues action-step steps.
    ///
    /// Trades merge by buyer, seller and good, summing their money, so a
    /// pair that trades several goods keeps one step per good. Buyer and
    /// seller are keyed with their firm flags because pop and firm ids overlap.
    fn consume_events(&mut self, events: Vec<SimEvent>) {
        let mut grouped: Vec<SimEvent> = Vec::new();
        let mut trade_at: HashMap<(usize, bool, usize, bool, usize), usize> = HashMap::new();
        for ev in events {
            if let SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, good, money } = &ev {
                let key = (*buyer, *buyer_firm, *seller, *seller_firm, *good);
                if let Some(&at) = trade_at.get(&key) {
                    if let SimEvent::Trade { money: total, .. } = &mut grouped[at] {
                        *total += *money;
                    }
                    continue;
                }
                trade_at.insert(key, grouped.len());
            }
            grouped.push(ev);
        }
        let day = self.state.turn;
        for ev in &grouped {
            match ev {
                SimEvent::Split { parent, child } => {
                    if self.state.actors.pops.contains_key(child) {
                        self.spawn_from(ActorKey::Pop(*parent), ActorKey::Pop(*child), false);
                    }
                }
                SimEvent::FoundFirm { pop, firm } => {
                    if self.state.actors.firms.contains_key(firm) {
                        self.spawn_from(ActorKey::Pop(*pop), ActorKey::Firm(*firm), true);
                    }
                }
                SimEvent::DiePop { id } => self.mark_dying(ActorKey::Pop(*id)),
                SimEvent::DieFirm { id } => self.mark_dying(ActorKey::Firm(*id)),
                _ => {}
            }
            if matches!(ev, SimEvent::Split { .. } | SimEvent::FoundFirm { .. } | SimEvent::DiePop { .. } | SimEvent::DieFirm { .. }) {
                self.action_done.push((day, ev.clone()));
            }
        }
        if self.action_mode {
            self.action_queue.extend(grouped.into_iter().filter(|e| matches!(e, SimEvent::Trade { .. } | SimEvent::Migration { .. } | SimEvent::Dividend { .. })).map(|e| (day, e)));
        }
        self.trim_done();
        // firms that flipped dead
        let dead_firms: Vec<usize> = self.state.actors.firms.iter().filter(|(_, f)| f.dead).map(|(id, _)| *id).collect();
        for id in dead_firms {
            self.mark_dying(ActorKey::Firm(id));
        }
        self.sync_entities();
    }

    fn sync_entities(&mut self) {
        let pop_ids: Vec<usize> = self.state.actors.pops.keys().copied().collect();
        for id in pop_ids {
            let key = ActorKey::Pop(id);
            if !self.entities.contains_key(&key) {
                self.spawn_from(ActorKey::Pop(id), key, false);
            }
        }
        let firm_ids: Vec<usize> = self.state.actors.firms.iter()
            .filter(|(_, f)| !f.dead)
            .map(|(id, _)| *id)
            .collect();
        for id in firm_ids {
            let key = ActorKey::Firm(id);
            if !self.entities.contains_key(&key) {
                // Appear beside the owner pop. Without one, the spawn point is the view default.
                let parent = self.owner_pop_of(id).unwrap_or(usize::MAX);
                self.spawn_from(ActorKey::Pop(parent), key, true);
            }
        }
        self.entities.retain(|key, ent| {
            if ent.dying.is_some() { return true; }
            match key {
                ActorKey::Pop(id) => self.state.actors.pops.contains_key(id),
                ActorKey::Firm(id) => self.state.actors.firms.get(id).is_some_and(|f| !f.dead),
            }
        });
    }

    /// # Owner Pop Of
    ///
    /// The first pop, by id, that holds shares of firm `firm`.
    fn owner_pop_of(&self, firm: usize) -> Option<usize> {
        let mut ids: Vec<usize> = self.state.actors.pops.keys().copied().collect();
        ids.sort_unstable();
        ids.into_iter().find(|&id| {
            self.state.market.ownership_of(OwnershipSubject::Firm(firm), Actor::Pop(id)) > 0.0
        })
    }

    fn spawn_from(&mut self, parent: ActorKey, child: ActorKey, firm: bool) {
        let origin = self.entities.get(&parent).map(|e| e.pos).unwrap_or(egui::pos2(400.0, 300.0));
        self.entities.entry(child).or_insert(Entity {
            pos: origin,
            angle: 0.0,
            radius: if firm { 0.0 } else { 30.0 },
            vel: egui::vec2(60.0, 0.0),
            force: egui::Vec2::ZERO,
            force_timer: 2.0,
            dragging: false,
            owns: None,
            dying: None,
            firm,
        });
        self.seed_actor(child);
        if let Some(p) = self.entities.get_mut(&parent) {
            p.vel += egui::vec2(-40.0, 0.0);
        }
        self.anims.push(Anim { kind: AnimKind::Birth { parent, child }, life: 1.4 });
    }

    fn seed_actor(&mut self, key: ActorKey) {
        let day = self.state.turn;
        match key {
            ActorKey::Pop(id) => {
                if self.pop_history.contains_key(&id) { return; }
                let Some(pop) = self.state.actors.pops.get(&id) else { return; };
                self.pop_history.entry(id).or_default().push_back(PopDay {
                    day,
                    income: 0.0,
                    expenses: 0.0,
                    savings: savings_value(&self.state, pop),
                    size: pop.demographics.household.count,
                    growth: 0.0,
                    migration: 0.0,
                    subsistence_pct: pop.subsistence_rate,
                    subsistence_income: 0.0,
                    craft_pct: 0.0,
                    labor_pct: 0.0,
                    sol: 0.0,
                    basic: 0.0,
                    common: 0.0,
                    luxury: 0.0,
                });
            }
            ActorKey::Firm(id) => {
                if self.firm_history.contains_key(&id) { return; }
                let Some(firm) = self.state.actors.firms.get(&id) else { return; };
                self.firm_history.entry(id).or_default().push_back(FirmDay {
                    day,
                    income: 0.0,
                    expenses: 0.0,
                    savings: firm_wealth(&self.state, firm),
                    reserve_rate: firm.last_reserve_rate,
                    profits: 0.0,
                });
            }
        }
    }

    fn mark_dying(&mut self, key: ActorKey) {
        if let Some(ent) = self.entities.get_mut(&key) {
            if ent.dying.is_none() {
                ent.dying = Some(1.2);
            }
        }
    }

    fn play_action(&mut self) {
        if self.action_queue.is_empty() {
            self.advance();
        }
        self.step_action();
    }

    fn trim_done(&mut self) {
        let cutoff = self.state.turn.saturating_sub(10);
        self.action_done.retain(|(day, _)| *day >= cutoff);
    }

    fn step_action(&mut self) {
        if let Some((day, ev)) = self.action_queue.first().cloned() {
            self.action_queue.remove(0);
            match &ev {
                SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, .. } => {
                    let a = if *buyer_firm { ActorKey::Firm(*buyer) } else { ActorKey::Pop(*buyer) };
                    let b = if *seller_firm { ActorKey::Firm(*seller) } else { ActorKey::Pop(*seller) };
                    self.tug(a, b, true);
                }
                SimEvent::Dividend { firm, pop, .. } => self.tug(ActorKey::Firm(*firm), ActorKey::Pop(*pop), true),
                SimEvent::Migration { from, to, .. } => self.tug(ActorKey::Pop(*from), ActorKey::Pop(*to), false),
                _ => {}
            }
            self.action_done.push((day, ev));
            self.trim_done();
        }
    }

    fn tug(&mut self, a: ActorKey, b: ActorKey, money: bool) {
        let pa = self.entities.get(&a).map(|e| e.pos);
        let pb = self.entities.get(&b).map(|e| e.pos);
        let (Some(pa), Some(pb)) = (pa, pb) else {
            // still nudge whichever side we have
            if let Some(ea) = self.entities.get_mut(&a) {
                ea.vel += egui::vec2(12.0, 0.0);
            }
            if let Some(eb) = self.entities.get_mut(&b) {
                eb.vel += egui::vec2(-12.0, 0.0);
            }
            return;
        };
        let toward = pb - pa;
        let len = toward.length().max(1.0);
        let dir = toward / len;
        let scale = (len / 180.0).clamp(0.6, 2.4);
        let step = 22.0 * scale;
        let bias = egui::vec2(14.0 * scale.min(1.4), 0.0);
        // buyer (a) steps toward seller and a bit right
        if let Some(ea) = self.entities.get_mut(&a) {
            let kick = dir * step + bias;
            if ea.firm { ea.pos += kick; } else { ea.vel += kick * 3.0; }
        }
        // seller (b) steps toward buyer and a bit left
        if let Some(eb) = self.entities.get_mut(&b) {
            let kick = -dir * step - bias;
            if eb.firm { eb.pos += kick; } else { eb.vel += kick * 3.0; }
        }
        self.anims.push(Anim { kind: AnimKind::Tug { a, b, money }, life: 1.2 });
    }

    /// # Record Actors
    ///
    /// Logs foundings and deaths, then adds one day to each pop and firm record.
    ///
    /// A pop or firm that is new this turn starts a fresh history, since its
    /// id may be one an earlier actor held. One that left is logged as died
    /// once. A `DiePop` event for an id that is also present means the id was
    /// reused the same turn, so both the death and the founding are logged.
    /// A firm counts as present while it is not flagged dead. Growth comes from
    /// `records.growth_households` and migration from the turn's
    /// `Migration` events, so splits and merges do not show up as either.
    fn record_actors(&mut self, events: &[SimEvent]) {
        let day = self.state.turn;
        let pop_ids: HashSet<usize> = self.state.actors.pops.keys().copied().collect();
        let firm_ids = self.live_firm_ids();
        let reborn_pops: HashSet<usize> = events.iter().filter_map(|e| match e {
            SimEvent::DiePop { id } if pop_ids.contains(id) && self.prev_pops.contains(id) => Some(*id),
            _ => None,
        }).collect();
        let reborn_firms: HashSet<usize> = events.iter().filter_map(|e| match e {
            SimEvent::DieFirm { id } if firm_ids.contains(id) && self.prev_firms.contains(id) => Some(*id),
            _ => None,
        }).collect();
        let mut gone_pops: Vec<usize> = self.prev_pops.difference(&pop_ids).chain(reborn_pops.iter()).copied().collect();
        let mut new_pops: Vec<usize> = pop_ids.difference(&self.prev_pops).chain(reborn_pops.iter()).copied().collect();
        let mut gone_firms: Vec<usize> = self.prev_firms.difference(&firm_ids).chain(reborn_firms.iter()).copied().collect();
        let mut new_firms: Vec<usize> = firm_ids.difference(&self.prev_firms).chain(reborn_firms.iter()).copied().collect();
        for list in [&mut gone_pops, &mut new_pops, &mut gone_firms, &mut new_firms] {
            list.sort_unstable();
        }
        for id in gone_pops {
            self.life_events.push(LifeEvent { day, id, kind: "died", actor: "pop" });
        }
        for id in gone_firms {
            self.life_events.push(LifeEvent { day, id, kind: "died", actor: "firm" });
        }
        for id in new_pops {
            self.life_events.push(LifeEvent { day, id, kind: "founded", actor: "pop" });
            self.pop_history.remove(&id);
        }
        for id in new_firms {
            self.life_events.push(LifeEvent { day, id, kind: "founded", actor: "firm" });
            self.firm_history.remove(&id);
        }
        self.prev_pops = pop_ids;
        self.prev_firms = firm_ids;

        // Net households each pop took in or sent out through migration
        let mut moved: HashMap<usize, f64> = HashMap::new();
        for ev in events {
            if let SimEvent::Migration { from, to, households } = ev {
                *moved.entry(*from).or_default() -= *households;
                *moved.entry(*to).or_default() += *households;
            }
        }

        let mut sub_value = 0.0;
        let mut sub_hours = 0.0;
        for (&id, pop) in &self.state.actors.pops {
            let size = pop.demographics.household.count;
            let growth = pop.records.growth_households;
            let migration = moved.get(&id).copied().unwrap_or(0.0);
            let mut income = pop.records.owner_pay;
            let mut expenses = 0.0;
            let mut sub_income = 0.0;
            for (&good, &units) in &pop.last_consumed {
                if good == TIME { continue; }
                expenses += units * market_price(Some(&self.state.market), good);
            }
            for (&good, &units) in &pop.last_spent {
                if good == TIME { continue; }
                expenses += units * market_price(Some(&self.state.market), good);
            }
            for (&good, &units) in &pop.last_subsisted {
                if good == TIME { continue; }
                let price = market_price(Some(&self.state.market), good);
                sub_income += units * price;
            }
            for (&good, row) in &pop.property {
                if good == TIME { continue; }
                income += row.sold * market_price(Some(&self.state.market), good);
            }
            let hours = pop.subsistence_rate * 16.0 * size.max(0.0);
            sub_value += sub_income;
            sub_hours += hours;
            let mut craft = 0.0;
            let mut labor = 0.0;
            for line in &pop.job.lines {
                if let Some(proc) = self.state.factuals.processes.get(&line.process) {
                    if proc.is_labor() {
                        labor += line.completed;
                    } else if proc.is_craft() {
                        craft += line.completed;
                    }
                }
            }
            let work = craft + labor;
            let rest = (1.0 - pop.subsistence_rate).max(0.0);
            let craft_pct = if work > 0.0 { rest * craft / work } else { 0.0 };
            let labor_pct = if work > 0.0 { rest * labor / work } else { 0.0 };
            let (basic, common, luxury) = tier_fills(pop);
            let rec = PopDay {
                day,
                income,
                expenses,
                savings: savings_value(&self.state, pop),
                size,
                growth,
                migration,
                subsistence_pct: pop.subsistence_rate,
                subsistence_income: sub_income,
                craft_pct,
                labor_pct,
                sol: basic + common + luxury,
                basic,
                common,
                luxury,
            };
            let hist = self.pop_history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS {
                hist.pop_front();
            }
        }
        // Synthetic subsistence wage: value produced per hour of subsistence
        let sub_wage = if sub_hours > 0.0 { sub_value / sub_hours } else { 0.0 };
        let sub_id = SUBSISTENCE_SERIES;
        let sub_rec = GoodDay {
            day,
            price: sub_wage,
            supply: sub_hours,
            demand: 0.0,
            trade: sub_value,
            pop_supply: sub_hours,
            firm_supply: 0.0,
            pop_demand: 0.0,
            firm_demand: 0.0,
        };
        let hist = self.history.entry(sub_id).or_default();
        hist.push_back(sub_rec);
        while hist.len() > HISTORY_DAYS {
            hist.pop_front();
        }
        for (&id, firm) in &self.state.actors.firms {
            let income = firm.budget.sold_value;
            let expenses = firm.budget.input_cost + firm.budget.wage + firm.budget.rot_cost + firm.budget.depreciation;
            let rec = FirmDay {
                day,
                income,
                expenses,
                savings: firm_wealth(&self.state, firm),
                reserve_rate: firm.last_reserve_rate,
                profits: income - expenses,
            };
            let hist = self.firm_history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS {
                hist.pop_front();
            }
        }
    }

    fn record_history(&mut self) {
        let day = self.state.turn;
        // Skip day 0. The initial state spikes and distorts the charts.
        if day == 0 {
            return;
        }
        let mut ids: Vec<usize> = self.state.market.goods.keys().copied().collect();
        for id in self.state.market.amv.keys() {
            if !ids.contains(id) {
                ids.push(*id);
            }
        }
        ids.sort_unstable();
        for id in ids {
            let row = self.state.market.goods.get(&id);
            let rec = GoodDay {
                day,
                price: self.state.market.price(id),
                supply: row.map(|r| r.offered).unwrap_or(0.0),
                demand: row.map(|r| r.sought).unwrap_or(0.0),
                trade: row.map(|r| r.volume).unwrap_or(0.0),
                pop_supply: row.map(|r| r.pop_offered).unwrap_or(0.0),
                firm_supply: row.map(|r| r.firm_offered).unwrap_or(0.0),
                pop_demand: row.map(|r| r.pop_sought).unwrap_or(0.0),
                firm_demand: row.map(|r| r.firm_sought).unwrap_or(0.0),
            };
            let hist = self.history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS {
                hist.pop_front();
            }
        }
        let mut agg = AggDay { day, ..AggDay::default() };
        for (id, row) in &self.state.market.goods {
            let amv = self.state.market.amv.get(id).copied().unwrap_or(1.0).abs();
            agg.pop_offers += row.pop_offered * amv;
            agg.firm_offers += row.firm_offered * amv;
            agg.pop_demand += row.pop_sought * amv;
            agg.firm_demand += row.firm_sought * amv;
            agg.pop_buys += row.pop_bought * amv;
            agg.firm_buys += row.firm_bought * amv;
            agg.pop_sells += row.pop_sold * amv;
            agg.firm_sells += row.firm_sold * amv;
            agg.pop_produced += row.pop_production * amv;
            agg.firm_produced += row.firm_production * amv;
            agg.pop_consumed += (row.pop_consumption + row.pop_decayed) * amv;
            agg.firm_consumed += (row.firm_consumption + row.firm_decayed) * amv;
        }
        self.agg_history.push_back(agg);
        while self.agg_history.len() > HISTORY_DAYS {
            self.agg_history.pop_front();
        }
        self.record_coin(day);
    }

    /// # Record Coin
    ///
    /// Adds the principal currency's holdings by pops and firms for `day`,
    /// with that day's minted and removed coin from the ledger.
    ///
    /// A market with no principal records nothing. Removed coin is the
    /// ledger's destroyed, decayed, pruned and border-out sinks.
    fn record_coin(&mut self, day: u64) {
        let Some(currency) = self.state.market.principal() else {
            return;
        };
        let pops: f64 = self.state.actors.pops.values().map(|p| p.holding(currency)).sum();
        let firms: f64 = self.state.actors.firms.values().map(|f| f.holding(currency)).sum();
        let flows = self.state.ledger.days.last()
            .filter(|d| d.turn == day)
            .and_then(|d| d.coins.get(&currency));
        let (minted, removed) = flows
            .map(|f| (f.minted, f.destroyed + f.decayed + f.pruned + f.border_out))
            .unwrap_or((0.0, 0.0));
        self.coin_history.push_back(CoinDay { day, pops, firms, minted, removed });
        while self.coin_history.len() > HISTORY_DAYS {
            self.coin_history.pop_front();
        }
    }

    fn chart_open(&mut self, ui: &mut egui::Ui, title: &str) -> bool {
        let open = !self.collapsed.contains(title);
        ui.horizontal(|ui| {
            if ui.small_button(if open { "−" } else { "+" }).clicked() {
                if open { self.collapsed.insert(title.to_string()); }
                else { self.collapsed.remove(title); }
            }
            ui.label(title);
        });
        open
    }

    fn section_open(&mut self, ui: &mut egui::Ui, title: &str) -> bool {
        let open = !self.collapsed.contains(title);
        let floated = self.floated.contains(title);
        ui.horizontal(|ui| {
            if ui.small_button(if open { "−" } else { "+" }).clicked() {
                if open { self.collapsed.insert(title.to_string()); }
                else { self.collapsed.remove(title); }
            }
            if ui.small_button(if floated { "dock" } else { "pop" }).clicked() {
                if floated { self.floated.remove(title); }
                else { self.floated.insert(title.to_string()); }
            }
            ui.strong(title);
        });
        open && !floated
    }

    fn refresh_ownership(&mut self) {
        let firm_ids: Vec<usize> = self.state.actors.firms.keys().copied().collect();
        for (key, ent) in self.entities.iter_mut() {
            if let ActorKey::Pop(id) = *key {
                ent.owns = firm_ids.iter().find(|&&fid| {
                    self.state.market.ownership_of(OwnershipSubject::Firm(fid), Actor::Pop(id)) > 0.0
                }).copied();
            }
        }
    }

    fn popup_open_for(&self, key: ActorKey) -> bool {
        let id = key.id();
        let is_firm = key.is_firm();
        self.popups.iter().any(|p| match p {
            Popup::Actor(pid, firm) => *pid == id && *firm == is_firm,
            Popup::Inventory(pid, firm) => *pid == id && *firm == is_firm,
            Popup::PopDetails(pid) => !is_firm && *pid == id,
            Popup::FirmDetails(pid) => is_firm && *pid == id,
            Popup::OwnerLink(pop, firm) => (!is_firm && *pop == id) || (is_firm && *firm == id),
        })
    }

    fn close_top_popup(&mut self) {
        self.popups.pop();
    }

    fn tag_hidden(&self, id: usize) -> bool {
        let Some(good) = self.state.factuals.goods.get(&id) else { return false; };
        good.tags.iter().any(|t| self.tag_hide.contains(&tag_name(t)))
    }

    fn handle_chart(&mut self, action: Option<ChartAction>) {
        match action {
            Some(ChartAction::Select(id)) => self.selected_good = Some(id),
            Some(ChartAction::Hide(id)) => {
                self.hidden_goods.insert(id);
                if self.selected_good == Some(id) {
                    self.selected_good = None;
                }
            }
            None => {}
        }
    }

    fn hide_actor(&mut self, action: Option<ChartAction>) {
        match action {
            Some(ChartAction::Hide(id)) => {
                if self.actor_tab == 0 {
                    self.hidden_pops.insert(id);
                } else {
                    self.hidden_firms.insert(id);
                }
            }
            Some(ChartAction::Select(id)) => {
                self.selected_actor = Some((id, self.actor_tab == 1));
            }
            None => {}
        }
    }

    fn show_action_book(&mut self, ctx: &egui::Context) {
        let follow = self.playing;
        let current_turn = self.state.turn;
        let pending = self.action_queue.len();
        egui::Window::new("Action Book")
            .default_width(420.0)
            .default_height(520.0)
            .show(ctx, |ui| {
                ui.label(format!("Turn {}   {} done   {} queued", current_turn, self.action_done.len(), pending));
                ui.separator();
                egui::ScrollArea::vertical().id_salt("action_book").show(ui, |ui| {
                    let mut last_day = None;
                    for (day, ev) in &self.action_done {
                        if last_day != Some(*day) {
                            ui.strong(format!("Day {}", day));
                            last_day = Some(*day);
                        }
                        ui.label(event_label(&self.state, ev));
                    }
                    if !self.action_queue.is_empty() {
                        ui.separator();
                        ui.strong("Up next");
                        let mut shown_day = None;
                        for (i, (day, ev)) in self.action_queue.iter().enumerate() {
                            if shown_day != Some(*day) {
                                ui.label(format!("Day {}", day));
                                shown_day = Some(*day);
                            }
                            let active = i == 0;
                            let mark = if active { "> " } else { "  " };
                            let label = ui.label(format!("{}{}", mark, event_label(&self.state, ev)));
                            if active && follow {
                                label.scroll_to_me(Some(egui::Align::Center));
                            }
                        }
                    }
                });
            });
    }

    fn show_actors_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_actors;
        egui::Window::new("Actor Records")
            .open(&mut open)
            .default_width(1100.0)
            .default_height(700.0)
            .show(ctx, |ui| {
                self.actors_body(ui, true);
            });
        self.show_actors = open;
    }

    fn actors_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        ui.horizontal(|ui| {
            if ui.selectable_label(self.actor_tab == 0, "Pops").clicked() {
                self.actor_tab = 0;
            }
            if ui.selectable_label(self.actor_tab == 1, "Firms").clicked() {
                self.actor_tab = 1;
            }
            if allow_popout && ui.button("Pop out").on_hover_text("Move this window into its own OS window.").clicked() {
                self.actors_detached = true;
                self.show_actors = false;
            }
            if ui.selectable_label(self.hide_dead, "Hide dead").on_hover_text("Leave dead pops and firms out of the tables and charts.").clicked() {
                self.hide_dead = !self.hide_dead;
            }
            if ui.button("Show all").on_hover_text("Bring back every pop and firm hidden by a right-click.").clicked() {
                self.hidden_pops.clear();
                self.hidden_firms.clear();
            }
        });
        ui.separator();
        if let Some((id, is_firm)) = self.selected_actor {
            if is_firm {
                if let Some(hist) = self.firm_history.get(&id) {
                    ui.strong(format!("Firm {} detail", id));
                    let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
                    ui.horizontal(|ui| {
                        draw_series(ui, "Wealth (goods at market price)", size, hist, |d| d.savings, |d| d.day, egui::Color32::from_rgb(80, 160, 255));
                        draw_series(ui, "Reserve", size, hist, |d| d.reserve_rate, |d| d.day, egui::Color32::from_rgb(220, 180, 60));
                    });
                    draw_firm_budget(ui, hist, egui::vec2(620.0 * self.chart_scale, 180.0 * self.chart_scale));
                    ui.separator();
                }
            } else if let Some(hist) = self.pop_history.get(&id) {
                ui.strong(format!("Pop {} detail", id));
                let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
                ui.horizontal(|ui| {
                    draw_series(ui, "Size", size, hist, |d| d.size, |d| d.day, egui::Color32::from_rgb(80, 160, 255));
                    draw_series(ui, "Migration", size, hist, |d| d.migration, |d| d.day, egui::Color32::from_rgb(180, 100, 220));
                });
                ui.horizontal(|ui| {
                    draw_time_stack(ui, hist, size);
                    draw_sol_stack(ui, hist, size);
                    draw_pop_budget(ui, hist, size);
                });
                ui.separator();
            }
        }
        let size = egui::vec2(300.0 * self.chart_scale, 150.0 * self.chart_scale);
        if self.actor_tab == 0 {
            ui.horizontal(|ui| {
                self.hide_actor(draw_actor_chart(ui, "Income", size, &self.pop_history, &self.state, self.hide_dead, &self.hidden_pops, |d| d.income));
                self.hide_actor(draw_actor_chart(ui, "Expenses", size, &self.pop_history, &self.state, self.hide_dead, &self.hidden_pops, |d| d.expenses));
                self.hide_actor(draw_actor_chart(ui, "Savings", size, &self.pop_history, &self.state, self.hide_dead, &self.hidden_pops, |d| d.savings));
            });
            ui.horizontal(|ui| {
                self.hide_actor(draw_actor_chart(ui, "SOL", size, &self.pop_history, &self.state, self.hide_dead, &self.hidden_pops, |d| d.sol));
                self.hide_actor(draw_actor_chart(ui, "Size", size, &self.pop_history, &self.state, self.hide_dead, &self.hidden_pops, |d| d.size));
                self.hide_actor(draw_actor_chart(ui, "Growth", size, &self.pop_history, &self.state, self.hide_dead, &self.hidden_pops, |d| d.growth));
            });
            self.pop_table(ui);
        } else {
            ui.horizontal(|ui| {
                self.hide_actor(draw_firm_chart(ui, "Income", size, &self.firm_history, &self.state, self.hide_dead, &self.hidden_firms, |d| d.income));
                self.hide_actor(draw_firm_chart(ui, "Expenses", size, &self.firm_history, &self.state, self.hide_dead, &self.hidden_firms, |d| d.expenses));
                self.hide_actor(draw_firm_chart(ui, "P&L", size, &self.firm_history, &self.state, self.hide_dead, &self.hidden_firms, |d| d.profits));
            });
            ui.horizontal(|ui| {
                self.hide_actor(draw_firm_chart(ui, "Wealth", size, &self.firm_history, &self.state, self.hide_dead, &self.hidden_firms, |d| d.savings));
                self.hide_actor(draw_firm_chart(ui, "Reserve", size, &self.firm_history, &self.state, self.hide_dead, &self.hidden_firms, |d| d.reserve_rate));
            });
            self.firm_table(ui);
        }
        ui.separator();
        ui.strong("Foundings and deaths");
        egui::ScrollArea::vertical()
            .id_salt("actor_events")
            .max_height(320.0)
            .show(ui, |ui| {
                let want = if self.actor_tab == 0 { "pop" } else { "firm" };
                // one row per id: founded day and died day
                let mut ids: Vec<usize> = self.life_events.iter()
                    .filter(|e| e.actor == want)
                    .map(|e| e.id)
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                egui::Grid::new("life_grid").striped(true).min_col_width(100.0).show(ui, |ui| {
                    ui.strong("ID");
                    ui.strong("Founded");
                    ui.strong("Died");
                    ui.end_row();
                    for id in ids {
                        let founded = self.life_events.iter()
                            .find(|e| e.actor == want && e.id == id && e.kind == "founded")
                            .map(|e| e.day);
                        let died = self.life_events.iter()
                            .find(|e| e.actor == want && e.id == id && e.kind == "died")
                            .map(|e| e.day);
                        ui.label(format!("{}", id));
                        ui.label(founded.map(|d| d.to_string()).unwrap_or_else(|| "—".into()));
                        ui.label(died.map(|d| d.to_string()).unwrap_or_else(|| "—".into()));
                        ui.end_row();
                    }
                });
            });
    }

    /// # Coin Section
    ///
    /// Charts the principal currency's total, who holds it, and what the
    /// ledger minted and removed each day.
    ///
    /// The goods table's supply for a currency is only what pops offer for
    /// sale, so it moves when coin changes hands. These charts count the coin
    /// itself.
    fn coin_section(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let name = self.state.market.principal()
            .map(|c| good_name(&self.state, c))
            .unwrap_or_else(|| "coin".to_string());
        ui.label(format!(
            "{} held. The goods table's supply for it is only what pops offer for sale, not what is held.",
            name
        ));
        let coin = self.coin_history.clone();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                draw_stacked(ui, "Held by pops and firms", &coin, size, |d| d.day, |d| d.pops, |d| d.firms);
            });
            ui.vertical(|ui| {
                ui.label("Total held");
                draw_series(ui, "Total", size, &coin, |d| d.pops + d.firms, |d| d.day, egui::Color32::from_rgb(240, 200, 80));
            });
        });
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label("Minted by production (ledger)");
                draw_series(ui, "Minted", size, &coin, |d| d.minted, |d| d.day, egui::Color32::from_rgb(80, 200, 120));
            });
            ui.vertical(|ui| {
                ui.label("Removed: destroyed, decayed, pruned (ledger)");
                draw_series(ui, "Removed", size, &coin, |d| d.removed, |d| d.day, egui::Color32::from_rgb(230, 100, 80));
            });
        });
    }

    fn pop_table(&mut self, ui: &mut egui::Ui) {
        let mut rows: Vec<(usize, f64, f64, f64, f64, f64, f64, f64, f64)> = self.pop_history.iter().filter_map(|(id, h)| {
            h.back().map(|d| (*id, d.income, d.expenses, d.savings, d.size, d.growth, d.migration, d.subsistence_pct, d.subsistence_income))
        }).collect();
        if self.hide_dead {
            rows.retain(|(id, ..)| self.state.actors.pops.contains_key(id));
        }
        rows.retain(|(id, ..)| !self.hidden_pops.contains(id));
        let asc = self.actor_sort_asc;
        // Sort keys follow the header positions, which lead with Pop, Status, Craft, Labor.
        let names: HashMap<usize, (String, String)> = rows.iter()
            .map(|r| (r.0, job_names(&self.state, r.0)))
            .collect();
        let alive_of = |id: usize| self.state.actors.pops.contains_key(&id);
        rows.sort_by(|a, b| {
            let ord = match self.actor_sort {
                1 => alive_of(a.0).cmp(&alive_of(b.0)),
                2 => names[&a.0].0.cmp(&names[&b.0].0),
                3 => names[&a.0].1.cmp(&names[&b.0].1),
                4 => a.1.total_cmp(&b.1),
                5 => a.2.total_cmp(&b.2),
                6 => a.3.total_cmp(&b.3),
                7 => a.4.total_cmp(&b.4),
                8 => a.5.total_cmp(&b.5),
                9 => a.6.total_cmp(&b.6),
                10 => a.7.total_cmp(&b.7),
                11 => a.8.total_cmp(&b.8),
                _ => std::cmp::Ordering::Equal,
            }.then(a.0.cmp(&b.0));
            if asc { ord } else { ord.reverse() }
        });
        let mut click = None;
        egui::ScrollArea::vertical().id_salt("pop_table").max_height(280.0).show(ui, |ui| {
            egui::Grid::new("pop_grid").striped(true).min_col_width(90.0).show(ui, |ui| {
                for (i, h) in ["Pop", "Status", "Craft", "Labor", "Income", "Expenses", "Savings", "Size", "Growth", "Migr.", "Sub %", "Sub Inc", ""].iter().enumerate() {
                    if *h == "" {
                        ui.label("");
                        continue;
                    }
                    let arrow = if self.actor_sort == i { if self.actor_sort_asc { " ↑" } else { " ↓" } } else { "" };
                    if ui.button(format!("{}{}", h, arrow)).clicked() {
                        click = Some(i);
                    }
                }
                ui.end_row();
                let mut open_id = None;
                for (id, income, expenses, savings, size, growth, migration, sub_pct, sub_inc) in &rows {
                    let alive = self.state.actors.pops.contains_key(id);
                    let id_resp = ui.add(egui::Label::new(format!("{}", id)).sense(egui::Sense::click()));
                    if id_resp.clicked() {
                        self.selected_actor = Some((*id, false));
                    }
                    if id_resp.secondary_clicked() {
                        self.hidden_pops.insert(*id);
                    }
                    let owns = self.entities.get(&ActorKey::Pop(*id)).and_then(|e| e.owns);
                    let status = if !alive {
                        "dead".to_string()
                    } else if let Some(fid) = owns {
                        format!("alive (owner of {})", fid)
                    } else {
                        "alive".to_string()
                    };
                    ui.label(status);
                    let (craft, labor) = job_names(&self.state, *id);
                    ui.label(craft);
                    ui.label(labor);
                    ui.label(format!("{:.4}", income));
                    ui.label(format!("{:.4}", expenses));
                    ui.label(format!("{:.4}", savings));
                    ui.label(format!("{:.2}", size));
                    ui.label(format!("{:.3}", growth));
                    ui.label(format!("{:.2}", migration));
                    ui.label(format!("{:.0}%", sub_pct * 100.0));
                    ui.label(format!("{:.4}", sub_inc));
                    if ui.button("Details").clicked() {
                        open_id = Some(*id);
                    }
                    ui.end_row();
                }
                if let Some(id) = open_id {
                    if !self.popups.iter().any(|p| matches!(p, Popup::Actor(pid, false) if *pid == id)) {
                        self.popups.push(Popup::Actor(id, false));
                    }
                }
            });
        });
        if let Some(i) = click {
            if self.actor_sort == i { self.actor_sort_asc = !self.actor_sort_asc; }
            else { self.actor_sort = i; self.actor_sort_asc = true; }
        }
    }

    fn firm_table(&mut self, ui: &mut egui::Ui) {
        let mut rows: Vec<(usize, f64, f64, f64, f64, f64)> = self.firm_history.iter().filter_map(|(id, h)| {
            h.back().map(|d| (*id, d.income, d.expenses, d.savings, d.reserve_rate, d.profits))
        }).collect();
        if self.hide_dead {
            rows.retain(|(id, ..)| self.state.actors.firms.get(id).is_some_and(|f| !f.dead));
        }
        rows.retain(|(id, ..)| !self.hidden_firms.contains(id));
        let asc = self.actor_sort_asc;
        // Sort keys follow the header positions, which lead with Firm, Status.
        let alive_of = |id: usize| self.state.actors.firms.get(&id).is_some_and(|f| !f.dead);
        rows.sort_by(|a, b| {
            let ord = match self.actor_sort {
                1 => alive_of(a.0).cmp(&alive_of(b.0)),
                2 => a.1.total_cmp(&b.1),
                3 => a.2.total_cmp(&b.2),
                4 => a.3.total_cmp(&b.3),
                5 => a.4.total_cmp(&b.4),
                6 => a.5.total_cmp(&b.5),
                _ => std::cmp::Ordering::Equal,
            }.then(a.0.cmp(&b.0));
            if asc { ord } else { ord.reverse() }
        });
        let mut click = None;
        egui::ScrollArea::vertical().id_salt("firm_table").max_height(280.0).show(ui, |ui| {
            egui::Grid::new("firm_grid").striped(true).min_col_width(100.0).show(ui, |ui| {
                for (i, h) in ["Firm", "Status", "Income", "Expenses", "Wealth", "Reserve", "Profits", ""].iter().enumerate() {
                    if *h == "" {
                        ui.label("");
                        continue;
                    }
                    let arrow = if self.actor_sort == i { if self.actor_sort_asc { " ↑" } else { " ↓" } } else { "" };
                    if ui.button(format!("{}{}", h, arrow)).clicked() {
                        click = Some(i);
                    }
                }
                ui.end_row();
                let mut open_id = None;
                for (id, income, expenses, savings, reserve, profits) in &rows {
                    let alive = self.state.actors.firms.get(id).is_some_and(|f| !f.dead);
                    let id_resp = ui.add(egui::Label::new(format!("{}", id)).sense(egui::Sense::click()));
                    if id_resp.clicked() {
                        self.selected_actor = Some((*id, true));
                    }
                    if id_resp.secondary_clicked() {
                        self.hidden_firms.insert(*id);
                    }
                    ui.label(if alive { "alive" } else { "dead" });
                    ui.label(format!("{:.4}", income));
                    ui.label(format!("{:.4}", expenses));
                    ui.label(format!("{:.4}", savings));
                    ui.label(format!("{:.4}", reserve));
                    ui.label(format!("{:.4}", profits));
                    if ui.button("Details").clicked() {
                        open_id = Some(*id);
                    }
                    ui.end_row();
                }
                if let Some(id) = open_id {
                    if !self.popups.iter().any(|p| matches!(p, Popup::Actor(pid, true) if *pid == id)) {
                        self.popups.push(Popup::Actor(id, true));
                    }
                }
            });
        });
        if let Some(i) = click {
            if self.actor_sort == i { self.actor_sort_asc = !self.actor_sort_asc; }
            else { self.actor_sort = i; self.actor_sort_asc = true; }
        }
    }

    fn show_floated(&mut self, ctx: &egui::Context) {
        let titles: Vec<String> = self.floated.iter().cloned().collect();
        let mut dock = Vec::new();
        for title in titles {
            let mut open = true;
            egui::Window::new(&title)
                .open(&mut open)
                .default_width(700.0)
                .default_height(420.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().id_salt(format!("float_{}", title)).show(ui, |ui| {
                        self.render_floated(ui, &title);
                    });
                });
            if !open {
                dock.push(title);
            }
        }
        for title in dock {
            self.floated.remove(&title);
        }
    }

    fn render_floated(&mut self, ui: &mut egui::Ui, title: &str) {
        let size = egui::vec2(320.0 * self.chart_scale, 180.0 * self.chart_scale);
        match title {
            "All visible goods" => {
                ui.horizontal(|ui| {
                    self.handle_chart(draw_compare(ui, "Price", &self.history, &self.hidden_goods, &self.tag_hide, &self.state, size, |d| d.price));
                    self.handle_chart(draw_compare(ui, "Supply", &self.history, &self.hidden_goods, &self.tag_hide, &self.state, size, |d| d.supply));
                });
                ui.horizontal(|ui| {
                    self.handle_chart(draw_compare(ui, "Demand", &self.history, &self.hidden_goods, &self.tag_hide, &self.state, size, |d| d.demand));
                    self.handle_chart(draw_compare(ui, "Exchange", &self.history, &self.hidden_goods, &self.tag_hide, &self.state, size, |d| d.trade));
                });
            }
            "Market totals (AMV)" => {
                let agg = self.agg_history.clone();
                ui.horizontal(|ui| {
                    draw_stacked_agg(ui, &agg, size, |d| d.pop_offers, |d| d.firm_offers, false);
                    draw_stacked_agg(ui, &agg, size, |d| d.pop_demand, |d| d.firm_demand, false);
                    draw_stacked_agg(ui, &agg, size, |d| d.pop_buys, |d| d.firm_buys, false);
                });
                ui.horizontal(|ui| {
                    draw_stacked_agg(ui, &agg, size, |d| d.pop_sells, |d| d.firm_sells, false);
                    draw_double_agg(ui, &agg, size, |d| d.pop_produced, |d| d.firm_produced, |d| d.pop_consumed, |d| d.firm_consumed);
                });
            }
            other if other.ends_with("— detail") => {
                if let Some(id) = self.selected_good {
                    if let Some(hist) = self.history.get(&id).cloned() {
                        ui.horizontal(|ui| {
                            draw_single(ui, "Price", &hist, size, |d| d.price, egui::Color32::from_rgb(80, 160, 255));
                            draw_exchange(ui, &hist, size);
                        });
                    }
                }
            }
            _ => { ui.label(title); }
        }
    }

    fn show_goods_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_goods;
        egui::Window::new("Goods History")
            .open(&mut open)
            .default_width(1000.0)
            .default_height(640.0)
            .show(ctx, |ui| {
                self.goods_body(ui, true);
            });
        self.show_goods = open;
    }

    fn goods_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        egui::ScrollArea::vertical().id_salt("goods_body").auto_shrink([false, false]).show(ui, |ui| {

                ui.horizontal(|ui| {
                    ui.label("Search");
                    ui.add(egui::TextEdit::singleline(&mut self.goods_search).hint_text("part of a good's name"))
                        .on_hover_text("Shows only goods whose name contains this text, ignoring case.");
                    if ui.button("Show all").on_hover_text("Bring back every good hidden by a click on a chart line or a right-click in the table.").clicked() {
                        self.hidden_goods.clear();
                    }
                    ui.label(format!("{} hidden", self.hidden_goods.len()));
                    if allow_popout && ui.button("Pop out").on_hover_text("Move this window into its own OS window.").clicked() {
                        self.goods_detached = true;
                    }
                    if let Some(id) = self.selected_good {
                        if ui.button("Clear selection").on_hover_text("Close the detail charts for the selected good.").clicked() {
                            self.selected_good = None;
                        }
                        let name = good_name(&self.state, id);
                        ui.label(format!("Selected: {}", name));
                    }
                });
                ui.separator();

                // Tag filters
                ui.horizontal_wrapped(|ui| {
                    ui.label("Hide tags:");
                    let mut tags: Vec<String> = Vec::new();
                    for good in self.state.factuals.goods.values() {
                        for tag in &good.tags {
                            let name = tag_name(tag);
                            if !tags.contains(&name) {
                                tags.push(name);
                            }
                        }
                    }
                    tags.sort();
                    for tag in tags {
                        let hidden = self.tag_hide.contains(&tag);
                        if ui.selectable_label(hidden, &tag).on_hover_text("Click to hide every good with this tag from the charts and table.").clicked() {
                            if hidden {
                                self.tag_hide.remove(&tag);
                            } else {
                                self.tag_hide.insert(tag);
                            }
                        }
                    }
                });
                ui.separator();

                // Comparative graphs for non-hidden goods
                let size = egui::vec2(320.0 * self.chart_scale, 180.0 * self.chart_scale);
                if self.section_open(ui, "All visible goods") {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        if self.chart_open(ui, "Compare Price") {
                            self.handle_chart(draw_compare(ui, "Price", &self.history, &self.hidden_goods, &self.tag_hide, &self.state, size, |d| d.price));
                        }
                    });
                    ui.vertical(|ui| {
                        if self.chart_open(ui, "Compare Supply") {
                            self.handle_chart(draw_compare(ui, "Supply", &self.history, &self.hidden_goods, &self.tag_hide, &self.state, size, |d| d.supply));
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        if self.chart_open(ui, "Compare Demand") {
                            self.handle_chart(draw_compare(ui, "Demand", &self.history, &self.hidden_goods, &self.tag_hide, &self.state, size, |d| d.demand));
                        }
                    });
                    ui.vertical(|ui| {
                        if self.chart_open(ui, "Compare Exchange") {
                            self.handle_chart(draw_compare(ui, "Exchange", &self.history, &self.hidden_goods, &self.tag_hide, &self.state, size, |d| d.trade));
                        }
                    });
                });
                }
                // resize handle for the chart row
                ui.horizontal(|ui| {
                    ui.label("Chart size");
                    if ui.button("−").clicked() {
                        self.chart_scale = (self.chart_scale - 0.1).max(0.6);
                    }
                    if ui.button("+").clicked() {
                        self.chart_scale = (self.chart_scale + 0.1).min(2.5);
                    }
                    ui.label("Table height");
                    if ui.button("−").clicked() {
                        self.table_height = (self.table_height - 40.0).max(280.0);
                    }
                    if ui.button("+").clicked() {
                        self.table_height = (self.table_height + 40.0).min(600.0);
                    }
                });
                ui.separator();

                if self.section_open(ui, "Market totals (AMV)") {
                let agg = self.agg_history.clone();
                let cols = 3;
                let titles = ["Offers", "Demand", "Buys", "Sells", "Produced / Consumed"];
                for row in titles.chunks(cols) {
                    ui.horizontal(|ui| {
                        for title in row {
                            ui.vertical(|ui| {
                                if self.chart_open(ui, title) {
                                    match *title {
                                        "Offers" => draw_stacked_agg(ui, &agg, size, |d| d.pop_offers, |d| d.firm_offers, false),
                                        "Demand" => draw_stacked_agg(ui, &agg, size, |d| d.pop_demand, |d| d.firm_demand, false),
                                        "Buys" => draw_stacked_agg(ui, &agg, size, |d| d.pop_buys, |d| d.firm_buys, false),
                                        "Sells" => draw_stacked_agg(ui, &agg, size, |d| d.pop_sells, |d| d.firm_sells, false),
                                        _ => draw_double_agg(ui, &agg, size, |d| d.pop_produced, |d| d.firm_produced, |d| d.pop_consumed, |d| d.firm_consumed),
                                    }
                                }
                            });
                        }
                    });
                }
                }
                ui.separator();

                if self.section_open(ui, "Coin held") {
                    self.coin_section(ui, size);
                }
                ui.separator();

                // Individual graphs for the selected good
                if let Some(id) = self.selected_good {
                    let name = good_name(&self.state, id);
                    let hist = self.history.get(&id).cloned();
                    if let Some(hist) = hist {
                        if self.section_open(ui, &format!("{} — detail", name)) {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                draw_single(ui, "Price", &hist, size, |d| d.price, egui::Color32::from_rgb(80, 160, 255));
                                draw_stacked(ui, "Supply by actor", &hist, size, |d| d.day, |d| d.pop_supply, |d| d.firm_supply);
                            });
                            ui.vertical(|ui| {
                                draw_exchange(ui, &hist, size);
                                draw_stacked(ui, "Demand by actor", &hist, size, |d| d.day, |d| d.pop_demand, |d| d.firm_demand);
                            });
                            ui.vertical(|ui| {
                                ui.label("Producers");
                                egui::ScrollArea::vertical().id_salt("producers").max_height(size.y).show(ui, |ui| {
                                    let producers = producers_of(&self.state, id);
                                    egui::Grid::new("producer_grid").striped(true).min_col_width(52.0).show(ui, |ui| {
                                        ui.label("actor");
                                        ui.label("offered");
                                        ui.label("produced");
                                        ui.label("sold");
                                        ui.end_row();
                                        if producers.is_empty() {
                                            ui.label("none");
                                            ui.end_row();
                                        }
                                        for (pid, is_firm, offered, produced, sold) in producers {
                                            let name = if is_firm { format!("firm {}", pid) } else { format!("pop {}", pid) };
                                            if ui.small_button(name).clicked() {
                                                if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == pid && *f == is_firm)) {
                                                    self.popups.push(Popup::Actor(pid, is_firm));
                                                }
                                                self.selected_actor = Some((pid, is_firm));
                                            }
                                            ui.label(format!("{:.0}", offered));
                                            ui.label(format!("{:.0}", produced));
                                            ui.label(format!("{:.0}", sold));
                                            ui.end_row();
                                        }
                                    });
                                });
                                ui.label("Buyers");
                                egui::ScrollArea::vertical().id_salt("buyers").max_height(size.y).show(ui, |ui| {
                                    let buyers = buyers_of(&self.state, id);
                                    egui::Grid::new("buyer_grid").striped(true).min_col_width(52.0).show(ui, |ui| {
                                        ui.label("actor");
                                        ui.label("demanded");
                                        ui.label("received");
                                        ui.end_row();
                                        if buyers.is_empty() {
                                            ui.label("none");
                                            ui.end_row();
                                        }
                                        for (pid, is_firm, demanded, received) in buyers {
                                            let name = if is_firm { format!("firm {}", pid) } else { format!("pop {}", pid) };
                                            if ui.small_button(name).clicked() {
                                                if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == pid && *f == is_firm)) {
                                                    self.popups.push(Popup::Actor(pid, is_firm));
                                                }
                                                self.selected_actor = Some((pid, is_firm));
                                            }
                                            ui.label(format!("{:.0}", demanded));
                                            ui.label(format!("{:.0}", received));
                                            ui.end_row();
                                        }
                                    });
                                });
                            });
                        });
                        }
                    }
                }

                let query = self.goods_search.to_lowercase();
                let mut rows: Vec<(usize, String, f64, f64, f64, f64)> = Vec::new();
                for id in self.history.keys().copied() {
                    if self.hidden_goods.contains(&id) || self.tag_hidden(id) {
                        continue;
                    }
                    let name = good_name(&self.state, id);
                    if !query.is_empty() && !name.to_lowercase().contains(&query) {
                        continue;
                    }
                    let latest = self.history.get(&id).and_then(|h| h.back());
                    rows.push((
                        id,
                        name,
                        latest.map(|d| d.price).unwrap_or(0.0),
                        latest.map(|d| d.supply).unwrap_or(0.0),
                        latest.map(|d| d.demand).unwrap_or(0.0),
                        latest.map(|d| d.trade).unwrap_or(0.0),
                    ));
                }
                let asc = self.sort_asc;
                rows.sort_by(|a, b| {
                    let ord = match self.sort_col {
                        SortCol::Name => a.1.to_lowercase().cmp(&b.1.to_lowercase()),
                        SortCol::Price => a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal),
                        SortCol::Supply => a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal),
                        SortCol::Demand => a.4.partial_cmp(&b.4).unwrap_or(std::cmp::Ordering::Equal),
                        SortCol::Trade => a.5.partial_cmp(&b.5).unwrap_or(std::cmp::Ordering::Equal),
                    };
                    if asc { ord } else { ord.reverse() }
                });
                let mut to_hide = None;
                let mut to_select = None;
                let mut sort_click = None;
                // The header sits outside the scroll area so it stays in view.
                // Both grids use one fixed column width so the columns line up.
                const GOODS_COL: f32 = 110.0;
                egui::Grid::new("goods_grid_head")
                    .min_col_width(GOODS_COL)
                    .max_col_width(GOODS_COL)
                    .show(ui, |ui| {
                        let mut header = |ui: &mut egui::Ui, label: &str, col: SortCol, tip: &str| {
                            let arrow = if self.sort_col == col { if self.sort_asc { " ↑" } else { " ↓" } } else { "" };
                            if ui.button(format!("{}{}", label, arrow)).on_hover_text(tip).clicked() {
                                sort_click = Some(col);
                            }
                        };
                        header(ui, "Good", SortCol::Name, "Sort by good name.");
                        header(ui, "Price", SortCol::Price, "Latest market price. Sort by it.");
                        header(ui, "Supply", SortCol::Supply, "Units offered for sale today. Sort by it.");
                        header(ui, "Demand", SortCol::Demand, "Units sought today. Sort by it.");
                        header(ui, "Trade", SortCol::Trade, "Units traded today. Sort by it.");
                        ui.end_row();
                    });
                egui::ScrollArea::vertical().id_salt("goods_table").min_scrolled_height(self.table_height).max_height(self.table_height.max(280.0)).show(ui, |ui| {
                    if rows.is_empty() {
                        ui.label("No goods match.");
                    }
                    egui::Grid::new("goods_grid")
                        .striped(true)
                        .min_col_width(GOODS_COL)
                        .max_col_width(GOODS_COL)
                        .show(ui, |ui| {
                            for (id, name, price, supply, demand, trade) in rows {
                                let selected = self.selected_good == Some(id);
                                let label = if selected {
                                    egui::RichText::new(&name).strong()
                                } else {
                                    egui::RichText::new(&name)
                                };
                                let resp = ui.add(egui::Label::new(label).truncate().sense(egui::Sense::click()));
                                if resp.secondary_clicked() {
                                    to_hide = Some(id);
                                }
                                if resp.clicked() {
                                    to_select = Some(id);
                                }
                                ui.label(format!("{:.4}", price));
                                ui.label(format!("{:.1}", supply));
                                ui.label(format!("{:.1}", demand));
                                ui.label(format!("{:.1}", trade));
                                ui.end_row();
                            }
                        });
                });
                if let Some(col) = sort_click {
                    if self.sort_col == col {
                        self.sort_asc = !self.sort_asc;
                    } else {
                        self.sort_col = col;
                        self.sort_asc = true;
                    }
                }
                if let Some(id) = to_hide {
                    self.hidden_goods.insert(id);
                    if self.selected_good == Some(id) {
                        self.selected_good = None;
                    }
                }
                if let Some(id) = to_select {
                    self.selected_good = Some(id);
                }
                ui.separator();
                ui.label("Left-click a name to select it. Right-click to hide it. Show all brings them back. Clicking a line on a comparison chart works the same way: left-click selects, right-click hides.");
        });
    }
}

impl eframe::App for Visualizer {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Keyboard
        ctx.input(|i| {
            if i.key_pressed(egui::Key::Escape) {
                if self.popups.is_empty() {
                    self.playing = false; // pause only, never unpause
                } else {
                    self.close_top_popup();
                }
            }
            if i.key_pressed(egui::Key::Space) && !i.modifiers.alt {
                self.playing = !self.playing;
            }
            if i.key_pressed(egui::Key::Space) && i.modifiers.alt {
                if self.playing {
                    self.playing = false;
                }
                self.advance();
                self.playing = true; // un-pause after the step
            }
        });

        // Advance according to speed while playing. Action mode steps events.
        if self.playing {
            if self.action_mode {
                match self.speed.interval() {
                    None => {
                        for _ in 0..8 {
                            self.play_action();
                        }
                    }
                    Some(interval) => {
                        if self.last_tick.elapsed() >= interval {
                            self.play_action();
                            self.last_tick = Instant::now();
                        }
                    }
                }
            } else {
                match self.speed.interval() {
                    None => {
                        for _ in 0..8 {
                            self.advance();
                        }
                    }
                    Some(interval) => {
                        if self.last_tick.elapsed() >= interval {
                            self.advance();
                            self.last_tick = Instant::now();
                        }
                    }
                }
            }
            ctx.request_repaint();
        }
        // Keep the canvas alive so wander and animations run without mouse input
        ctx.request_repaint();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Top control bar
        egui::Panel::top("controls").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("+1 Turn").on_hover_text("Run one whole turn now. Space toggles Play and Alt+Space steps one turn.").clicked() {
                    self.advance();
                }
                if ui.button(if self.playing { "Pause" } else { "Play" })
                    .on_hover_text(if self.action_mode {
                        "Action step is on, so Play replays one action at a time at the chosen speed, not whole turns. Turn Action step off to play whole turns."
                    } else {
                        "Run turns at the chosen speed. Space does the same."
                    })
                    .clicked()
                {
                    self.playing = !self.playing;
                    self.last_tick = Instant::now();
                }
                if ui.button("Reset").on_hover_text("Reload the scenario at turn 0. Window layout, speed and hidden goods stay.").clicked() {
                    self.reset();
                }
                ui.separator();
                for s in [Speed::VerySlow, Speed::Slow, Speed::Normal, Speed::Fast, Speed::VeryFast, Speed::Blazing] {
                    let selected = self.speed == s;
                    if ui.selectable_label(selected, s.label()).on_hover_text("How often Play steps.").clicked() {
                        self.speed = s;
                        self.last_tick = Instant::now();
                    }
                }
                ui.separator();
                ui.label(format!("Turn {}", self.state.turn));
                if self.action_mode {
                    // Play is slowed to one action at a time on purpose so animations play out.
                    let note = if self.playing {
                        format!("(action stepping, {})", self.speed.label())
                    } else {
                        "(paused, action stepping)".to_string()
                    };
                    ui.colored_label(egui::Color32::from_rgb(240, 190, 80), note)
                        .on_hover_text("Action step is on. Play replays one action at a time instead of whole turns, on purpose, so the animations play out. Turn Action step off to play whole turns.");
                } else if self.playing {
                    ui.label(format!("({})", self.speed.label()));
                } else {
                    ui.label("(paused)");
                }
                ui.separator();
                if ui.button("Goods").on_hover_text("Open or close the goods table and charts.").clicked() {
                    self.show_goods = !self.show_goods;
                }
                if ui.selectable_label(self.action_mode, "Action step")
                    .on_hover_text("Replay each trade, dividend and migration as an animation. While on, Play steps one action at a time instead of whole turns, so the animations can play out.")
                    .clicked()
                {
                    self.action_mode = !self.action_mode;
                }
                if self.action_mode && ui.button("Next action").on_hover_text("Play the next queued action. Nothing happens while the queue is empty; +1 Turn or Play fills it.").clicked() {
                    self.step_action();
                }
                if ui.button("Actors").on_hover_text("Open or close the pop and firm records.").clicked() {
                    self.show_actors = !self.show_actors;
                }
                if ui.button("Pull").on_hover_text("Draw every wandering pop toward the center of the view for a moment. Firms stay put. Left plus right click on the canvas pulls toward the pointer.").clicked() {
                    self.pulse = Some((self.view_center, 8.0));
                }
            });
        });

        // Main canvas
        egui::CentralPanel::default().show(ui, |ui| {
            let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
            let rect = response.rect;

            // Camera pan with keys
            let pan_speed = 220.0 * ui.input(|i| i.stable_dt);
            if ui.input(|i| i.key_down(egui::Key::ArrowLeft) || i.key_down(egui::Key::A)) {
                self.camera.x += pan_speed;
            }
            if ui.input(|i| i.key_down(egui::Key::ArrowRight) || i.key_down(egui::Key::D)) {
                self.camera.x -= pan_speed;
            }
            if ui.input(|i| i.key_down(egui::Key::ArrowUp) || i.key_down(egui::Key::W)) {
                self.camera.y += pan_speed;
            }
            if ui.input(|i| i.key_down(egui::Key::ArrowDown) || i.key_down(egui::Key::S)) {
                self.camera.y -= pan_speed;
            }

            // Background drag pans the view
            if let Some(pointer) = response.interact_pointer_pos() {
                if response.drag_started() && hit_test(&self.entities, (pointer - self.camera) / self.zoom).is_none() {
                    self.panning = true;
                    self.pan_start = pointer;
                    self.pan_camera_start = self.camera;
                }
            }
            if self.panning {
                if let Some(pointer) = response.interact_pointer_pos() {
                    self.camera = self.pan_camera_start + (pointer - self.pan_start);
                }
                if response.drag_stopped() {
                    self.panning = false;
                }
            }

            // Lively pop motion (firms stay put unless dragged)
            let dt = ui.input(|i| i.stable_dt).max(0.001);
            let firm_pos: HashMap<usize, egui::Pos2> = self.entities.iter()
                .filter_map(|(k, e)| match k {
                    ActorKey::Firm(id) => Some((*id, e.pos)),
                    _ => None,
                })
                .collect();
            let frozen: std::collections::HashSet<ActorKey> = self.entities.keys()
                .filter(|k| self.popup_open_for(**k))
                .copied()
                .collect();

            // Soft current that shifts every few seconds
            self.current_timer -= dt;
            if self.current_timer <= 0.0 {
                self.current_timer = 5.0;
                let phase = self.state.turn as f32 * 0.7 + self.current_timer;
                self.current = egui::vec2(phase.sin() * 10.0, phase.cos() * 7.0);
            }

            // How many shapes are currently in the view
            let view_min = (rect.min - self.camera) / self.zoom;
            let view_max = (rect.max - self.camera) / self.zoom;
            let on_screen = self.entities.values().filter(|e| {
                e.pos.x >= view_min.x && e.pos.x <= view_max.x
                    && e.pos.y >= view_min.y && e.pos.y <= view_max.y
            }).count();
            let sparse = on_screen < 6;
            let view_center = egui::pos2(
                (view_min.x + view_max.x) * 0.5,
                (view_min.y + view_max.y) * 0.5,
            );
            self.view_center = view_center;

            for (key, ent) in self.entities.iter_mut() {
                if let Some(life) = ent.dying.as_mut() {
                    *life -= dt;
                    continue;
                }
                if key.is_firm() || ent.dragging || frozen.contains(key) {
                    continue;
                }
                // Owners still orbit their firm; everyone else just meanders
                let home = if let Some(fid) = ent.owns {
                    firm_pos.get(&fid).copied()
                } else {
                    None
                };
                ent.angle += dt as f64 * 0.6;
                // skip the orbit spring while a throw is still carrying them
                if let Some(home) = home {
                    if ent.vel.length() < 40.0 {
                        let target = home + egui::vec2(
                            ent.radius * (ent.angle.cos() as f32),
                            ent.radius * (ent.angle.sin() as f32),
                        );
                        ent.vel += (target - ent.pos) * (dt * 1.2);
                    }
                }
                // Per-pop force that changes periodically
                ent.force_timer -= dt;
                if ent.force_timer <= 0.0 {
                    ent.force_timer = 2.5 + (ent.angle as f32 * 0.3).abs() % 2.0;
                    let phase = ent.angle as f32 + ent.force_timer;
                    ent.force = egui::vec2(phase.sin() * 16.0, phase.cos() * 16.0);
                }
                ent.vel += self.current * dt;
                ent.vel += ent.force * dt;
                // Gentle drift toward the view so pops don't wander off
                let to_center = view_center - ent.pos;
                let dist = to_center.length();
                if dist > 40.0 {
                    ent.vel += to_center.normalized() * (dist * 0.04).min(30.0) * dt;
                }
                // Pull pulse draws scattered pops inward
                if let Some((origin, strength)) = self.pulse {
                    let to = origin - ent.pos;
                    if to.length() > 1.0 {
                        ent.vel += to.normalized() * (strength * 40.0) * dt;
                    }
                }
                // Firm fields: outward push plus a stronger orbital slide
                for firm in firm_pos.values() {
                    let delta = ent.pos - *firm;
                    let dist = delta.length();
                    if dist < 100.0 && dist > 1.0 {
                        let n = delta / dist;
                        let strength = (100.0 - dist) / 100.0;
                        // soft outward so they don't sit on the firm
                        ent.vel += n * strength * 28.0 * dt;
                        // stronger tangential so they keep moving even when boxed in
                        let tangent = egui::vec2(-n.y, n.x);
                        ent.vel += tangent * strength * 42.0 * dt;
                    }
                }
                // Only pull off-screen pops toward the view when the screen is sparse
                if sparse {
                    let on = ent.pos.x >= view_min.x && ent.pos.x <= view_max.x
                        && ent.pos.y >= view_min.y && ent.pos.y <= view_max.y;
                    if !on {
                        let to_view = view_center - ent.pos;
                        ent.vel += to_view.normalized() * 20.0 * dt;
                    }
                }
                let speed = ent.vel.length();
                // higher cap so a throw actually travels
                let max_speed = if ent.owns.is_some() { 160.0 } else { 200.0 };
                if speed > max_speed {
                    ent.vel *= max_speed / speed;
                }
                // lighter damping so throws coast instead of dying immediately
                ent.vel *= 0.985;
                ent.pos += ent.vel * dt;
                if ent.firm {
                    ent.vel *= 0.8;
                }
            }
            self.entities.retain(|_, e| e.dying.map(|l| l > 0.0).unwrap_or(true));
            // Firms only move on a pull; they still push apart if they overlap
            let firm_keys: Vec<ActorKey> = self.entities.keys().filter(|k| k.is_firm()).copied().collect();
            let firm_gap = 70.0;
            for i in 0..firm_keys.len() {
                for j in (i + 1)..firm_keys.len() {
                    let (Some(ea), Some(eb)) = (self.entities.get(&firm_keys[i]), self.entities.get(&firm_keys[j])) else { continue; };
                    let delta = eb.pos - ea.pos;
                    let dist = delta.length();
                    if dist < firm_gap && dist > 0.1 {
                        let push = (firm_gap - dist) * 0.5;
                        let n = delta / dist;
                        if let Some(ea) = self.entities.get_mut(&firm_keys[i]) { ea.pos -= n * push; }
                        if let Some(eb) = self.entities.get_mut(&firm_keys[j]) { eb.pos += n * push; }
                    }
                }
            }
            for anim in &mut self.anims {
                anim.life -= dt;
            }
            self.anims.retain(|a| a.life > 0.0);
            // decay the pulse
            if let Some((_, strength)) = &mut self.pulse {
                *strength *= 0.9;
                if *strength < 0.4 {
                    self.pulse = None;
                }
            }

            // Pop-pop and pop-firm collision so they don't stack
            let pop_keys: Vec<ActorKey> = self.entities.keys()
                .filter(|k| !k.is_firm())
                .copied()
                .collect();
            let firm_keys: Vec<ActorKey> = self.entities.keys()
                .filter(|k| k.is_firm())
                .copied()
                .collect();
            let pop_min = 48.0;
            for i in 0..pop_keys.len() {
                for j in (i + 1)..pop_keys.len() {
                    let a = pop_keys[i];
                    let b = pop_keys[j];
                    let (Some(ea), Some(eb)) = (self.entities.get(&a), self.entities.get(&b)) else { continue; };
                    let delta = eb.pos - ea.pos;
                    let dist = delta.length();
                    if dist < pop_min && dist > 0.1 {
                        let overlap = (pop_min - dist) * 0.55;
                        let n = delta / dist;
                        if let Some(ea) = self.entities.get_mut(&a) {
                            ea.pos -= n * overlap;
                            ea.vel -= n * 10.0;
                        }
                        if let Some(eb) = self.entities.get_mut(&b) {
                            eb.pos += n * overlap;
                            eb.vel += n * 10.0;
                        }
                    }
                }
            }
            let firm_min = 52.0;
            for pop_key in &pop_keys {
                for firm_key in &firm_keys {
                    let (Some(ep), Some(ef)) = (self.entities.get(pop_key), self.entities.get(firm_key)) else { continue; };
                    let delta = ep.pos - ef.pos;
                    let dist = delta.length();
                    if dist < firm_min && dist > 0.1 {
                        let overlap = (firm_min - dist) * 0.6;
                        let n = delta / dist;
                        if let Some(ep) = self.entities.get_mut(pop_key) {
                            ep.pos += n * overlap;
                            ep.vel += n * 12.0;
                        }
                    }
                }
            }

            // Scroll wheel zooms toward the pointer
            if let Some(pointer) = response.hover_pos() {
                let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                if scroll.abs() > 0.1 {
                    let old_zoom = self.zoom;
                    self.zoom = (self.zoom * (1.0 + scroll * 0.001)).clamp(0.3, 3.0);
                    let world = (pointer - self.camera) / old_zoom;
                    self.camera = pointer - world * self.zoom;
                }
            }

            // Draw owner lines first (under the shapes)
            for anim in &self.anims {
                if let AnimKind::Tug { a, b, money } = anim.kind {
                    let (Some(ea), Some(eb)) = (self.entities.get(&a), self.entities.get(&b)) else { continue; };
                    let pa = ea.pos * self.zoom + self.camera;
                    let pb = eb.pos * self.zoom + self.camera;
                    let selected = self.selected_actor.map(|(id, firm)| if firm { ActorKey::Firm(id) } else { ActorKey::Pop(id) });
                    let color = match selected {
                        Some(s) if s == b => egui::Color32::from_rgb(80, 200, 120),
                        Some(s) if s == a => egui::Color32::from_rgb(220, 80, 80),
                        _ => egui::Color32::from_gray(160),
                    };
                    painter.line_segment([pa, pb], egui::Stroke::new(1.0, color));
                    let delta = pb - pa;
                    let dist = delta.length().max(1.0);
                    let dir = delta / dist;
                    let spacing = 28.0;
                    let mut t = spacing * 0.5;
                    while t < dist - 8.0 {
                        let tip = pa + dir * t;
                        let tail = tip - dir * 10.0;
                        painter.arrow(tail, tip - tail, egui::Stroke::new(1.5, color));
                        t += spacing;
                    }
                    let _ = money;
                }
                if let AnimKind::Birth { parent, child } = anim.kind {
                    if let Some(ent) = self.entities.get(&child) {
                        let p = ent.pos * self.zoom + self.camera;
                        painter.circle_stroke(p, 28.0 * self.zoom, egui::Stroke::new(2.0, egui::Color32::from_rgb(240, 220, 80)));
                    }
                    let _ = parent;
                }
            }
            for (key, ent) in &self.entities {
                if let ActorKey::Pop(pop_id) = *key {
                    if let Some(fid) = ent.owns {
                        if let Some(firm_ent) = self.entities.get(&ActorKey::Firm(fid)) {
                            let a = ent.pos * self.zoom + self.camera;
                            let b = firm_ent.pos * self.zoom + self.camera;
                            painter.line_segment([a, b], egui::Stroke::new(2.0, egui::Color32::from_gray(70)));
                            if response.clicked() && !self.panning {
                                if let Some(pointer) = response.interact_pointer_pos() {
                                    if point_to_segment(pointer, a, b) < 8.0 {
                                        let already = self.popups.iter().any(|p| {
                                            matches!(p, Popup::OwnerLink(a, b) if *a == pop_id && *b == fid)
                                        });
                                        if !already {
                                            self.popups.push(Popup::OwnerLink(pop_id, fid));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Labels behind shapes by default
            for (key, ent) in &self.entities {
                if self.popup_open_for(*key) {
                    continue;
                }
                let screen = ent.pos * self.zoom + self.camera;
                let label = if key.is_firm() {
                    firm_label(&self.state, key.id())
                } else {
                    pop_label(&self.state, key.id())
                };
                outlined_text(
                    &painter,
                    screen + egui::vec2(0.0, 22.0 * self.zoom),
                    label,
                    egui::FontId::proportional(10.0 * self.zoom.max(0.6)),
                );
            }

            // Draw actors
            let mut acting: std::collections::HashSet<ActorKey> = std::collections::HashSet::new();
            for anim in &self.anims {
                match anim.kind {
                    AnimKind::Tug { a, b, .. } => { acting.insert(a); acting.insert(b); }
                    AnimKind::Birth { parent, child } => { acting.insert(parent); acting.insert(child); }
                }
            }
            for (key, ent) in &self.entities {
                let screen = ent.pos * self.zoom + self.camera;
                let is_firm = key.is_firm();
                let scale = self.zoom * ent.dying.map(|l| 1.0 + (1.2 - l).max(0.0) * 1.5).unwrap_or(1.0);
                let color = if ent.dying.is_some() {
                    egui::Color32::from_rgb(220, 60, 60)
                } else if is_firm {
                    egui::Color32::from_rgb(50, 110, 180)
                } else {
                    egui::Color32::from_rgb(50, 160, 80)
                };
                let frozen = !is_firm && self.popup_open_for(*key);
                let stroke = if acting.contains(key) {
                    egui::Stroke::new(3.0, egui::Color32::from_rgb(255, 220, 60))
                } else if frozen {
                    egui::Stroke::new(2.5, egui::Color32::WHITE)
                } else {
                    egui::Stroke::new(1.5, egui::Color32::from_gray(30))
                };

                if is_firm {
                    let r = egui::Rect::from_center_size(screen, egui::vec2(44.0 * scale, 44.0 * scale));
                    painter.rect_filled(r, 3.0, color);
                    painter.rect_stroke(r, 3.0, stroke, egui::StrokeKind::Inside);
                } else {
                    painter.circle_filled(screen, 18.0 * scale, color);
                    painter.circle_stroke(screen, 18.0 * scale, stroke);
                }

                painter.text(
                    screen,
                    egui::Align2::CENTER_CENTER,
                    format!("{}", key.id()),
                    egui::FontId::proportional(13.0 * scale.max(0.6)),
                    egui::Color32::WHITE,
                );
            }

            // Selected labels on top
            for (key, ent) in &self.entities {
                if !self.popup_open_for(*key) {
                    continue;
                }
                let screen = ent.pos * self.zoom + self.camera;
                let label = if key.is_firm() {
                    firm_label(&self.state, key.id())
                } else {
                    pop_label(&self.state, key.id())
                };
                outlined_text(
                    &painter,
                    screen + egui::vec2(0.0, 22.0 * self.zoom),
                    label,
                    egui::FontId::proportional(10.0 * self.zoom.max(0.6)),
                );
            }

            // Interaction: drag actors or open details
            // Left+right click pulls scattered pops toward the pointer
            if response.clicked() && ui.input(|i| i.pointer.secondary_down()) {
                if let Some(pointer) = response.interact_pointer_pos() {
                    let world = (pointer - self.camera) / self.zoom;
                    self.pulse = Some((world, 10.0));
                }
            }
            if let Some(pointer) = response.interact_pointer_pos() {
                let world = (pointer - self.camera) / self.zoom;
                if response.drag_started() && !self.panning {
                    if let Some(key) = hit_test(&self.entities, world) {
                        self.drag_key = Some(key);
                        self.drag_prev = Some(world);
                        self.drag_vel = egui::Vec2::ZERO;
                        if let Some(ent) = self.entities.get_mut(&key) {
                            ent.dragging = true;
                            self.drag_offset = world - ent.pos;
                            ent.vel = egui::Vec2::ZERO;
                        }
                    }
                }
                if response.dragged() && !self.panning {
                    if let Some(key) = self.drag_key {
                        if let Some(ent) = self.entities.get_mut(&key) {
                            let prev = self.drag_prev.unwrap_or(ent.pos);
                            ent.pos = world - self.drag_offset;
                            if !key.is_firm() {
                                let dt = ui.input(|i| i.stable_dt).max(0.001);
                                let frame_vel = (ent.pos - prev) / dt;
                                // smooth so a release frame with zero delta doesn't kill the throw
                                self.drag_vel = self.drag_vel * 0.6 + frame_vel * 0.4;
                            }
                            self.drag_prev = Some(ent.pos);
                        }
                    }
                }
                if response.drag_stopped() {
                    if let Some(key) = self.drag_key.take() {
                        if let Some(ent) = self.entities.get_mut(&key) {
                            ent.dragging = false;
                            if !key.is_firm() {
                                let speed = self.drag_vel.length();
                                ent.vel = if speed > 20.0 {
                                    self.drag_vel * (speed.min(220.0) / speed)
                                } else {
                                    egui::Vec2::ZERO
                                };
                            }
                        }
                    }
                    self.drag_prev = None;
                    self.drag_vel = egui::Vec2::ZERO;
                }
                if response.clicked() && self.drag_key.is_none() && !self.panning {
                    if let Some(key) = hit_test(&self.entities, world) {
                        // don't open a second window for the same actor
                        if !self.popup_open_for(key) {
                            self.popups.push(Popup::Actor(key.id(), key.is_firm()));
                            self.selected_actor = Some((key.id(), key.is_firm()));
                        }
                    }
                }
            }
        });

        if self.actors_detached {
            let mut dock = false;
            let mut close = false;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("actor_records"),
                egui::ViewportBuilder::default()
                    .with_title("Actor Records")
                    .with_inner_size([1100.0, 760.0]),
                |ui, _class| {
                    if ui.input(|i| i.viewport().close_requested()) {
                        close = true;
                    }
                    if ui.button("Dock back").clicked() {
                        dock = true;
                    }
                    ui.separator();
                    self.actors_body(ui, false);
                },
            );
            if close || dock {
                self.actors_detached = false;
            }
            if dock {
                self.show_actors = true;
            }
        } else if self.show_actors {
            self.show_actors_window(&ctx);
        }

        // Goods history window
        if self.goods_detached {
            let mut dock = false;
            let mut close = false;
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("goods_history"),
                egui::ViewportBuilder::default()
                    .with_title("Goods History")
                    .with_inner_size([920.0, 720.0]),
                |ui, _class| {
                    if ui.input(|i| i.viewport().close_requested()) {
                        close = true;
                    }
                    if ui.button("Dock back").clicked() {
                        dock = true;
                    }
                    ui.separator();
                    self.goods_body(ui, false);
                },
            );
            if close || dock {
                self.goods_detached = false;
            }
            if dock {
                self.show_goods = true;
            }
        } else if self.show_goods {
            self.show_goods_window(&ctx);
        }
        self.show_floated(&ctx);

        if self.action_mode {
            self.show_action_book(&ctx);
        }

        // Popups
        let mut to_close = Vec::new();
        let mut to_open = Vec::new();
        for (idx, popup) in self.popups.iter().enumerate() {
            let title = match popup {
                Popup::Actor(id, true) => format!("Firm {}", id),
                Popup::Actor(id, false) => format!("Pop {}", id),
                Popup::OwnerLink(pop, firm) => format!("Ownership {} → {}", pop, firm),
                Popup::Inventory(id, true) => format!("Firm {} inventory", id),
                Popup::Inventory(id, false) => format!("Pop {} inventory", id),
                Popup::PopDetails(id) => format!("Pop {} SOL / reservations", id),
                Popup::FirmDetails(id) => format!("Firm {} plans", id),
            };
            let mut open = true;
            let window_id = title.clone();
            egui::Window::new(title)
                .id(egui::Id::unique(("popup", window_id)))
                .open(&mut open)
                .show(&ctx, |ui| {
                    match popup {
                        Popup::Actor(id, is_firm) => {
                            if *is_firm {
                                show_firm_summary(ui, &self.state, *id);
                                if ui.button("Inventory").clicked() {
                                    to_open.push(Popup::Inventory(*id, true));
                                }
                                if ui.button("Plans / strategy").clicked() {
                                    to_open.push(Popup::FirmDetails(*id));
                                }
                            } else {
                                show_pop_summary(ui, &self.state, *id);
                                if ui.button("Inventory").clicked() {
                                    to_open.push(Popup::Inventory(*id, false));
                                }
                                if ui.button("SOL / reservations").clicked() {
                                    to_open.push(Popup::PopDetails(*id));
                                }
                            }
                        }
                        Popup::OwnerLink(pop, firm) => {
                            show_owner_link(ui, &self.state, *pop, *firm);
                        }
                        Popup::Inventory(id, is_firm) => {
                            show_inventory(ui, &self.state, *id, *is_firm);
                        }
                        Popup::PopDetails(id) => {
                            show_pop_details(ui, &self.state, *id);
                        }
                        Popup::FirmDetails(id) => {
                            show_firm_details(ui, &self.state, *id);
                        }
                    }
                    if ui.button("Close").clicked() {
                        to_close.push(idx);
                    }
                });
            if !open {
                to_close.push(idx);
            }
        }
        for p in to_open {
            self.popups.push(p);
        }
        // close from the end so indices stay valid
        to_close.sort_unstable();
        to_close.dedup();
        for idx in to_close.into_iter().rev() {
            if idx < self.popups.len() {
                self.popups.remove(idx);
            }
        }
    }
}

fn stand_up(scenario: &str) -> PlayState {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data");
    let world = root.join(WORLD_DIR);
    let mut factuals = Factuals::load_from_path(&world).expect("world load");
    let scenario_path = root.join(scenario);
    let loaded = load_scenario(&scenario_path, &mut factuals).expect("scenario load");
    for species in loaded.species {
        factuals.species.insert(species.id, species);
    }
    for culture in loaded.cultures {
        factuals.cultures.insert(culture.id, culture);
    }
    let mut actors = Actors::new();
    for pop in loaded.pops {
        actors.pops.insert(pop.id, pop);
    }
    for firm in loaded.firms {
        actors.firms.insert(firm.id, firm);
    }
    PlayState {
        factuals,
        market: loaded.market,
        actors,
        ledger: CoinLedger::default(),
        turn: 0,
        is_paused: false,
    }
}

fn pop_label(state: &PlayState, id: usize) -> String {
    let Some(pop) = state.actors.pops.get(&id) else {
        return String::new();
    };
    let size = pop.demographics.household.count;
    let sol = pop.recorded_living().unwrap_or(0.0);
    let savings = savings_value(state, pop);
    format!("n={:.1}  SOL={:.1}\nsav={:.1}", size, sol, savings)
}

fn firm_label(state: &PlayState, id: usize) -> String {
    let Some(firm) = state.actors.firms.get(&id) else {
        return String::new();
    };
    let wealth = firm_wealth(state, firm);
    let pnl = firm.budget.sold_value - firm.budget.input_cost - firm.budget.wage;
    format!("wealth={:.0}\np/l={:.0}", wealth, pnl)
}

fn savings_value(state: &PlayState, pop: &Pop) -> f64 {
    let mut total = 0.0;
    for (&good, &amount) in pop.savings() {
        total += amount * market_price(Some(&state.market), good);
    }
    for &currency in &state.market.currencies {
        total += pop.holding(currency) * market_price(Some(&state.market), currency);
    }
    total
}

fn firm_wealth(state: &PlayState, firm: &Firm) -> f64 {
    let mut total = 0.0;
    for (&good, row) in &firm.property {
        if good == TIME {
            continue;
        }
        total += row.quantity * market_price(Some(&state.market), good);
    }
    total
}

fn show_pop_summary(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(pop) = state.actors.pops.get(&id) else {
        ui.label("This pop is no longer in the market.");
        return;
    };
    ui.label(format!("Households: {:.2}", pop.demographics.household.count));
    ui.label(format!("SOL: {:.2}", pop.recorded_living().unwrap_or(0.0)));
    ui.label(format!("Savings value: {:.2}", savings_value(state, pop)));
    ui.label(format!("Subsistence rate: {:.2}", pop.subsistence_rate));
    let (craft, labor) = job_names(state, id);
    ui.label(format!("Craft: {}", craft));
    ui.label(format!("Labor: {}", labor));
    // Note firm ownership so empty-job owner pops are visible as such.
    let owns: Vec<usize> = state.actors.firms.keys().copied().filter(|&fid| {
        state.market.ownership_of(OwnershipSubject::Firm(fid), Actor::Pop(id)) > 0.0
    }).collect();
    if !owns.is_empty() {
        ui.label(format!("Owner of firm(s): {}", owns.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(", ")));
    }
}

fn show_firm_summary(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(firm) = state.actors.firms.get(&id) else {
        ui.label("This firm is no longer in the market.");
        return;
    };
    ui.label(format!("Name: {}", firm.name));
    ui.label(format!("Wealth: {:.2}", firm_wealth(state, firm)));
    ui.label(format!("Today sold: {:.2}", firm.budget.sold_value));
    ui.label(format!("Today input: {:.2}", firm.budget.input_cost));
    ui.label(format!("Wage paid: {:.2}", firm.budget.wage));
    ui.label(format!("Dividend: {:.2}", firm.budget.dividend));
    ui.label(format!("Dead: {}", firm.dead));
}

fn show_inventory(ui: &mut egui::Ui, state: &PlayState, id: usize, is_firm: bool) {
    if is_firm {
        let Some(firm) = state.actors.firms.get(&id) else { return; };
        for (&good, row) in &firm.property {
            if row.quantity <= 0.0 { continue; }
            let name = state.factuals.get_good(good).map(|g| g.name.as_str()).unwrap_or("?");
            ui.label(format!("{}: {:.2}", name, row.quantity));
        }
    } else {
        let Some(pop) = state.actors.pops.get(&id) else { return; };
        for (&good, row) in &pop.property {
            if row.quantity <= 0.0 { continue; }
            let name = state.factuals.get_good(good).map(|g| g.name.as_str()).unwrap_or("?");
            ui.label(format!("{}: {:.2}", name, row.quantity));
        }
        if !pop.savings().is_empty() {
            ui.separator();
            ui.label("Savings:");
            for (&good, &amount) in pop.savings() {
                let name = state.factuals.get_good(good).map(|g| g.name.as_str()).unwrap_or("?");
                ui.label(format!("{}: {:.2}", name, amount));
            }
        }
    }
}

fn show_pop_details(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(pop) = state.actors.pops.get(&id) else { return; };
    ui.label(format!("SOL (recorded): {:.2}", pop.recorded_living().unwrap_or(0.0)));
    ui.separator();
    ui.label("Desires:");
    for (tier, tier_desires) in pop.desires.iter().enumerate() {
        let tier_name = match tier { 0 => "basic", 1 => "common", 2 => "luxury", _ => "other" };
        for desire in tier_desires {
            let name = desire_name(state, desire);
            let filled: f64 = desire.last_fill.iter().map(|(good, units)| {
                let eff = desire.target.iter().find(|t| t.good == *good).map(|t| t.efficiency).unwrap_or(1.0);
                units * eff
            }).sum();
            let pct = if desire.amount > 0.0 { (filled / desire.amount * 100.0).min(999.0) } else { 0.0 };
            if pct > 0.5 {
                ui.label(format!("{}  {}   {:.0}% of {:.1}", tier_name, name, pct, desire.amount));
            } else {
                ui.label(format!("{}  {}   {:.1}", tier_name, name, desire.amount));
            }
            let total: f64 = desire.last_fill.iter().map(|(_, u)| *u).sum();
            if total > 0.0 {
                for (good, units) in &desire.last_fill {
                    let share = units / total * 100.0;
                    ui.label(format!("    {}  {:.0}%", good_name(state, *good), share));
                }
            }
        }
    }
}

fn desire_name(state: &PlayState, desire: &simpler_economy::game::desire::Desire) -> String {
    let names: Vec<String> = desire.target.iter().take(3).map(|t| good_name(state, t.good)).collect();
    if names.is_empty() { "desire".into() } else { names.join(" / ") }
}

fn show_firm_details(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(firm) = state.actors.firms.get(&id) else { return; };
    ui.label(format!("Strategy mode: {:?}", firm.strategy.mode));
    ui.label(format!("Intent: {:?}", firm.strategy.intent));
    ui.separator();
    ui.label("Production lines:");
    for line in &firm.production_line {
        let name = state.factuals.get_process(line.process).map(|p| p.name.as_str()).unwrap_or("?");
        let target = line.target.map(|t| format!("{:.1}", t)).unwrap_or_else(|| "open".to_string());
        ui.label(format!("{}  target={}  completed={:.1}/{:.1}", name, target, line.completed, line.attempted));
    }
    if let Some(margin) = firm.average_margin() {
        ui.label(format!("Average margin: {:.2}", margin));
    }
}

fn show_owner_link(ui: &mut egui::Ui, state: &PlayState, pop_id: usize, firm_id: usize) {
    let fraction = state.market.ownership_of(OwnershipSubject::Firm(firm_id), Actor::Pop(pop_id));
    ui.label(format!("Ownership fraction: {:.3}", fraction));
    if let Some(firm) = state.actors.firms.get(&firm_id) {
        ui.label(format!("Owner wage (this firm): {:.2}", firm.budget.wage));
        ui.label(format!("Normal profit (sold - input - wage): {:.2}",
            firm.budget.sold_value - firm.budget.input_cost - firm.budget.wage));
        ui.label(format!("Excess / dividend: {:.2}", firm.budget.dividend));
    }
    if let Some(pop) = state.actors.pops.get(&pop_id) {
        ui.label(format!("Owner pop recorded owner_pay: {:.2}", pop.records.owner_pay));
    }
}

const CHART_COLORS: [egui::Color32; 8] = [
    egui::Color32::from_rgb(80, 160, 255),
    egui::Color32::from_rgb(255, 120, 80),
    egui::Color32::from_rgb(80, 200, 120),
    egui::Color32::from_rgb(220, 180, 60),
    egui::Color32::from_rgb(180, 100, 220),
    egui::Color32::from_rgb(60, 200, 200),
    egui::Color32::from_rgb(220, 80, 140),
    egui::Color32::from_rgb(160, 160, 160),
];

fn draw_compare(
    ui: &mut egui::Ui,
    title: &str,
    history: &HashMap<usize, VecDeque<GoodDay>>,
    hidden: &HashSet<usize>,
    tag_hide: &HashSet<String>,
    state: &PlayState,
    size: egui::Vec2,
    value: impl Fn(&GoodDay) -> f64,
) -> Option<ChartAction> {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::click());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(12.0), egui::Color32::WHITE);

    let mut series: Vec<(usize, Vec<(u64, f64)>)> = Vec::new();
    let mut max_v = 0.01_f64;
    let mut min_v = 0.0_f64;
    for (id, hist) in history {
        if hidden.contains(id) || hist.is_empty() {
            continue;
        }
        if let Some(good) = state.factuals.goods.get(id) {
            if good.tags.iter().any(|t| tag_hide.contains(&tag_name(t))) {
                continue;
            }
        }
        let vals: Vec<(u64, f64)> = hist.iter().map(|d| (d.day, value(d))).collect();
        for (_, v) in &vals {
            max_v = max_v.max(*v);
            min_v = min_v.min(*v);
        }
        series.push((*id, vals));
    }
    if series.is_empty() {
        return None;
    }
    let span = (max_v - min_v).max(0.01);
    // plot area leaves room for y labels and day numbers
    let plot = egui::Rect::from_min_max(
        rect.left_top() + egui::vec2(36.0, 22.0),
        rect.right_bottom() - egui::vec2(8.0, 18.0),
    );
    // guide lines and y labels
    for step in 0..=3 {
        let t = step as f32 / 3.0;
        let y = plot.bottom() - t * plot.height();
        let val = min_v + span * t as f64;
        painter.line_segment(
            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
            egui::Stroke::new(1.0, egui::Color32::from_gray(50)),
        );
        painter.text(
            egui::pos2(plot.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{:.1}", val),
            egui::FontId::proportional(9.0),
            egui::Color32::from_gray(180),
        );
    }
    // day numbers on the range every series shares
    let (day_lo, day_hi) = series_day_range(&series);
    draw_day_axis(&painter, plot, day_lo, day_hi);
    draw_zero_line(&painter, plot, min_v, span);
    // lines
    let mut drawn: Vec<(usize, egui::Color32, Vec<egui::Pos2>, Vec<f64>)> = Vec::new();
    for (i, (id, vals)) in series.iter().enumerate() {
        let color = CHART_COLORS[i % CHART_COLORS.len()];
        let points: Vec<egui::Pos2> = vals.iter().map(|(day, v)| {
            let x = day_x(plot, *day, day_lo, day_hi);
            let y = plot.bottom() - ((*v - min_v) as f32 / span as f32) * plot.height();
            egui::pos2(x, y)
        }).collect();
        let raw: Vec<f64> = vals.iter().map(|(_, v)| *v).collect();
        if points.len() >= 2 {
            painter.add(egui::Shape::line(points.clone(), egui::Stroke::new(1.5, color)));
        }
        drawn.push((*id, color, points, raw));
    }
    // hover: nearest point
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let mut best: Option<(usize, f64, f32)> = None;
            for (id, _color, points, raw) in &drawn {
                for (k, p) in points.iter().enumerate() {
                    let d = pointer.distance(*p);
                    if d < 12.0 && best.map(|(_, _, bd)| d < bd).unwrap_or(true) {
                        best = Some((*id, raw[k], d));
                    }
                }
            }
            if let Some((id, val, _)) = best {
                let name = good_name(state, id);
                let tip = format!("{}: {:.2}", name, val);
                painter.text(
                    pointer + egui::vec2(8.0, -14.0),
                    egui::Align2::LEFT_BOTTOM,
                    tip,
                    egui::FontId::proportional(11.0),
                    egui::Color32::WHITE,
                );
            }
        }
    }
    // left-click selects, right-click hides
    if let Some(pointer) = response.interact_pointer_pos() {
        let mut best: Option<(usize, f32)> = None;
        for (id, _color, points, _raw) in &drawn {
            for p in points {
                let d = pointer.distance(*p);
                if d < 14.0 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                    best = Some((*id, d));
                }
            }
        }
        if let Some((id, _)) = best {
            if response.secondary_clicked() {
                return Some(ChartAction::Hide(id));
            }
            if response.clicked() {
                return Some(ChartAction::Select(id));
            }
        }
    }
    None
}

/// # Series Day Range
///
/// The first and last day across every series, so they share one x range.
fn series_day_range(series: &[(usize, Vec<(u64, f64)>)]) -> (u64, u64) {
    let lo = series.iter().filter_map(|(_, v)| v.first()).map(|(d, _)| *d).min().unwrap_or(0);
    let hi = series.iter().filter_map(|(_, v)| v.last()).map(|(d, _)| *d).max().unwrap_or(lo);
    (lo, hi)
}

/// # Day X
///
/// The x position of `day` inside `plot` for the day range `lo` to `hi`.
/// A one-day range sits at the left edge.
fn day_x(plot: egui::Rect, day: u64, lo: u64, hi: u64) -> f32 {
    let span = hi.saturating_sub(lo).max(1) as f32;
    plot.left() + (day.saturating_sub(lo) as f32 / span) * plot.width()
}

/// # Draw Day Axis
///
/// Writes day numbers under `plot`: the first day, the last, and up to
/// three between them, placed by day so a late-starting series lines up.
fn draw_day_axis(painter: &egui::Painter, plot: egui::Rect, lo: u64, hi: u64) {
    let ticks = if hi > lo { 4 } else { 0 };
    for k in 0..=ticks {
        let day = if ticks == 0 { lo } else { lo + ((hi - lo) as f64 * k as f64 / ticks as f64).round() as u64 };
        painter.text(
            egui::pos2(day_x(plot, day, lo, hi), plot.bottom() + 2.0),
            egui::Align2::CENTER_TOP,
            format!("{}", day),
            egui::FontId::proportional(9.0),
            egui::Color32::from_gray(180),
        );
    }
}

/// # Draw Zero Line
///
/// Draws a brighter line at zero when the y range `min_v` to `min_v + span`
/// goes below it, so negative values read as negative.
fn draw_zero_line(painter: &egui::Painter, plot: egui::Rect, min_v: f64, span: f64) {
    if min_v >= 0.0 {
        return;
    }
    let y = plot.bottom() - ((0.0 - min_v) as f32 / span as f32) * plot.height();
    painter.line_segment(
        [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
        egui::Stroke::new(1.0, egui::Color32::from_gray(120)),
    );
}

fn chart_guides(painter: &egui::Painter, plot: egui::Rect, min_v: f64, max_v: f64, days: &[u64]) {
    let span = (max_v - min_v).max(0.01);
    for step in 0..=2 {
        let t = step as f32 / 2.0;
        let y = plot.bottom() - t * plot.height();
        let val = min_v + span * t as f64;
        painter.line_segment(
            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
            egui::Stroke::new(1.0, egui::Color32::from_gray(50)),
        );
        painter.text(
            egui::pos2(plot.left() - 3.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{:.2}", val),
            egui::FontId::proportional(9.0),
            egui::Color32::from_gray(180),
        );
    }
    let n = days.len().max(2) as f32;
    let last = days.len().saturating_sub(1);
    for (k, day) in days.iter().enumerate() {
        if k % 10 != 0 && k != last {
            continue;
        }
        let x = plot.left() + (k as f32 / (n - 1.0)) * plot.width();
        painter.text(
            egui::pos2(x, plot.bottom() + 1.0),
            egui::Align2::CENTER_TOP,
            format!("{}", day),
            egui::FontId::proportional(9.0),
            egui::Color32::from_gray(180),
        );
    }
}

fn draw_series<T>(
    ui: &mut egui::Ui,
    title: &str,
    size: egui::Vec2,
    hist: &VecDeque<T>,
    value: impl Fn(&T) -> f64,
    day_of: impl Fn(&T) -> u64,
    color: egui::Color32,
) {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(12.0), egui::Color32::WHITE);
    if hist.is_empty() { return; }
    let vals: Vec<f64> = hist.iter().map(|d| value(d)).collect();
    let days: Vec<u64> = hist.iter().map(|d| day_of(d)).collect();
    let max_v = vals.iter().copied().fold(0.01, f64::max);
    let min_v = vals.iter().copied().fold(0.0, f64::min);
    let span = (max_v - min_v).max(0.01);
    let plot = egui::Rect::from_min_max(rect.left_top() + egui::vec2(36.0, 20.0), rect.right_bottom() - egui::vec2(6.0, 16.0));
    chart_guides(&painter, plot, min_v, max_v, &days);
    let n = vals.len().max(2) as f32;
    let points: Vec<egui::Pos2> = vals.iter().enumerate().map(|(k, v)| {
        let x = plot.left() + (k as f32 / (n - 1.0)) * plot.width();
        let y = plot.bottom() - ((*v - min_v) as f32 / span as f32) * plot.height();
        egui::pos2(x, y)
    }).collect();
    if points.len() >= 2 {
        painter.add(egui::Shape::line(points, egui::Stroke::new(2.0, color)));
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let idx = (((pointer.x - plot.left()) / plot.width()) * (n - 1.0)).round() as usize;
            let idx = idx.min(vals.len().saturating_sub(1));
            painter.line_segment(
                [egui::pos2(pointer.x, plot.top()), egui::pos2(pointer.x, plot.bottom())],
                egui::Stroke::new(1.0, egui::Color32::from_gray(140)),
            );
            painter.text(
                pointer + egui::vec2(8.0, -12.0),
                egui::Align2::LEFT_BOTTOM,
                format!("{:.4}", vals[idx]),
                egui::FontId::proportional(11.0),
                egui::Color32::WHITE,
            );
        }
    }
}

fn tier_fills(pop: &simpler_economy::game::pop::Pop) -> (f64, f64, f64) {
    let mut out = [0.0; 3];
    for (tier, desires) in pop.desires.iter().enumerate().take(3) {
        if desires.is_empty() { continue; }
        let mut sum = 0.0;
        for desire in desires {
            let filled: f64 = desire.last_fill.iter().map(|(good, units)| {
                let eff = desire.target.iter().find(|t| t.good == *good).map(|t| t.efficiency).unwrap_or(1.0);
                units * eff
            }).sum();
            let pct = if desire.amount > 0.0 { (filled / desire.amount).min(1.5) } else { 0.0 };
            sum += pct;
        }
        out[tier] = sum / desires.len() as f64;
    }
    (out[0], out[1], out[2])
}

fn draw_sol_stack(ui: &mut egui::Ui, hist: &VecDeque<PopDay>, size: egui::Vec2) {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, "SOL", egui::FontId::proportional(12.0), egui::Color32::WHITE);
    if hist.len() < 2 { return; }
    let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
    let plot = egui::Rect::from_min_max(rect.left_top() + egui::vec2(36.0, 20.0), rect.right_bottom() - egui::vec2(6.0, 16.0));
    chart_guides(&painter, plot, 0.0, 3.0, &days);
    let n = hist.len() as f32;
    let days: Vec<_> = hist.iter().collect();
    let colors = [
        egui::Color32::from_rgb(70, 140, 220),
        egui::Color32::from_rgb(80, 180, 90),
        egui::Color32::from_rgb(210, 170, 60),
    ];
    for k in 0..days.len().saturating_sub(1) {
        let x0 = plot.left() + (k as f32 / (n - 1.0)) * plot.width();
        let x1 = plot.left() + ((k + 1) as f32 / (n - 1.0)) * plot.width();
        let a = [days[k].basic, days[k].common, days[k].luxury];
        let b = [days[k + 1].basic, days[k + 1].common, days[k + 1].luxury];
        let mut base0 = 0.0;
        let mut base1 = 0.0;
        for i in 0..3 {
            let y0a = plot.bottom() - (base0 as f32 / 3.0) * plot.height();
            let y1a = plot.bottom() - (base1 as f32 / 3.0) * plot.height();
            base0 += a[i];
            base1 += b[i];
            let y0b = plot.bottom() - (base0 as f32 / 3.0) * plot.height();
            let y1b = plot.bottom() - (base1 as f32 / 3.0) * plot.height();
            painter.add(egui::Shape::convex_polygon(
                vec![egui::pos2(x0, y0a), egui::pos2(x1, y1a), egui::pos2(x1, y1b), egui::pos2(x0, y0b)],
                colors[i],
                egui::Stroke::NONE,
            ));
        }
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let idx = (((pointer.x - plot.left()) / plot.width()) * (n - 1.0)).round() as usize;
            let idx = idx.min(days.len().saturating_sub(1));
            let d = days[idx];
            painter.line_segment([egui::pos2(pointer.x, plot.top()), egui::pos2(pointer.x, plot.bottom())], egui::Stroke::new(1.0, egui::Color32::from_gray(140)));
            let lines = [
                format!("SOL {:.2}", d.sol),
                format!("Basic {:.0}%", d.basic * 100.0),
                format!("Common {:.0}%", d.common * 100.0),
                format!("Luxury {:.0}%", d.luxury * 100.0),
            ];
            for (i, line) in lines.iter().enumerate() {
                painter.text(pointer + egui::vec2(8.0, -14.0 * (lines.len() - i) as f32), egui::Align2::LEFT_BOTTOM, line, egui::FontId::proportional(11.0), egui::Color32::WHITE);
            }
        }
    }
}

fn draw_time_stack(ui: &mut egui::Ui, hist: &VecDeque<PopDay>, size: egui::Vec2) {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, "Time", egui::FontId::proportional(12.0), egui::Color32::WHITE);
    if hist.len() < 2 { return; }
    let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
    let plot = egui::Rect::from_min_max(rect.left_top() + egui::vec2(36.0, 20.0), rect.right_bottom() - egui::vec2(6.0, 16.0));
    chart_guides(&painter, plot, 0.0, 1.0, &days);
    let n = hist.len() as f32;
    let days: Vec<_> = hist.iter().collect();
    for k in 0..days.len().saturating_sub(1) {
        let x0 = plot.left() + (k as f32 / (n - 1.0)) * plot.width();
        let x1 = plot.left() + ((k + 1) as f32 / (n - 1.0)) * plot.width();
        let bands = [
            (days[k].subsistence_pct, days[k + 1].subsistence_pct, egui::Color32::from_rgba_unmultiplied(80, 200, 120, 160)),
            (days[k].craft_pct, days[k + 1].craft_pct, egui::Color32::from_rgba_unmultiplied(220, 180, 60, 160)),
            (days[k].labor_pct, days[k + 1].labor_pct, egui::Color32::from_rgba_unmultiplied(80, 160, 255, 160)),
        ];
        let mut base0 = 0.0_f64;
        let mut base1 = 0.0_f64;
        for (a, b, color) in bands {
            let y0a = plot.bottom() - (base0 as f32) * plot.height();
            let y1a = plot.bottom() - (base1 as f32) * plot.height();
            base0 += a;
            base1 += b;
            let y0b = plot.bottom() - (base0 as f32) * plot.height();
            let y1b = plot.bottom() - (base1 as f32) * plot.height();
            painter.add(egui::Shape::convex_polygon(
                vec![egui::pos2(x0, y0a), egui::pos2(x1, y1a), egui::pos2(x1, y1b), egui::pos2(x0, y0b)],
                color,
                egui::Stroke::NONE,
            ));
        }
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let idx = (((pointer.x - plot.left()) / plot.width()) * (n - 1.0)).round() as usize;
            let idx = idx.min(days.len().saturating_sub(1));
            let d = days[idx];
            painter.line_segment([egui::pos2(pointer.x, plot.top()), egui::pos2(pointer.x, plot.bottom())], egui::Stroke::new(1.0, egui::Color32::from_gray(140)));
            painter.text(pointer + egui::vec2(8.0, -12.0), egui::Align2::LEFT_BOTTOM, format!("Sub {:.0}%  Craft {:.0}%  Labor {:.0}%", d.subsistence_pct * 100.0, d.craft_pct * 100.0, d.labor_pct * 100.0), egui::FontId::proportional(11.0), egui::Color32::WHITE);
        }
    }
}

fn draw_pop_budget(ui: &mut egui::Ui, hist: &VecDeque<PopDay>, size: egui::Vec2) {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, "Budget", egui::FontId::proportional(12.0), egui::Color32::WHITE);
    if hist.len() < 2 { return; }
    let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
    let max_v = hist.iter().map(|d| d.income.max(d.subsistence_income).max(d.savings).max(d.expenses)).fold(0.01, f64::max);
    let plot = egui::Rect::from_min_max(rect.left_top() + egui::vec2(36.0, 20.0), rect.right_bottom() - egui::vec2(6.0, 16.0));
    chart_guides(&painter, plot, -max_v, max_v, &days);
    let mid = (plot.top() + plot.bottom()) * 0.5;
    painter.line_segment([egui::pos2(plot.left(), mid), egui::pos2(plot.right(), mid)], egui::Stroke::new(1.0, egui::Color32::from_gray(100)));
    let n = hist.len() as f32;
    let days: Vec<_> = hist.iter().collect();
    let y_up = |v: f64| mid - (v / max_v) as f32 * (mid - plot.top());
    let y_dn = |v: f64| mid + (v / max_v) as f32 * (plot.bottom() - mid);
    for k in 0..days.len().saturating_sub(1) {
        let x0 = plot.left() + (k as f32 / (n - 1.0)) * plot.width();
        let x1 = plot.left() + ((k + 1) as f32 / (n - 1.0)) * plot.width();
        // expenses below
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, mid), egui::pos2(x1, mid), egui::pos2(x1, y_dn(days[k + 1].expenses)), egui::pos2(x0, y_dn(days[k].expenses))],
            egui::Color32::from_rgba_unmultiplied(255, 120, 80, 140),
            egui::Stroke::NONE,
        ));
        // income, then subsistence, then savings stacked above
        let stack = [
            (days[k].income, days[k + 1].income, egui::Color32::from_rgba_unmultiplied(80, 200, 120, 140)),
            (days[k].subsistence_income, days[k + 1].subsistence_income, egui::Color32::from_rgba_unmultiplied(80, 160, 255, 140)),
            (days[k].savings, days[k + 1].savings, egui::Color32::from_rgba_unmultiplied(220, 180, 60, 120)),
        ];
        let mut b0 = 0.0;
        let mut b1 = 0.0;
        for (a, b, color) in stack {
            let y0a = y_up(b0);
            let y1a = y_up(b1);
            b0 += a;
            b1 += b;
            painter.add(egui::Shape::convex_polygon(
                vec![egui::pos2(x0, y0a), egui::pos2(x1, y1a), egui::pos2(x1, y_up(b1)), egui::pos2(x0, y_up(b0))],
                color,
                egui::Stroke::NONE,
            ));
        }
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let idx = (((pointer.x - plot.left()) / plot.width()) * (n - 1.0)).round() as usize;
            let idx = idx.min(days.len().saturating_sub(1));
            let d = days[idx];
            painter.line_segment([egui::pos2(pointer.x, plot.top()), egui::pos2(pointer.x, plot.bottom())], egui::Stroke::new(1.0, egui::Color32::from_gray(140)));
            let lines = [
                format!("Income {:.2}", d.income),
                format!("Subsistence {:.2}", d.subsistence_income),
                format!("Savings {:.2}", d.savings),
                format!("Expenses {:.2}", d.expenses),
            ];
            for (i, line) in lines.iter().enumerate() {
                painter.text(pointer + egui::vec2(8.0, -14.0 * (lines.len() - i) as f32), egui::Align2::LEFT_BOTTOM, line, egui::FontId::proportional(11.0), egui::Color32::WHITE);
            }
        }
    }
}

fn draw_firm_budget(ui: &mut egui::Ui, hist: &VecDeque<FirmDay>, size: egui::Vec2) {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, "Budget", egui::FontId::proportional(12.0), egui::Color32::WHITE);
    if hist.len() < 2 { return; }
    let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
    let max_v = hist.iter().map(|d| d.income.max(d.savings).max(d.expenses)).fold(0.01, f64::max);
    let plot = egui::Rect::from_min_max(rect.left_top() + egui::vec2(36.0, 20.0), rect.right_bottom() - egui::vec2(6.0, 16.0));
    chart_guides(&painter, plot, -max_v, max_v, &days);
    let mid = (plot.top() + plot.bottom()) * 0.5;
    painter.line_segment([egui::pos2(plot.left(), mid), egui::pos2(plot.right(), mid)], egui::Stroke::new(1.0, egui::Color32::from_gray(100)));
    let n = hist.len() as f32;
    let days: Vec<_> = hist.iter().collect();
    let y_up = |v: f64| mid - (v / max_v) as f32 * (mid - plot.top());
    let y_dn = |v: f64| mid + (v / max_v) as f32 * (plot.bottom() - mid);
    for k in 0..days.len().saturating_sub(1) {
        let x0 = plot.left() + (k as f32 / (n - 1.0)) * plot.width();
        let x1 = plot.left() + ((k + 1) as f32 / (n - 1.0)) * plot.width();
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, mid), egui::pos2(x1, mid), egui::pos2(x1, y_dn(days[k + 1].expenses)), egui::pos2(x0, y_dn(days[k].expenses))],
            egui::Color32::from_rgba_unmultiplied(255, 120, 80, 140),
            egui::Stroke::NONE,
        ));
        let stack = [
            (days[k].income, days[k + 1].income, egui::Color32::from_rgba_unmultiplied(80, 200, 120, 140)),
            (days[k].savings, days[k + 1].savings, egui::Color32::from_rgba_unmultiplied(220, 180, 60, 120)),
        ];
        let mut b0 = 0.0;
        let mut b1 = 0.0;
        for (a, b, color) in stack {
            let y0a = y_up(b0);
            let y1a = y_up(b1);
            b0 += a;
            b1 += b;
            painter.add(egui::Shape::convex_polygon(
                vec![egui::pos2(x0, y0a), egui::pos2(x1, y1a), egui::pos2(x1, y_up(b1)), egui::pos2(x0, y_up(b0))],
                color,
                egui::Stroke::NONE,
            ));
        }
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let idx = (((pointer.x - plot.left()) / plot.width()) * (n - 1.0)).round() as usize;
            let idx = idx.min(days.len().saturating_sub(1));
            let d = days[idx];
            painter.line_segment([egui::pos2(pointer.x, plot.top()), egui::pos2(pointer.x, plot.bottom())], egui::Stroke::new(1.0, egui::Color32::from_gray(140)));
            let lines = [
                format!("Income {:.2}", d.income),
                format!("Wealth {:.2}", d.savings),
                format!("Expenses {:.2}", d.expenses),
            ];
            for (i, line) in lines.iter().enumerate() {
                painter.text(pointer + egui::vec2(8.0, -14.0 * (lines.len() - i) as f32), egui::Align2::LEFT_BOTTOM, line, egui::FontId::proportional(11.0), egui::Color32::WHITE);
            }
        }
    }
}

fn draw_actor_chart(
    ui: &mut egui::Ui,
    title: &str,
    size: egui::Vec2,
    history: &HashMap<usize, VecDeque<PopDay>>,
    state: &PlayState,
    hide_dead: bool,
    hidden: &HashSet<usize>,
    value: impl Fn(&PopDay) -> f64,
) -> Option<ChartAction> {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::click());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(12.0), egui::Color32::WHITE);
    let mut series: Vec<(usize, Vec<(u64, f64)>)> = Vec::new();
    let mut max_v = 0.01_f64;
    let mut min_v = 0.0_f64;
    for (id, hist) in history {
        if hidden.contains(id) || (hide_dead && !state.actors.pops.contains_key(id)) || hist.is_empty() {
            continue;
        }
        let vals: Vec<(u64, f64)> = hist.iter().map(|d| (d.day, value(d))).collect();
        for (_, v) in &vals {
            max_v = max_v.max(*v);
            min_v = min_v.min(*v);
        }
        series.push((*id, vals));
    }
    if series.is_empty() { return None; }
    let span = (max_v - min_v).max(0.01);
    let plot = egui::Rect::from_min_max(rect.left_top() + egui::vec2(40.0, 20.0), rect.right_bottom() - egui::vec2(6.0, 16.0));
    for step in 0..=2 {
        let t = step as f32 / 2.0;
        let y = plot.bottom() - t * plot.height();
        let val = min_v + span * t as f64;
        painter.line_segment([egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)], egui::Stroke::new(1.0, egui::Color32::from_gray(50)));
        painter.text(egui::pos2(plot.left() - 3.0, y), egui::Align2::RIGHT_CENTER, format!("{:.3}", val), egui::FontId::proportional(9.0), egui::Color32::from_gray(180));
    }
    let (day_lo, day_hi) = series_day_range(&series);
    draw_day_axis(&painter, plot, day_lo, day_hi);
    draw_zero_line(&painter, plot, min_v, span);
    let mut drawn: Vec<(usize, Vec<egui::Pos2>, Vec<f64>)> = Vec::new();
    for (i, (id, vals)) in series.iter().enumerate() {
        let color = CHART_COLORS[i % CHART_COLORS.len()];
        let points: Vec<egui::Pos2> = vals.iter().map(|(day, v)| {
            let x = day_x(plot, *day, day_lo, day_hi);
            let y = plot.bottom() - ((*v - min_v) as f32 / span as f32) * plot.height();
            egui::pos2(x, y)
        }).collect();
        let raw: Vec<f64> = vals.iter().map(|(_, v)| *v).collect();
        if points.len() >= 2 {
            painter.add(egui::Shape::line(points.clone(), egui::Stroke::new(1.5, color)));
        }
        drawn.push((*id, points, raw));
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let mut best: Option<(usize, f64, f32)> = None;
            for (id, points, raw) in &drawn {
                for (k, p) in points.iter().enumerate() {
                    let d = pointer.distance(*p);
                    if d < 12.0 && best.map(|(_, _, bd)| d < bd).unwrap_or(true) {
                        best = Some((*id, raw[k], d));
                    }
                }
            }
            if let Some((id, val, _)) = best {
                painter.text(pointer + egui::vec2(8.0, -12.0), egui::Align2::LEFT_BOTTOM, format!("Pop {}: {:.4}", id, val), egui::FontId::proportional(11.0), egui::Color32::WHITE);
            }
        }
    }
    if let Some(pointer) = response.interact_pointer_pos() {
        let mut best: Option<(usize, f32)> = None;
        for (id, points, _) in &drawn {
            for p in points {
                let d = pointer.distance(*p);
                if d < 14.0 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                    best = Some((*id, d));
                }
            }
        }
        if let Some((id, _)) = best {
            if response.secondary_clicked() {
                return Some(ChartAction::Hide(id));
            }
            if response.clicked() {
                return Some(ChartAction::Select(id));
            }
        }
    }
    None
}
fn draw_firm_chart(
    ui: &mut egui::Ui,
    title: &str,
    size: egui::Vec2,
    history: &HashMap<usize, VecDeque<FirmDay>>,
    state: &PlayState,
    hide_dead: bool,
    hidden: &HashSet<usize>,
    value: impl Fn(&FirmDay) -> f64,
) -> Option<ChartAction> {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::click());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(12.0), egui::Color32::WHITE);
    let mut series: Vec<(usize, Vec<(u64, f64)>)> = Vec::new();
    let mut max_v = 0.01_f64;
    let mut min_v = 0.0_f64;
    for (id, hist) in history {
        if hidden.contains(id) || (hide_dead && state.actors.firms.get(id).is_some_and(|f| f.dead)) || hist.is_empty() {
            continue;
        }
        let vals: Vec<(u64, f64)> = hist.iter().map(|d| (d.day, value(d))).collect();
        for (_, v) in &vals {
            max_v = max_v.max(*v);
            min_v = min_v.min(*v);
        }
        series.push((*id, vals));
    }
    if series.is_empty() { return None; }
    let span = (max_v - min_v).max(0.01);
    let plot = egui::Rect::from_min_max(rect.left_top() + egui::vec2(40.0, 20.0), rect.right_bottom() - egui::vec2(6.0, 16.0));
    for step in 0..=2 {
        let t = step as f32 / 2.0;
        let y = plot.bottom() - t * plot.height();
        let val = min_v + span * t as f64;
        painter.line_segment([egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)], egui::Stroke::new(1.0, egui::Color32::from_gray(50)));
        painter.text(egui::pos2(plot.left() - 3.0, y), egui::Align2::RIGHT_CENTER, format!("{:.3}", val), egui::FontId::proportional(9.0), egui::Color32::from_gray(180));
    }
    let (day_lo, day_hi) = series_day_range(&series);
    draw_day_axis(&painter, plot, day_lo, day_hi);
    draw_zero_line(&painter, plot, min_v, span);
    let mut drawn: Vec<(usize, Vec<egui::Pos2>, Vec<f64>)> = Vec::new();
    for (i, (id, vals)) in series.iter().enumerate() {
        let color = CHART_COLORS[i % CHART_COLORS.len()];
        let points: Vec<egui::Pos2> = vals.iter().map(|(day, v)| {
            let x = day_x(plot, *day, day_lo, day_hi);
            let y = plot.bottom() - ((*v - min_v) as f32 / span as f32) * plot.height();
            egui::pos2(x, y)
        }).collect();
        let raw: Vec<f64> = vals.iter().map(|(_, v)| *v).collect();
        if points.len() >= 2 {
            painter.add(egui::Shape::line(points.clone(), egui::Stroke::new(1.5, color)));
        }
        drawn.push((*id, points, raw));
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let mut best: Option<(usize, f64, f32)> = None;
            for (id, points, raw) in &drawn {
                for (k, p) in points.iter().enumerate() {
                    let d = pointer.distance(*p);
                    if d < 12.0 && best.map(|(_, _, bd)| d < bd).unwrap_or(true) {
                        best = Some((*id, raw[k], d));
                    }
                }
            }
            if let Some((id, val, _)) = best {
                painter.text(pointer + egui::vec2(8.0, -12.0), egui::Align2::LEFT_BOTTOM, format!("Firm {}: {:.4}", id, val), egui::FontId::proportional(11.0), egui::Color32::WHITE);
            }
        }
    }
    if let Some(pointer) = response.interact_pointer_pos() {
        let mut best: Option<(usize, f32)> = None;
        for (id, points, _) in &drawn {
            for p in points {
                let d = pointer.distance(*p);
                if d < 14.0 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                    best = Some((*id, d));
                }
            }
        }
        if let Some((id, _)) = best {
            if response.secondary_clicked() {
                return Some(ChartAction::Hide(id));
            }
            if response.clicked() {
                return Some(ChartAction::Select(id));
            }
        }
    }
    None
}

fn draw_single(
    ui: &mut egui::Ui,
    title: &str,
    hist: &VecDeque<GoodDay>,
    size: egui::Vec2,
    value: impl Fn(&GoodDay) -> f64,
    color: egui::Color32,
) {
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    painter.text(rect.left_top() + egui::vec2(6.0, 4.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(12.0), egui::Color32::WHITE);
    if hist.is_empty() {
        return;
    }
    let vals: Vec<(u64, f64)> = hist.iter().map(|d| (d.day, value(d))).collect();
    let max_v = vals.iter().map(|(_, v)| *v).fold(0.01, f64::max);
    let min_v = vals.iter().map(|(_, v)| *v).fold(0.0, f64::min);
    let span = (max_v - min_v).max(0.01);
    let plot = egui::Rect::from_min_max(
        rect.left_top() + egui::vec2(36.0, 22.0),
        rect.right_bottom() - egui::vec2(8.0, 18.0),
    );
    for step in 0..=3 {
        let t = step as f32 / 3.0;
        let y = plot.bottom() - t * plot.height();
        let val = min_v + span * t as f64;
        painter.line_segment(
            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
            egui::Stroke::new(1.0, egui::Color32::from_gray(50)),
        );
        let fmt = if title == "Price" { format!("{:.4}", val) } else { format!("{:.1}", val) };
        painter.text(
            egui::pos2(plot.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            fmt,
            egui::FontId::proportional(9.0),
            egui::Color32::from_gray(180),
        );
    }
    let (day_lo, day_hi) = (vals[0].0, vals[vals.len() - 1].0);
    draw_day_axis(&painter, plot, day_lo, day_hi);
    draw_zero_line(&painter, plot, min_v, span);
    let points: Vec<egui::Pos2> = vals.iter().map(|(day, v)| {
        let x = day_x(plot, *day, day_lo, day_hi);
        let y = plot.bottom() - ((*v - min_v) as f32 / span as f32) * plot.height();
        egui::pos2(x, y)
    }).collect();
    if points.len() >= 2 {
        painter.add(egui::Shape::line(points, egui::Stroke::new(2.0, color)));
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            // Nearest recorded day to the pointer
            let (day, val) = *vals.iter()
                .min_by(|a, b| {
                    let da = (day_x(plot, a.0, day_lo, day_hi) - pointer.x).abs();
                    let db = (day_x(plot, b.0, day_lo, day_hi) - pointer.x).abs();
                    da.total_cmp(&db)
                })
                .expect("history is not empty");
            painter.line_segment(
                [egui::pos2(pointer.x, plot.top()), egui::pos2(pointer.x, plot.bottom())],
                egui::Stroke::new(1.0, egui::Color32::from_gray(140)),
            );
            painter.text(
                pointer + egui::vec2(8.0, -12.0),
                egui::Align2::LEFT_BOTTOM,
                format!("Day {}  {:.4}", day, val),
                egui::FontId::proportional(11.0),
                egui::Color32::WHITE,
            );
        }
    }
}

fn draw_stacked<T>(
    ui: &mut egui::Ui,
    title: &str,
    hist: &VecDeque<T>,
    size: egui::Vec2,
    day_of: impl Fn(&T) -> u64,
    pop: impl Fn(&T) -> f64,
    firm: impl Fn(&T) -> f64,
) {
    ui.horizontal(|ui| {
        ui.label(title);
        ui.colored_label(egui::Color32::from_rgb(80, 140, 255), "pop");
        ui.colored_label(egui::Color32::from_rgb(80, 200, 120), "firm");
    });
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    if hist.is_empty() {
        return;
    }
    let pops: Vec<f64> = hist.iter().map(|d| pop(d)).collect();
    let firms: Vec<f64> = hist.iter().map(|d| firm(d)).collect();
    let totals: Vec<f64> = pops.iter().zip(firms.iter()).map(|(p, f)| p + f).collect();
    let max_v = totals.iter().copied().fold(0.01, f64::max);
    let plot = egui::Rect::from_min_max(
        rect.left_top() + egui::vec2(36.0, 22.0),
        rect.right_bottom() - egui::vec2(8.0, 18.0),
    );
    for step in 0..=3 {
        let t = step as f32 / 3.0;
        let y = plot.bottom() - t * plot.height();
        painter.line_segment(
            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
            egui::Stroke::new(1.0, egui::Color32::from_gray(50)),
        );
        painter.text(
            egui::pos2(plot.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{:.1}", max_v * t as f64),
            egui::FontId::proportional(9.0),
            egui::Color32::from_gray(180),
        );
    }
    let days: Vec<u64> = hist.iter().map(|d| day_of(d)).collect();
    let (day_lo, day_hi) = (days[0], days[days.len() - 1]);
    draw_day_axis(&painter, plot, day_lo, day_hi);
    let x_of = |k: usize| day_x(plot, days[k], day_lo, day_hi);
    let y_of = |v: f64| plot.bottom() - (v as f32 / max_v as f32) * plot.height();
    let pop_color = egui::Color32::from_rgba_unmultiplied(80, 140, 255, 180);
    let firm_color = egui::Color32::from_rgba_unmultiplied(80, 200, 120, 180);
    for k in 0..totals.len().saturating_sub(1) {
        let x0 = x_of(k);
        let x1 = x_of(k + 1);
        // pops on the bottom
        let p0 = y_of(pops[k]);
        let p1 = y_of(pops[k + 1]);
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, plot.bottom()), egui::pos2(x1, plot.bottom()), egui::pos2(x1, p1), egui::pos2(x0, p0)],
            pop_color,
            egui::Stroke::NONE,
        ));
        // firms stacked on top of pops
        let f0 = y_of(pops[k] + firms[k]);
        let f1 = y_of(pops[k + 1] + firms[k + 1]);
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, p0), egui::pos2(x1, p1), egui::pos2(x1, f1), egui::pos2(x0, f0)],
            firm_color,
            egui::Stroke::NONE,
        ));
    }
}

fn draw_stacked_agg(
    ui: &mut egui::Ui, hist: &VecDeque<AggDay>, size: egui::Vec2,
    pop: impl Fn(&AggDay) -> f64, firm: impl Fn(&AggDay) -> f64, _unused: bool,
) {
    paint_stacks(ui, hist, size, &pop, &firm, None, None);
}

fn draw_double_agg(
    ui: &mut egui::Ui, hist: &VecDeque<AggDay>, size: egui::Vec2,
    pop_up: impl Fn(&AggDay) -> f64, firm_up: impl Fn(&AggDay) -> f64,
    pop_dn: impl Fn(&AggDay) -> f64, firm_dn: impl Fn(&AggDay) -> f64,
) {
    paint_stacks(ui, hist, size, &pop_up, &firm_up, Some(&pop_dn), Some(&firm_dn));
}

fn paint_stacks(
    ui: &mut egui::Ui, hist: &VecDeque<AggDay>, size: egui::Vec2,
    pop_up: &dyn Fn(&AggDay) -> f64, firm_up: &dyn Fn(&AggDay) -> f64,
    pop_dn: Option<&dyn Fn(&AggDay) -> f64>, firm_dn: Option<&dyn Fn(&AggDay) -> f64>,
) {
    ui.horizontal(|ui| {
        ui.colored_label(egui::Color32::from_rgb(80, 140, 255), "pop");
        ui.colored_label(egui::Color32::from_rgb(80, 200, 120), "firm");
        if pop_dn.is_some() {
            ui.colored_label(egui::Color32::from_rgb(230, 150, 60), "used pop");
            ui.colored_label(egui::Color32::from_rgb(200, 90, 160), "used firm");
        }
    });
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    if hist.is_empty() {
        return;
    }
    let pop_u: Vec<f64> = hist.iter().map(|d| pop_up(d)).collect();
    let firm_u: Vec<f64> = hist.iter().map(|d| firm_up(d)).collect();
    let pop_d: Vec<f64> = pop_dn.map(|f| hist.iter().map(|d| f(d)).collect()).unwrap_or_default();
    let firm_d: Vec<f64> = firm_dn.map(|f| hist.iter().map(|d| f(d)).collect()).unwrap_or_default();
    let max_up = pop_u.iter().zip(firm_u.iter()).map(|(p, f)| p + f).fold(0.01, f64::max);
    let max_dn = pop_d.iter().zip(firm_d.iter()).map(|(p, f)| p + f).fold(0.01, f64::max);
    let split = pop_dn.is_some();
    let plot = egui::Rect::from_min_max(
        rect.left_top() + egui::vec2(48.0, 18.0),
        rect.right_bottom() - egui::vec2(8.0, 16.0),
    );
    let mid = if split { (plot.top() + plot.bottom()) * 0.5 } else { plot.bottom() };
    let pop_color = egui::Color32::from_rgba_unmultiplied(80, 140, 255, 180);
    let firm_color = egui::Color32::from_rgba_unmultiplied(80, 200, 120, 180);
    // Consumed side uses warmer colors so it does not blend into produced.
    let pop_dn_color = egui::Color32::from_rgba_unmultiplied(230, 150, 60, 180);
    let firm_dn_color = egui::Color32::from_rgba_unmultiplied(200, 90, 160, 180);
    let n = hist.len().max(2) as f32;
    let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
    let x_of = |k: usize| plot.left() + (k as f32 / (n - 1.0)) * plot.width();
    let y_up = |v: f64| {
        let span = if split { mid - plot.top() } else { plot.height() };
        mid - (v as f32 / max_up as f32) * span
    };
    let y_dn = |v: f64| mid + (v as f32 / max_dn as f32) * (plot.bottom() - mid);
    // axis guides and day markers
    for step in 0..=2 {
        let t = step as f32 / 2.0;
        let y = if split { mid - t * (mid - plot.top()) } else { plot.bottom() - t * plot.height() };
        painter.line_segment([egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)], egui::Stroke::new(1.0, egui::Color32::from_gray(50)));
        painter.text(egui::pos2(plot.left() - 3.0, y), egui::Align2::RIGHT_CENTER, format!("{:.0}", max_up * t as f64), egui::FontId::proportional(9.0), egui::Color32::from_gray(180));
        if split && step > 0 {
            let yd = mid + t * (plot.bottom() - mid);
            painter.line_segment([egui::pos2(plot.left(), yd), egui::pos2(plot.right(), yd)], egui::Stroke::new(1.0, egui::Color32::from_gray(50)));
            painter.text(egui::pos2(plot.left() - 3.0, yd), egui::Align2::RIGHT_CENTER, format!("-{:.0}", max_dn * t as f64), egui::FontId::proportional(9.0), egui::Color32::from_gray(180));
        }
    }
    let last = days.len().saturating_sub(1);
    for (k, day) in days.iter().enumerate() {
        if k % 10 != 0 && k != last { continue; }
        painter.text(egui::pos2(x_of(k), plot.bottom() + 1.0), egui::Align2::CENTER_TOP, format!("{}", day), egui::FontId::proportional(9.0), egui::Color32::from_gray(180));
    }
    if split {
        painter.line_segment([egui::pos2(plot.left(), mid), egui::pos2(plot.right(), mid)], egui::Stroke::new(1.0, egui::Color32::from_gray(100)));
    }
    for k in 0..pop_u.len().saturating_sub(1) {
        let (x0, x1) = (x_of(k), x_of(k + 1));
        let (p0, p1) = (y_up(pop_u[k]), y_up(pop_u[k + 1]));
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, mid), egui::pos2(x1, mid), egui::pos2(x1, p1), egui::pos2(x0, p0)],
            pop_color, egui::Stroke::NONE,
        ));
        let (f0, f1) = (y_up(pop_u[k] + firm_u[k]), y_up(pop_u[k + 1] + firm_u[k + 1]));
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, p0), egui::pos2(x1, p1), egui::pos2(x1, f1), egui::pos2(x0, f0)],
            firm_color, egui::Stroke::NONE,
        ));
        if split && k < pop_d.len().saturating_sub(1) {
            let (d0, d1) = (y_dn(pop_d[k]), y_dn(pop_d[k + 1]));
            painter.add(egui::Shape::convex_polygon(
                vec![egui::pos2(x0, mid), egui::pos2(x1, mid), egui::pos2(x1, d1), egui::pos2(x0, d0)],
                pop_dn_color, egui::Stroke::NONE,
            ));
            let (e0, e1) = (y_dn(pop_d[k] + firm_d[k]), y_dn(pop_d[k + 1] + firm_d[k + 1]));
            painter.add(egui::Shape::convex_polygon(
                vec![egui::pos2(x0, d0), egui::pos2(x1, d1), egui::pos2(x1, e1), egui::pos2(x0, e0)],
                firm_dn_color, egui::Stroke::NONE,
            ));
        }
    }
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let k = (((pointer.x - plot.left()) / plot.width()) * (n - 1.0)).round() as usize;
            if k < pop_u.len() {
                let tip = if split && k < pop_d.len() {
                    format!("day {}\npop {:.0}  firm {:.0}\nused pop {:.0}  firm {:.0}", days[k], pop_u[k], firm_u[k], pop_d[k], firm_d[k])
                } else {
                    format!("day {}\npop {:.0}  firm {:.0}", days[k], pop_u[k], firm_u[k])
                };
                painter.text(pointer + egui::vec2(8.0, -14.0), egui::Align2::LEFT_BOTTOM, tip, egui::FontId::proportional(11.0), egui::Color32::WHITE);
                painter.circle_filled(egui::pos2(x_of(k), y_up(pop_u[k] + firm_u[k])), 3.0, egui::Color32::WHITE);
            }
        }
    }
}

fn draw_exchange(ui: &mut egui::Ui, hist: &VecDeque<GoodDay>, size: egui::Vec2) {
    ui.horizontal(|ui| {
        ui.label("Market exchange");
        ui.colored_label(egui::Color32::from_rgb(80, 160, 255), "unused");
        ui.colored_label(egui::Color32::from_rgb(80, 200, 120), "traded");
        ui.colored_label(egui::Color32::from_rgb(255, 120, 80), "unmet");
    });
    let (response, painter) = ui.allocate_painter(size, egui::Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 4.0, egui::Color32::from_gray(24));
    painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, egui::Color32::from_gray(60)), egui::StrokeKind::Inside);
    if hist.is_empty() {
        return;
    }
    let supply: Vec<f64> = hist.iter().map(|d| d.supply).collect();
    let demand: Vec<f64> = hist.iter().map(|d| d.demand).collect();
    let trade: Vec<f64> = hist.iter().map(|d| d.trade).collect();
    let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
    let plot = egui::Rect::from_min_max(
        rect.left_top() + egui::vec2(36.0, 22.0),
        rect.right_bottom() - egui::vec2(8.0, 18.0),
    );
    let n = supply.len().max(2) as f32;
    let last = days.len().saturating_sub(1);
    for (k, day) in days.iter().enumerate() {
        if k % 10 != 0 && k != last {
            continue;
        }
        let x = plot.left() + (k as f32 / (n - 1.0)) * plot.width();
        painter.text(
            egui::pos2(x, plot.bottom() + 2.0),
            egui::Align2::CENTER_TOP,
            format!("{}", day),
            egui::FontId::proportional(9.0),
            egui::Color32::from_gray(180),
        );
    }
    // Double-sided: unmet demand below the axis, traded then unused supply above
    let unmet: Vec<f64> = demand.iter().zip(trade.iter()).map(|(d, t)| (d - t).max(0.0)).collect();
    let unused: Vec<f64> = supply.iter().zip(trade.iter()).map(|(s, t)| (s - t).max(0.0)).collect();
    let above: Vec<f64> = trade.iter().zip(unused.iter()).map(|(t, u)| t + u).collect();
    let max_mag = above.iter().chain(unmet.iter()).copied().fold(0.01, f64::max);
    let mid = (plot.top() + plot.bottom()) * 0.5;
    // guide lines: positive above, negative (unmet) below
    for step in 1..=2 {
        let t = step as f32 / 2.0;
        let val = max_mag * t as f64;
        let y_up = mid - t * (mid - plot.top());
        let y_dn = mid + t * (plot.bottom() - mid);
        painter.line_segment([egui::pos2(plot.left(), y_up), egui::pos2(plot.right(), y_up)], egui::Stroke::new(1.0, egui::Color32::from_gray(50)));
        painter.line_segment([egui::pos2(plot.left(), y_dn), egui::pos2(plot.right(), y_dn)], egui::Stroke::new(1.0, egui::Color32::from_gray(50)));
        painter.text(egui::pos2(plot.left() - 4.0, y_up), egui::Align2::RIGHT_CENTER, format!("{:.1}", val), egui::FontId::proportional(9.0), egui::Color32::from_gray(180));
        painter.text(egui::pos2(plot.left() - 4.0, y_dn), egui::Align2::RIGHT_CENTER, format!("-{:.1}", val), egui::FontId::proportional(9.0), egui::Color32::from_gray(180));
    }
    painter.line_segment(
        [egui::pos2(plot.left(), mid), egui::pos2(plot.right(), mid)],
        egui::Stroke::new(1.0, egui::Color32::from_gray(100)),
    );
    let y_of = |v: f64, above_axis: bool| -> f32 {
        let frac = (v / max_mag) as f32;
        if above_axis {
            mid - frac * (mid - plot.top())
        } else {
            mid + frac * (plot.bottom() - mid)
        }
    };
    let x_of = |k: usize| -> f32 {
        plot.left() + (k as f32 / (n - 1.0)) * plot.width()
    };
    // fills as per-segment quads
    for k in 0..supply.len().saturating_sub(1) {
        let x0 = x_of(k);
        let x1 = x_of(k + 1);
        // unmet demand below
        let d0 = y_of(unmet[k], false);
        let d1 = y_of(unmet[k + 1], false);
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, mid), egui::pos2(x1, mid), egui::pos2(x1, d1), egui::pos2(x0, d0)],
            egui::Color32::from_rgba_unmultiplied(255, 120, 80, 90),
            egui::Stroke::NONE,
        ));
        // traded above
        let t0 = y_of(trade[k], true);
        let t1 = y_of(trade[k + 1], true);
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, mid), egui::pos2(x1, mid), egui::pos2(x1, t1), egui::pos2(x0, t0)],
            egui::Color32::from_rgba_unmultiplied(80, 200, 120, 100),
            egui::Stroke::NONE,
        ));
        // unused supply stacked on traded
        let u0 = y_of(above[k], true);
        let u1 = y_of(above[k + 1], true);
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(x0, t0), egui::pos2(x1, t1), egui::pos2(x1, u1), egui::pos2(x0, u0)],
            egui::Color32::from_rgba_unmultiplied(80, 160, 255, 90),
            egui::Stroke::NONE,
        ));
    }
    // lines
    let trade_pts: Vec<egui::Pos2> = trade.iter().enumerate().map(|(k, v)| egui::pos2(x_of(k), y_of(*v, true))).collect();
    let above_pts: Vec<egui::Pos2> = above.iter().enumerate().map(|(k, v)| egui::pos2(x_of(k), y_of(*v, true))).collect();
    let unmet_pts: Vec<egui::Pos2> = unmet.iter().enumerate().map(|(k, v)| egui::pos2(x_of(k), y_of(*v, false))).collect();
    if trade_pts.len() >= 2 {
        painter.add(egui::Shape::line(trade_pts, egui::Stroke::new(1.5, egui::Color32::from_rgb(80, 200, 120))));
        painter.add(egui::Shape::line(above_pts, egui::Stroke::new(1.5, egui::Color32::from_rgb(80, 160, 255))));
        painter.add(egui::Shape::line(unmet_pts, egui::Stroke::new(1.5, egui::Color32::from_rgb(255, 120, 80))));
    }

    // hover value
    if let Some(pointer) = response.hover_pos() {
        if plot.contains(pointer) {
            let idx = (((pointer.x - plot.left()) / plot.width()) * (n - 1.0)).round() as usize;
            let idx = idx.min(supply.len().saturating_sub(1));
            let tip = format!("T {:.1}  +S {:.1}  -D {:.1}", trade[idx], unused[idx], unmet[idx]);
            painter.line_segment(
                [egui::pos2(pointer.x, plot.top()), egui::pos2(pointer.x, plot.bottom())],
                egui::Stroke::new(1.0, egui::Color32::from_gray(140)),
            );
            painter.text(pointer + egui::vec2(8.0, -12.0), egui::Align2::LEFT_BOTTOM, tip, egui::FontId::proportional(11.0), egui::Color32::WHITE);
        }
    }
}

fn job_names(state: &PlayState, id: usize) -> (String, String) {
    let Some(pop) = state.actors.pops.get(&id) else {
        return ("—".into(), "—".into());
    };
    let mut craft = "—".to_string();
    let mut labor = "—".to_string();
    for line in &pop.job.lines {
        if line.process == 0 && line.completed == 0.0 && line.target.is_none() {
            continue;
        }
        let Some(proc) = state.factuals.get_process(line.process) else { continue; };
        if proc.is_labor() && labor == "—" {
            labor = proc.name.clone();
        } else if proc.is_craft() && craft == "—" {
            craft = proc.name.clone();
        }
    }
    (craft, labor)
}

fn event_label(state: &PlayState, ev: &SimEvent) -> String {
    match ev {
        SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, good, money } => {
            let b = if *buyer_firm { format!("Firm {}", buyer) } else { format!("Pop {}", buyer) };
            let s = if *seller_firm { format!("Firm {}", seller) } else { format!("Pop {}", seller) };
            format!("{} bought {:.2} {} from {}", b, money, good_name(state, *good), s)
        }
        SimEvent::Dividend { firm, pop, amount } => format!("Firm {} dividend {:.2} to Pop {}", firm, amount, pop),
        SimEvent::Migration { from, to, households } => format!("{:.1} households  Pop {} → Pop {}", households, from, to),
        SimEvent::Split { parent, child } => format!("Pop {} split off Pop {}", parent, child),
        SimEvent::FoundFirm { pop, firm } => format!("Pop {} founded Firm {}", pop, firm),
        SimEvent::DiePop { id } => format!("Pop {} died", id),
        SimEvent::DieFirm { id } => format!("Firm {} died", id),
    }
}

fn producers_of(state: &PlayState, good: usize) -> Vec<(usize, bool, f64, f64, f64)> {
    let mut out = Vec::new();
    let makes = |process: usize| -> bool {
        state.factuals.get_process(process).is_some_and(|p| p.outputs.iter().any(|o| o.good == good))
    };
    for (id, pop) in &state.actors.pops {
        if pop.job.lines.iter().any(|line| makes(line.process)) {
            let offered = pop.offer_records.get(&good).map(|r| r.last_offered).unwrap_or(0.0);
            let produced = pop.job.lines.iter().enumerate()
                .filter(|(_, line)| makes(line.process))
                .map(|(index, _)| pop.line_made.get(index).copied().unwrap_or(0.0))
                .sum::<f64>();
            let sold = pop.property.get(&good).map(|r| r.sold).unwrap_or(0.0);
            out.push((*id, false, offered, produced, sold));
        }
    }
    for (id, firm) in &state.actors.firms {
        if firm.production_line.iter().any(|line| makes(line.process)) {
            let offered = firm.day_offered.get(&good).copied().unwrap_or(0.0);
            let produced = firm.property.get(&good).map(|r| r.made).unwrap_or(0.0);
            let sold = firm.property.get(&good).map(|r| r.sold).unwrap_or(0.0);
            out.push((*id, true, offered, produced, sold));
        }
    }
    out.sort_by(|a, b| b.4.partial_cmp(&a.4).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn buyers_of(state: &PlayState, good: usize) -> Vec<(usize, bool, f64, f64)> {
    let mut out = Vec::new();
    for (id, pop) in &state.actors.pops {
        let sought = pop.day_sought.get(&good).copied().unwrap_or(0.0);
        let got = pop.day_bought.get(&good).copied().unwrap_or(0.0);
        if sought > 0.0 || got > 0.0 {
            out.push((*id, false, sought, got));
        }
    }
    for (id, firm) in &state.actors.firms {
        let sought = firm.day_sought.get(&good).copied().unwrap_or(0.0);
        let got = firm.day_bought.get(&good).copied().unwrap_or(0.0);
        if sought > 0.0 || got > 0.0 {
            out.push((*id, true, sought, got));
        }
    }
    out.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn good_name(state: &PlayState, id: usize) -> String {
    if id == SUBSISTENCE_SERIES {
        "Subsistence wage (value per hour)".to_string()
    } else {
        state.factuals.goods.get(&id)
            .map(|g| g.name.clone())
            .unwrap_or_else(|| format!("Good {}", id))
    }
}

fn tag_name(tag: &GoodTag) -> String {
    match tag {
        GoodTag::Restricted => "Restricted".into(),
        GoodTag::Immobile => "Immobile".into(),
        GoodTag::Exposure => "Exposure".into(),
        GoodTag::Untradeable => "Untradeable".into(),
        GoodTag::Skill => "Skill".into(),
        GoodTag::Industrial => "Industrial".into(),
        GoodTag::LandUse => "LandUse".into(),
        GoodTag::Money => "Money".into(),
        GoodTag::Token(_) => "Token".into(),
        GoodTag::Credit(_) => "Credit".into(),
        GoodTag::Transport(_) => "Transport".into(),
    }
}

fn hit_test(entities: &HashMap<ActorKey, Entity>, world: egui::Pos2) -> Option<ActorKey> {
    let mut best: Option<(ActorKey, f32)> = None;
    for (key, ent) in entities {
        let radius = if key.is_firm() { 22.0 } else { 18.0 };
        let d = world.distance(ent.pos);
        if d <= radius {
            if best.map(|(_, bd)| d < bd).unwrap_or(true) {
                best = Some((*key, d));
            }
        }
    }
    best.map(|(key, _)| key)
}

/// Draws text with a dark outline so it stays readable on any background.
fn outlined_text(painter: &egui::Painter, pos: egui::Pos2, text: String, font: egui::FontId) {
    let outline = egui::Color32::from_black_alpha(220);
    for off in [egui::vec2(-1.0, 0.0), egui::vec2(1.0, 0.0), egui::vec2(0.0, -1.0), egui::vec2(0.0, 1.0)] {
        painter.text(pos + off, egui::Align2::CENTER_TOP, &text, font.clone(), outline);
    }
    painter.text(pos, egui::Align2::CENTER_TOP, text, font, egui::Color32::WHITE);
}

fn point_to_segment(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let ap = p - a;
    let len2 = ab.length_sq();
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = (ap.dot(ab) / len2).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.distance(proj)
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 700.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Market Visualizer",
        options,
        Box::new(|_cc| Ok(Box::new(Visualizer::new()))),
    )
}
