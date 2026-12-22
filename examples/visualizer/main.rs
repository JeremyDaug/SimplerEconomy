//! Market visualizer.
//!
//! Loads `data/world`, the firm-tester scenario (pops + firms + owners), then
//! `data/visualizer/config.toml` (or `--config <path>`) and opens an
//! interactive window. Pops are circles, firms are squares.
//! Data refreshes after each completed turn.
//!
//! ```text
//! cargo run --example visualizer
//! cargo run --example visualizer -- --config visualizer/config.toml
//! ```

mod charts;
mod load;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use simpler_economy::game::actor::Actor;
use simpler_economy::game::actors::Actors;
use simpler_economy::game::config::GameConfig;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::firm::Firm;
use simpler_economy::game::good::{GoodTag, TIME};
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::game::market::{OwnershipSubject, SimEvent};
use simpler_economy::game::firm::StrategyMode;
use simpler_economy::game::pop::{market_price, Pop, ShopStop};
use simpler_economy::playstate::PlayState;

use charts::{ChartAction, ChartSpec, ChartState, Layer, Series, Side};
use load::load_scenario;

const WORLD_DIR: &str = "world";

/// Series id for the synthetic subsistence wage. No real good has this id.
const SUBSISTENCE_SERIES: usize = usize::MAX;
const SCENARIO_DIR: &str = "firm_tester";
/// The visualizer's own config, under `data/`. It replaces the world config,
/// so the visualizer's starting conditions stay apart from the world and the
/// firm tester. `--config <path>` on the command line replaces this path.
const VISUALIZER_CONFIG: &str = "visualizer/config.toml";

/// How a native window ended this frame.
#[derive(Clone, Copy, PartialEq)]
enum NativeExit {
    Open,
    /// The window's close button.
    Closed,
    /// The Dock back button.
    Docked,
}

/// # Apply Style
///
/// Sets the one look every window shares: dark theme and default spacing.
///
/// The root window calls it at startup and every native window calls it on
/// its own context each frame, so a window cannot open in a different style.
fn apply_style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut style = egui::Style::default();
    style.visuals = egui::Visuals::dark();
    if *ctx.style_of(egui::Theme::Dark) != style {
        ctx.set_style_of(egui::Theme::Dark, style);
    }
}

/// # Section Chart Scope
///
/// The chart key prefix of the charts inside section `key`, for the collapse
/// and expand buttons of its window. A section with no charts has none.
fn section_chart_scope(key: &str) -> Option<&'static str> {
    match key {
        "goods/compare" => Some("goods/compare"),
        "goods/totals" => Some("goods/totals"),
        "goods/coin" => Some("goods/coin"),
        "goods/detail" => Some("goods/detail"),
        "actors/detail" => Some("actors/pop-detail"),
        "actors/pop-charts" => Some("actors/pops"),
        "actors/firm-charts" => Some("actors/firms"),
        "institutions/detail" => Some("institutions/detail"),
        "government/overview" => Some("government"),
        _ => None,
    }
}

/// Height of the drag handle at the bottom of a section.
const SECTION_HANDLE: f32 = 8.0;
const SECTION_MIN_H: f32 = 80.0;
const SECTION_MAX_H: f32 = 2000.0;
const SECTION_MIN_W: f32 = 240.0;

/// # Section Scrolls
///
/// Whether the section's body scrolls inside its frame. Tables keep a sticky
/// header and scroll their rows themselves.
fn section_scrolls(key: &str) -> bool {
    !matches!(key, "goods/table" | "actors/pop-table" | "actors/firm-table" | "actors/life")
}

/// # Section Resize Width
///
/// Whether the section has a drag handle on its right edge as well as its
/// bottom. Coin held is side-by-side charts and a panel, so its width matters.
fn section_resize_width(key: &str) -> bool {
    key == "goods/coin"
}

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
    /// Coin held by institutions.
    institutions: f64,
    /// Coin held by nations.
    nations: f64,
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

const HISTORY_DAYS: usize = 50;

/// One day's budget for an institution.
#[derive(Clone, Copy)]
struct InstDay {
    day: u64,
    income: f64,
    expenses: f64,
}

/// One day's budget for a nation.
#[derive(Clone, Copy)]
struct NationHist {
    day: u64,
    income: f64,
    expenses: f64,
}

/// One day's snapshot for a pop.
#[derive(Clone)]
struct PopDay {
    day: u64,
    income: f64,
    expenses: f64,
    savings: f64,
    coin: f64,
    assets: f64,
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

/// One actor's coin moving today, from the turn's trade events.
#[derive(Clone, Copy, Default)]
struct CoinFlow {
    /// Coin received from buyers for goods and labor.
    sales_in: f64,
    /// Coin paid to sellers.
    spent: f64,
    /// Change in coin held that trades do not explain: owner pay and
    /// dividends in or out, minted coin, founding capital and the like.
    other_net: f64,
}

/// One day's snapshot for a firm.
#[derive(Clone)]
struct FirmDay {
    day: u64,
    income: f64,
    expenses: f64,
    savings: f64,
    coin: f64,
    assets: f64,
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
    viz_on: bool,
    /// When false, skip canvas animation and entity tracking so data updates faster.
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
    /// Last 50 days per institution.
    inst_history: HashMap<usize, VecDeque<InstDay>>,
    /// Last 50 days per nation.
    nation_history: HashMap<usize, VecDeque<NationHist>>,
    /// Last 50 days of market-wide AMV totals.
    agg_history: VecDeque<AggDay>,
    /// Last 50 days of principal-currency coin by holder and the ledger's flows.
    coin_history: VecDeque<CoinDay>,
    /// Coin each actor moved on the last turn, keyed by firm flag and id.
    coin_flow: HashMap<(bool, usize), CoinFlow>,
    /// Coin each actor held after the last turn, for [`CoinFlow::other_net`].
    last_coin: HashMap<(bool, usize), f64>,
    /// Collapsed charts and sections, kept across turns and Reset.
    charts: ChartState,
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
    show_institutions: bool,
    show_government: bool,
    /// Institutions window rendered in its own OS window.
    institutions_detached: bool,
    /// Government window rendered in its own OS window.
    government_detached: bool,
    /// Institution whose details window is open.
    selected_institution: Option<usize>,
    /// Actor window rendered in its own OS window.
    actors_detached: bool,
    /// 0 = pops, 1 = firms.
    actor_tab: usize,
    goods_tab: usize,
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
    /// Size of each resizable section, kept across turns and Reset.
    ///
    /// Keyed like the sections, `scope/name`. A missing key, or a 0 on an
    /// axis, means that axis stays at its natural size until the user drags
    /// the handle. A stored positive height or width is the user's choice.
    section_size: HashMap<String, egui::Vec2>,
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
        let state = stand_up(SCENARIO_DIR, &config_path());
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
            viz_on: true,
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
            inst_history: HashMap::new(),
            nation_history: HashMap::new(),
            agg_history: VecDeque::new(),
            coin_history: VecDeque::new(),
            coin_flow: HashMap::new(),
            last_coin: HashMap::new(),
            charts: ChartState::default(),
            life_events: Vec::new(),
            prev_pops: HashSet::new(),
            prev_firms: HashSet::new(),
            hidden_goods: HashSet::new(),
            goods_search: String::new(),
            show_goods: false,
            show_actors: false,
            show_institutions: false,
            show_government: false,
            institutions_detached: false,
            government_detached: false,
            selected_institution: None,
            actors_detached: false,
            actor_tab: 0,
            goods_tab: 0,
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
            section_size: HashMap::new(),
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
        fresh.charts = std::mem::take(&mut self.charts);
        fresh.hidden_goods = std::mem::take(&mut self.hidden_goods);
        fresh.goods_search = std::mem::take(&mut self.goods_search);
        fresh.show_goods = self.show_goods;
        fresh.show_actors = self.show_actors;
        fresh.show_institutions = self.show_institutions;
        fresh.show_government = self.show_government;
        fresh.institutions_detached = self.institutions_detached;
        fresh.government_detached = self.government_detached;
        fresh.actors_detached = self.actors_detached;
        fresh.goods_detached = self.goods_detached;
        fresh.actor_tab = self.actor_tab;
        fresh.goods_tab = self.goods_tab;
        fresh.actor_sort = self.actor_sort;
        fresh.actor_sort_asc = self.actor_sort_asc;
        fresh.hide_dead = self.hide_dead;
        fresh.floated = std::mem::take(&mut self.floated);
        fresh.sort_col = self.sort_col;
        fresh.sort_asc = self.sort_asc;
        fresh.chart_scale = self.chart_scale;
        fresh.section_size = std::mem::take(&mut self.section_size);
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
        if self.viz_on {
            self.consume_events(events);
        }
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
                    savings: savings_value(&self.state, pop), coin: pop_coin(&self.state, pop), assets: pop_assets(&self.state, pop),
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
                    savings: firm_wealth(&self.state, firm), coin: firm_coin(&self.state, firm), assets: firm_assets(&self.state, firm),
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
        self.record_coin_flows(events);
        let day = self.state.turn;
        // Institution and nation budgets.
        for (&id, inst) in &self.state.actors.institutions {
            let day_rec = &inst.last_day;
            let rec = InstDay {
                day,
                income: day_rec.tithe + day_rec.charity_income,
                expenses: day_rec.wages + day_rec.poor_gifts + day_rec.festival,
            };
            let hist = self.inst_history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS { hist.pop_front(); }
        }
        for (&id, nation) in &self.state.actors.nations {
            let rec = NationHist {
                day,
                income: nation.last_day.income(),
                expenses: nation.last_day.expenses(),
            };
            let hist = self.nation_history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS { hist.pop_front(); }
        }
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
        for id in &gone_pops {
            self.life_events.push(LifeEvent { day, id: *id, kind: "died", actor: "pop" });
        }
        // Drop history for pops dead longer than the chart window.
        let window = day.saturating_sub(HISTORY_DAYS as u64);
        self.pop_history.retain(|id, hist| {
            self.state.actors.pops.contains_key(id)
                || hist.back().is_some_and(|d| d.day >= window)
        });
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
                savings: savings_value(&self.state, pop), coin: pop_coin(&self.state, pop), assets: pop_assets(&self.state, pop),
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
                savings: firm_wealth(&self.state, firm), coin: firm_coin(&self.state, firm), assets: firm_assets(&self.state, firm),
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

    /// # Record Coin Flows
    ///
    /// Sums the coin each actor received and paid in the turn's trade events,
    /// and the part of its change in coin that trades do not explain.
    ///
    /// Every trade event is a payment in the principal currency, so a
    /// seller's sum is its sales and a buyer's sum is its spending. The rest
    /// of the change is owner pay and dividends, minted coin and capital.
    /// A market with no principal records nothing.
    fn record_coin_flows(&mut self, events: &[SimEvent]) {
        let Some(currency) = self.state.market.principal() else {
            return;
        };
        let mut flow: HashMap<(bool, usize), CoinFlow> = HashMap::new();
        for ev in events {
            if let SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, good, money } = ev {
                if *good != currency {
                    continue;
                }
                flow.entry((*seller_firm, *seller)).or_default().sales_in += *money;
                flow.entry((*buyer_firm, *buyer)).or_default().spent += *money;
            }
        }
        let mut now: HashMap<(bool, usize), f64> = HashMap::new();
        for (&id, pop) in &self.state.actors.pops {
            now.insert((false, id), pop.holding(currency));
        }
        for (&id, firm) in &self.state.actors.firms {
            now.insert((true, id), firm.holding(currency));
        }
        for (key, held) in &now {
            let entry = flow.entry(*key).or_default();
            if let Some(before) = self.last_coin.get(key) {
                entry.other_net = (held - before) - entry.sales_in + entry.spent;
            }
        }
        self.coin_flow = flow;
        self.last_coin = now;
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
        let institutions: f64 = self.state.actors.institutions.values().map(|i| i.holding(currency)).sum();
        let nations: f64 = self.state.actors.nations.values().map(|n| n.holding(currency)).sum();
        let flows = self.state.ledger.days.last()
            .filter(|d| d.turn == day)
            .and_then(|d| d.coins.get(&currency));
        let (minted, removed) = flows
            .map(|f| (f.minted, f.destroyed + f.decayed + f.pruned + f.border_out))
            .unwrap_or((0.0, 0.0));
        self.coin_history.push_back(CoinDay { day, pops, firms, institutions, nations, minted, removed });
        while self.coin_history.len() > HISTORY_DAYS {
            self.coin_history.pop_front();
        }
    }

    /// # Section Open
    ///
    /// Draws a section header and reports whether its body should show.
    ///
    /// `key` is `scope/name`. The header has a collapse button, a pop or dock
    /// button, and `title`. The collapsed state is kept as `scope/section/name`
    /// with the charts', so it carries across turns and Reset. A popped
    /// section shows in its own window through [`Self::show_floated`], not here.
    fn section_open(&mut self, ui: &mut egui::Ui, key: &str, title: &str) -> bool {
        let (scope, name) = key.split_once('/').unwrap_or((key, key));
        let collapse_key = format!("{scope}/section/{name}");
        self.charts.note_seen(&collapse_key);
        let open = !self.charts.is_collapsed(&collapse_key);
        let floated = self.floated.contains(key);
        ui.horizontal(|ui| {
            if ui.small_button(if open { "−" } else { "+" }).on_hover_text(if open { "Collapse this section" } else { "Expand this section" }).clicked() {
                self.charts.toggle(&collapse_key);
            }
            if ui.small_button(if floated { "dock" } else { "pop" }).on_hover_text(if floated { "Put this section back in its window." } else { "Move this section into its own window." }).clicked() {
                if floated { self.floated.remove(key); }
                else { self.floated.insert(key.to_string()); }
            }
            ui.strong(title);
        });
        open && !floated
    }

    /// # Show Section
    ///
    /// Draws the header of section `key` and, when it is open and docked,
    /// its body in a resizable frame. A collapsed or popped section has no
    /// body height here.
    fn show_section(&mut self, ui: &mut egui::Ui, key: &str, title: &str) {
        if !self.section_open(ui, key, title) {
            return;
        }
        self.resize_body(ui, key, |this, ui| this.render_section(ui, key));
    }

    /// # Resize Body
    ///
    /// Draws `body` with a drag handle under it, and for Coin held a handle
    /// on its right edge.
    ///
    /// Until the user drags a handle, the section keeps its natural size:
    /// the full content, with no inner scroll. A stored size in
    /// [`Self::section_size`] is used only after a drag, and then content
    /// that does not fit scrolls inside. Double-clicking a handle clears
    /// that axis and the section returns to its natural size. The goods
    /// table, when docked, still fills the leftover height in the window.
    fn resize_body(&mut self, ui: &mut egui::Ui, key: &str, body: impl FnOnce(&mut Self, &mut egui::Ui)) {
        let stored = self.section_size.get(key).copied();
        let avail_w = ui.available_width();
        let leftover = ui.available_height();
        // The goods table fills leftover height so shrinking a section above
        // it, or docking the table back, gives the table a usable size.
        let height = if key == "goods/table" {
            Some(leftover.max(SECTION_MIN_H))
        } else {
            stored.map(|s| s.y).filter(|&y| y > 0.0).map(|y| y.clamp(SECTION_MIN_H, SECTION_MAX_H))
        };
        let width_fixed = stored.map(|s| s.x).filter(|&x| x > 0.0);
        let width = if section_resize_width(key) {
            width_fixed
                .map(|w| w.clamp(SECTION_MIN_W, avail_w.max(SECTION_MIN_W)))
                .unwrap_or(avail_w)
        } else {
            avail_w
        };

        let mut next = stored.unwrap_or(egui::Vec2::ZERO);
        let mut changed = false;
        let mut clear_y = false;
        let mut clear_x = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let content_h = if let Some(h) = height {
                    let body_h = (h - SECTION_HANDLE).max(SECTION_MIN_H);
                    ui.allocate_ui(egui::vec2(width, body_h), |ui| {
                        ui.set_min_size(egui::vec2(width, body_h));
                        ui.set_max_size(egui::vec2(width, body_h));
                        ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                        if section_scrolls(key) {
                            egui::ScrollArea::both()
                                .id_salt(format!("section_scroll/{key}"))
                                .auto_shrink([false, false])
                                .show(ui, |ui| body(self, ui));
                        } else {
                            body(self, ui);
                        }
                    });
                    body_h
                } else {
                    let inner = ui.scope(|ui| {
                        ui.set_min_width(width);
                        ui.set_max_width(width);
                        body(self, ui);
                    });
                    inner.response.rect.height()
                };
                let (handle, resp) = ui.allocate_exact_size(egui::vec2(width, SECTION_HANDLE), egui::Sense::click_and_drag());
                let hover = resp.hovered() || resp.dragged();
                if hover {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                let color = if hover {
                    ui.visuals().widgets.active.bg_fill
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke.color
                };
                let mid = handle.center();
                ui.painter().hline(mid.x - 18.0..=mid.x + 18.0, mid.y, egui::Stroke::new(2.0, color));
                if resp.double_clicked() {
                    clear_y = true;
                } else if resp.dragged() {
                    let base = height.unwrap_or(content_h + SECTION_HANDLE);
                    next.y = (base + resp.drag_delta().y).clamp(SECTION_MIN_H, SECTION_MAX_H);
                    changed = true;
                }
                resp.on_hover_text("Drag to change this section's height. Double-click to restore its natural height.");
            });
            if section_resize_width(key) {
                let side_h = height.unwrap_or(0.0).max(SECTION_MIN_H + SECTION_HANDLE);
                // When height is natural, the vertical layout already ran and
                // this side handle cannot see its content height, so it uses
                // the leftover of this row, which is enough to grab.
                let side_h = if height.is_some() { side_h } else { ui.available_height().max(SECTION_HANDLE) };
                let (handle, resp) = ui.allocate_exact_size(egui::vec2(SECTION_HANDLE, side_h), egui::Sense::click_and_drag());
                let hover = resp.hovered() || resp.dragged();
                if hover {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                let color = if hover {
                    ui.visuals().widgets.active.bg_fill
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke.color
                };
                let mid = handle.center();
                ui.painter().vline(mid.x, mid.y - 18.0..=mid.y + 18.0, egui::Stroke::new(2.0, color));
                if resp.double_clicked() {
                    clear_x = true;
                } else if resp.dragged() {
                    next.x = (width + resp.drag_delta().x).clamp(SECTION_MIN_W, 4000.0);
                    changed = true;
                }
                resp.on_hover_text("Drag to change this section's width. Double-click to restore its natural width.");
            }
        });
        if clear_y {
            next.y = 0.0;
            changed = true;
        }
        if clear_x {
            next.x = 0.0;
            changed = true;
        }
        if changed {
            if next.x <= 0.0 && next.y <= 0.0 {
                self.section_size.remove(key);
            } else {
                self.section_size.insert(key.to_string(), next);
            }
        }
    }

    /// # Section Title
    ///
    /// The title of the section `key`, which follows the selected good or actor.
    fn section_title(&self, key: &str) -> String {
        let good = self.selected_good.map(|id| good_name(&self.state, id)).unwrap_or_else(|| "good".to_string());
        match key {
            "goods/compare" => "All visible goods".to_string(),
            "goods/totals" => "Market totals (AMV)".to_string(),
            "goods/coin" => "Coin held".to_string(),
            "goods/detail" => format!("{good} — detail"),
            "goods/actors" => format!("Producers and buyers — {good}"),
            "goods/table" => "Goods table".to_string(),
            "auction/owners" => "Auction goods — who owns what".to_string(),
            "actors/detail" => match self.selected_actor {
                Some((id, true)) => format!("Firm {id} detail"),
                Some((id, false)) => format!("Pop {id} detail"),
                None => "Actor detail".to_string(),
            },
            "actors/pop-charts" => "Pop charts".to_string(),
            "actors/firm-charts" => "Firm charts".to_string(),
            "actors/pop-table" => "Pops".to_string(),
            "actors/firm-table" => "Firms".to_string(),
            "actors/life" => "Foundings and deaths".to_string(),
            "institutions/list" => "Institutions".to_string(),
            "institutions/detail" => match self.selected_institution {
                Some(id) => format!("{} — detail", institution_name(&self.state, id)),
                None => "Institution detail".to_string(),
            },
            "government/overview" => "Government".to_string(),
            other => other.to_string(),
        }
    }

    /// # Chart Controls
    ///
    /// Buttons that collapse or expand every chart under `scope`.
    ///
    /// Collapse reaches the charts drawn so far. Expand also opens sections.
    fn chart_controls(&mut self, ui: &mut egui::Ui, scope: &str) {
        if ui.button("Collapse charts").on_hover_text("Collapse every chart in this window.").clicked() {
            self.charts.collapse_scope(scope);
        }
        if ui.button("Expand charts").on_hover_text("Expand every chart and section in this window.").clicked() {
            self.charts.expand_scope(scope);
        }
    }

    /// # Chart
    ///
    /// Draws one chart with its collapse header. Reports a click on a line.
    fn chart(&mut self, ui: &mut egui::Ui, spec: ChartSpec) -> Option<ChartAction> {
        charts::show(ui, &mut self.charts, spec)
    }

    /// # Good Series
    ///
    /// One line per visible good, by `value`. Hidden goods and hidden tags are
    /// left out. The subsistence wage is a series like any other.
    fn good_series(&self, value: impl Fn(&GoodDay) -> f64) -> Vec<Series> {
        let mut ids: Vec<usize> = self.history.keys().copied()
            .filter(|id| !self.hidden_goods.contains(id) && !self.tag_hidden(*id) && *id != simpler_economy::game::good::SHARE_BASE && !self.state.factuals.get_good(*id).is_some_and(|g| g.is_auctioned() || g.is_share()) && !self.state.market.is_currency(&self.state.factuals, *id))
            .collect();
        ids.sort_unstable();
        ids.into_iter().filter_map(|id| {
            let hist = self.history.get(&id)?;
            if hist.is_empty() {
                return None;
            }
            Some(Series::new(id, good_name(&self.state, id), hist.iter().map(|d| (d.day, value(d))).collect()))
        }).collect()
    }

    /// # Pop Series
    ///
    /// One line per shown pop, by `value`. Hidden pops, and dead pops when
    /// hide dead is on, are left out.
    fn pop_series(&self, value: impl Fn(&PopDay) -> f64) -> Vec<Series> {
        let window = self.state.turn.saturating_sub(HISTORY_DAYS as u64);
        let mut ids: Vec<usize> = self.pop_history.keys().copied()
            .filter(|id| !self.hidden_pops.contains(id))
            .filter(|id| !(self.hide_dead && !self.state.actors.pops.contains_key(id)))
            .collect();
        ids.sort_unstable();
        ids.into_iter().filter_map(|id| {
            let hist = self.pop_history.get(&id)?;
            if hist.is_empty() {
                return None;
            }
            Some(Series::new(id, format!("Pop {id}"), hist.iter().filter(|d| d.day >= window).map(|d| (d.day, value(d))).collect()))
        }).collect()
    }

    /// # Firm Series
    ///
    /// One line per shown firm, by `value`, with the same hiding as
    /// [`Self::pop_series`].
    fn firm_series(&self, value: impl Fn(&FirmDay) -> f64) -> Vec<Series> {
        let window = self.state.turn.saturating_sub(HISTORY_DAYS as u64);
        let mut ids: Vec<usize> = self.firm_history.keys().copied()
            .filter(|id| !self.hidden_firms.contains(id))
            .filter(|id| !(self.hide_dead && self.state.actors.firms.get(id).is_some_and(|f| f.dead)))
            .collect();
        ids.sort_unstable();
        ids.into_iter().filter_map(|id| {
            let hist = self.firm_history.get(&id)?;
            if hist.is_empty() {
                return None;
            }
            Some(Series::new(id, format!("Firm {id}"), hist.iter().filter(|d| d.day >= window).map(|d| (d.day, value(d))).collect()))
        }).collect()
    }

    /// # Compare Chart
    ///
    /// One chart of every visible good by `value`. Left-click selects a good
    /// and right-click hides it.
    fn compare_chart(&mut self, ui: &mut egui::Ui, name: &str, title: &str, size: egui::Vec2, value: impl Fn(&GoodDay) -> f64) {
        let spec = ChartSpec::lines(format!("goods/compare/{name}"), title, self.good_series(value))
            .size(size)
            .clickable();
        let action = self.chart(ui, spec);
        self.handle_chart(action);
    }

    /// # Goods Compare Charts
    ///
    /// Price, supply, demand and exchange of every visible good, two to a row.
    fn goods_compare_charts(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        ui.horizontal(|ui| {
            self.compare_chart(ui, "price", "Compare Price", size, |d| d.price);
            self.compare_chart(ui, "supply", "Compare Supply", size, |d| d.supply);
        });
        ui.horizontal(|ui| {
            self.compare_chart(ui, "demand", "Compare Demand", size, |d| d.demand);
            self.compare_chart(ui, "exchange", "Compare Exchange", size, |d| d.trade);
        });
    }

    /// # Market Total Charts
    ///
    /// Market-wide offers, demand, buys, sells, and produced against
    /// consumed, valued at each good's AMV, split by pops and firms.
    fn market_total_charts(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let days: Vec<u64> = self.agg_history.iter().map(|d| d.day).collect();
        let pair = |agg: &VecDeque<AggDay>, pop: fn(&AggDay) -> f64, firm: fn(&AggDay) -> f64| {
            vec![
                Layer::new("pop", charts::POP, Side::Up, agg.iter().map(pop)),
                Layer::new("firm", charts::FIRM, Side::Up, agg.iter().map(firm)),
            ]
        };
        let agg = &self.agg_history;
        let mut specs = vec![
            ChartSpec::stack("goods/totals/offers", "Offers", days.clone(), pair(agg, |d| d.pop_offers, |d| d.firm_offers)),
            ChartSpec::stack("goods/totals/demand", "Demand", days.clone(), pair(agg, |d| d.pop_demand, |d| d.firm_demand)),
            ChartSpec::stack("goods/totals/buys", "Buys", days.clone(), pair(agg, |d| d.pop_buys, |d| d.firm_buys)),
            ChartSpec::stack("goods/totals/sells", "Sells", days.clone(), pair(agg, |d| d.pop_sells, |d| d.firm_sells)),
        ];
        let mut layers = pair(agg, |d| d.pop_produced, |d| d.firm_produced);
        layers.push(Layer::new("used pop", charts::POP_USED, Side::Down, agg.iter().map(|d| d.pop_consumed)));
        layers.push(Layer::new("used firm", charts::FIRM_USED, Side::Down, agg.iter().map(|d| d.firm_consumed)));
        specs.push(ChartSpec::stack("goods/totals/produced", "Produced / Consumed", days, layers));
        let mut specs = specs.into_iter().map(|s| s.size(size));
        for _ in 0..2 {
            ui.horizontal(|ui| {
                for spec in specs.by_ref().take(3) {
                    self.chart(ui, spec);
                }
            });
        }
    }

    /// # Good Detail Charts
    ///
    /// Price, supply by actor, exchange and demand by actor for good `id`, in
    /// two columns.
    fn good_detail_charts(&mut self, ui: &mut egui::Ui, id: usize, size: egui::Vec2) {
        let Some(hist) = self.history.get(&id) else { return };
        let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
        let by_actor = |key: &str, title: &str, pop: fn(&GoodDay) -> f64, firm: fn(&GoodDay) -> f64| {
            ChartSpec::stack(key, title, days.clone(), vec![
                Layer::new("pop", charts::POP, Side::Up, hist.iter().map(pop)),
                Layer::new("firm", charts::FIRM, Side::Up, hist.iter().map(firm)),
            ]).size(size)
        };
        let price = ChartSpec::lines("goods/detail/price", "Price", vec![
            Series::new(id, "Price", hist.iter().map(|d| (d.day, d.price)).collect()).colored(charts::LINE),
        ]).size(size);
        let supply = by_actor("goods/detail/supply", "Supply by actor", |d| d.pop_supply, |d| d.firm_supply);
        let demand = by_actor("goods/detail/demand", "Demand by actor", |d| d.pop_demand, |d| d.firm_demand);
        // Double-sided: unmet demand below the axis, traded then unused supply above.
        let exchange = ChartSpec::stack("goods/detail/exchange", "Market exchange", days.clone(), vec![
            Layer::new("traded", charts::FIRM, Side::Up, hist.iter().map(|d| d.trade)),
            Layer::new("unused", charts::LINE, Side::Up, hist.iter().map(|d| (d.supply - d.trade).max(0.0))),
            Layer::new("unmet", charts::EXPENSES, Side::Down, hist.iter().map(|d| (d.demand - d.trade).max(0.0))),
        ]).size(size).symmetric();
        ui.vertical(|ui| {
            self.chart(ui, price);
            self.chart(ui, supply);
        });
        ui.vertical(|ui| {
            self.chart(ui, exchange);
            self.chart(ui, demand);
        });
    }

    /// # Good Actor Tables
    ///
    /// The producers and the buyers of good `id`, each a table of actors that
    /// opens the actor's records on a click.
    fn good_actor_tables(&mut self, ui: &mut egui::Ui, id: usize, size: egui::Vec2) {
        ui.horizontal_top(|ui| {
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
            });
            ui.vertical(|ui| {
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

    fn show_institutions_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_institutions;
        egui::Window::new("Institutions")
            .open(&mut open)
            .default_width(680.0)
            .default_height(560.0)
            .show(ctx, |ui| {
                self.institutions_body(ui, true);
            });
        self.show_institutions = open;
    }

    fn institutions_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        egui::ScrollArea::vertical()
            .id_salt("institutions_body")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if allow_popout
                        && ui
                            .button("Pop out")
                            .on_hover_text("Move this window into its own OS window.")
                            .clicked()
                    {
                        self.institutions_detached = true;
                        self.show_institutions = false;
                    }
                    self.chart_controls(ui, "institutions");
                    if let Some(id) = self.selected_institution {
                        if ui
                            .button("Clear selection")
                            .on_hover_text("Close the details for the selected institution.")
                            .clicked()
                        {
                            self.selected_institution = None;
                        }
                        ui.label(format!("Selected: {}", institution_name(&self.state, id)));
                    }
                });
                ui.separator();
                self.show_section(ui, "institutions/list", "Institutions");
                if self.selected_institution.is_some() {
                    let title = self.section_title("institutions/detail");
                    self.show_section(ui, "institutions/detail", &title);
                }
            });
    }

    fn institutions_list_section(&mut self, ui: &mut egui::Ui) {
        let mut ids: Vec<usize> = self.state.actors.institutions.keys().copied().collect();
        ids.sort_unstable();
        if ids.is_empty() {
            ui.label("No institutions.");
            return;
        }
        let mut open_gov = false;
        egui::Grid::new("institutions_list_grid")
            .striped(true)
            .spacing([14.0, 4.0])
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Institution").strong());
                ui.label(egui::RichText::new("Kind").strong());
                ui.label(egui::RichText::new("Religion").strong());
                ui.label(egui::RichText::new("Nation").strong());
                ui.label(egui::RichText::new("Believers").strong());
                ui.end_row();
                for id in ids {
                    let name = institution_name(&self.state, id);
                    let data = self.state.factuals.institutions.get(&id);
                    let inst = self.state.actors.institutions.get(&id);
                    let kind = data.map(|d| institution_kind_name(d.kind)).unwrap_or("Unknown");
                    let religion = data
                        .map(|d| religion_name(&self.state, d.religion))
                        .unwrap_or_else(|| "None".to_string());
                    let nation_id = inst.and_then(|i| i.nation_id);
                    let believers = inst.map(|i| i.last_day.believer_households).unwrap_or(0.0);

                    if ui.selectable_label(self.selected_institution == Some(id), &name).clicked() {
                        self.selected_institution = Some(id);
                    }
                    ui.label(kind);
                    ui.label(religion);
                    match nation_id {
                        Some(nid) => {
                            let n_label = nation_name(&self.state, nid);
                            if ui
                                .link(n_label)
                                .on_hover_text("Open the Government window.")
                                .clicked()
                            {
                                open_gov = true;
                            }
                        }
                        None => {
                            ui.label("Independent");
                        }
                    }
                    ui.label(format!("{:.0}", believers));
                    ui.end_row();
                }
            });
        if open_gov {
            self.show_government = true;
        }
    }

    fn show_institution_details(&mut self, ctx: &egui::Context) {
        let Some(id) = self.selected_institution else { return; };
        let mut open = true;
        let title = format!("{} — details", institution_name(&self.state, id));
        egui::Window::new(title)
            .id(egui::Id::new("institution_details_window"))
            .open(&mut open)
            .default_width(520.0)
            .default_height(560.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("institution_details_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.institution_detail_body(ui, id);
                    });
            });
        if !open {
            self.selected_institution = None;
        }
    }

    fn institution_detail_body(&mut self, ui: &mut egui::Ui, id: usize) {
        let Some(data) = self.state.factuals.institutions.get(&id).cloned() else {
            ui.label("No data.");
            return;
        };
        let mut open_good: Option<usize> = None;
        let mut open_gov = false;
        let nation_id = self.state.actors.institutions.get(&id).and_then(|i| i.nation_id);

        ui.label(egui::RichText::new("Overview").strong());
        egui::Grid::new(("inst_overview", id))
            .num_columns(2)
            .spacing([14.0, 4.0])
            .show(ui, |ui| {
                ui.label("Kind");
                ui.label(institution_kind_name(data.kind));
                ui.end_row();

                ui.label("Religion");
                ui.label(religion_name(&self.state, data.religion));
                ui.end_row();

                ui.label("Nation");
                match nation_id {
                    Some(nid) => {
                        if ui
                            .link(nation_name(&self.state, nid))
                            .on_hover_text("Open the Government window.")
                            .clicked()
                        {
                            open_gov = true;
                        }
                    }
                    None => {
                        ui.label("Independent");
                    }
                }
                ui.end_row();

                ui.label("Tithe");
                ui.label(format!("{:.1}%", data.tithe_rate * 100.0));
                ui.end_row();

                if let Some(g) = data.charity_good {
                    ui.label("Charity");
                    ui.horizontal(|ui| {
                        if ui.link(good_name(&self.state, g)).on_hover_text("View in Goods History.").clicked() {
                            open_good = Some(g);
                        }
                        ui.label(format!("@ {:.2}", data.charity_price));
                    });
                    ui.end_row();
                }
                if let Some(g) = data.services_good {
                    ui.label("Services");
                    ui.horizontal(|ui| {
                        if ui.link(good_name(&self.state, g)).on_hover_text("View in Goods History.").clicked() {
                            open_good = Some(g);
                        }
                        ui.label(format!("@ {:.2}", data.services_price));
                    });
                    ui.end_row();
                }
                if !data.processes.is_empty() {
                    let names: Vec<String> = data.processes.iter().map(|&p| process_name(&self.state, p)).collect();
                    ui.label("Processes");
                    ui.add(egui::Label::new(names.join(", ")).wrap());
                    ui.end_row();
                }
            });

        ui.separator();
        ui.label(egui::RichText::new("Modules").strong());
        if data.modules.is_empty() {
            ui.label("(none)");
        } else {
            for module in &data.modules {
                ui.add(egui::Label::new(format!("• {}", module_summary(&self.state, module))).wrap());
            }
        }

        ui.separator();
        ui.label(egui::RichText::new("Property").strong());
        if let Some(inst) = self.state.actors.institutions.get(&id) {
            let holdings: Vec<(usize, f64)> = inst
                .holdings()
                .into_iter()
                .filter(|(_, qty)| *qty > 0.0)
                .collect();
            if holdings.is_empty() {
                ui.label("(empty)");
            } else {
                egui::Grid::new(("inst_property", id))
                    .striped(true)
                    .num_columns(2)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Good").strong());
                        ui.label(egui::RichText::new("Quantity").strong());
                        ui.end_row();
                        for (good, qty) in holdings {
                            if ui
                                .link(good_name(&self.state, good))
                                .on_hover_text("View in Goods History.")
                                .clicked()
                            {
                                open_good = Some(good);
                            }
                            ui.label(format!("{:.2}", qty));
                            ui.end_row();
                        }
                    });
            }

            ui.separator();
            let day = inst.last_day.clone();
            let income = day.tithe + day.charity_income;
            let expenses = day.wages + day.poor_gifts + day.festival;
            ui.label(egui::RichText::new("Last day").strong());
            egui::Grid::new(("inst_last_day", id))
                .num_columns(2)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    ui.label("Believers");
                    ui.label(format!("{:.0} households", day.believer_households));
                    ui.end_row();

                    ui.label("Income");
                    ui.label(format!("{:.1} (tithe {:.1}, charity {:.1})", income, day.tithe, day.charity_income));
                    ui.end_row();

                    ui.label("Expenses");
                    ui.label(format!(
                        "{:.1} (wages {:.1}, gifts {:.1}, festival {:.1})",
                        expenses, day.wages, day.poor_gifts, day.festival
                    ));
                    ui.end_row();

                    ui.label("Output");
                    ui.label(format!("services {:.1}, research {:.1}", day.services, day.research));
                    ui.end_row();

                    ui.label("Priests");
                    ui.label(format!("{} pops, {:.1} time", day.priests.len(), day.priest_time()));
                    ui.end_row();
                });

            let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
            let budget = self.inst_history.get(&id).map(|hist| {
                let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
                ChartSpec::stack("institutions/detail/budget", "Budget", days, vec![
                    Layer::new("income", charts::INCOME, Side::Up, hist.iter().map(|d| d.income)),
                    Layer::new("expenses", charts::EXPENSES, Side::Down, hist.iter().map(|d| d.expenses)),
                ])
                .size(size)
                .symmetric()
            });
            if let Some(budget) = budget {
                ui.add_space(4.0);
                self.chart(ui, budget);
            }
        }

        if open_gov {
            self.show_government = true;
        }
        if let Some(good) = open_good {
            self.selected_good = Some(good);
            self.show_goods = true;
        }
    }

    fn show_government_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_government;
        egui::Window::new("Government")
            .open(&mut open)
            .default_width(780.0)
            .default_height(660.0)
            .show(ctx, |ui| {
                self.government_body(ui, true);
            });
        self.show_government = open;
    }

    fn government_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        egui::ScrollArea::vertical()
            .id_salt("government_body")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if allow_popout
                        && ui
                            .button("Pop out")
                            .on_hover_text("Move this window into its own OS window.")
                            .clicked()
                    {
                        self.government_detached = true;
                        self.show_government = false;
                    }
                    self.chart_controls(ui, "government");
                });
                ui.separator();
                self.show_section(ui, "government/overview", "Government");
            });
    }

    fn government_overview_section(&mut self, ui: &mut egui::Ui) {
        let mut nation_ids: Vec<usize> = self.state.actors.nations.keys().copied().collect();
        nation_ids.sort_unstable();
        if nation_ids.is_empty() {
            ui.label("No nations.");
            return;
        }
        let households: f64 = self.state.actors.pops.values().map(|p| p.demographics.household.count).sum();
        let mut open_ruler: Option<usize> = None;
        let mut open_inst: Option<usize> = None;
        let mut open_good: Option<usize> = None;

        for nid in nation_ids {
            let Some(nation) = self.state.actors.nations.get(&nid).cloned() else { continue; };
            let (bur_need, enf_need) = nation.bureaucracy_needs(households);
            let bur_have = nation.holding(111);
            let enf_have = nation.holding(112);
            let leg_target = nation.legitimacy_target(&self.state.actors);
            let auth_target = nation.authority_target(households);

            ui.label(egui::RichText::new(format!("{} (id {})", nation.name, nation.id)).strong());
            egui::Grid::new(("gov_metrics", nid))
                .num_columns(2)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    ui.label("Legitimacy / Authority");
                    ui.label(format!(
                        "{:.2} → {:.2}   |   {:.2} → {:.2}",
                        nation.legitimacy, leg_target, nation.authority, auth_target
                    ));
                    ui.end_row();

                    ui.label("Bureaucracy / Enforcement");
                    ui.label(format!("{:.1}/{:.1}   |   {:.1}/{:.1}", bur_have, bur_need, enf_have, enf_need));
                    ui.end_row();

                    ui.label("Black market");
                    ui.label(format!("{:.0}%", nation.black_market * 100.0));
                    ui.end_row();

                    ui.label("Debt & interest");
                    let crisis_text = match (nation.debt_crisis, nation.interest_crisis) {
                        (true, true) => "FULL DEFAULT (debt + interest crisis)",
                        (true, false) => "debt crisis",
                        (false, true) => "interest crisis",
                        (false, false) => "none",
                    };
                    let mut debt_line = format!(
                        "total {:.1} [bonds {:.1} | foreign {:.1} @ {:.3}%/d | printed {:.1} @ {:.3}%/d] (crises: {})",
                        nation.total_debt(),
                        nation.bonds_principal(),
                        nation.foreign_debt,
                        nation.foreign_rate * 100.0,
                        nation.debt,
                        nation.interest_rate * 100.0,
                        crisis_text
                    );
                    if nation.in_full_default() || nation.full_default_days > 0 {
                        let grace = nation.default_grace_days(leg_target);
                        debt_line.push_str(&format!(
                            " | Full default: day {} / {}",
                            nation.full_default_days, grace
                        ));
                    }
                    if nation.default_count > 0 {
                        debt_line.push_str(&format!(" | Defaults: {}", nation.default_count));
                    }
                    ui.label(debt_line);
                    ui.end_row();

                    ui.label("Ruler");
                    match nation.ruler {
                        Some(rid) => {
                            ui.horizontal(|ui| {
                                if ui
                                    .link(format!("Pop {rid}"))
                                    .on_hover_text("Open Pop popup.")
                                    .clicked()
                                {
                                    open_ruler = Some(rid);
                                }
                                ui.label(format!("({:.0}% share)", nation.ruler_share * 100.0));
                            });
                        }
                        None => {
                            ui.label("None");
                        }
                    }
                    ui.end_row();

                    ui.label("Personality");
                    let p = &nation.personality;
                    ui.label(format!(
                        "Aggression {:+.2} | Novelty {:+.2} | Centralization {:+.2} | Intervention {:+.2}",
                        p.aggression, p.novelty, p.centralization, p.intervention
                    ));
                    ui.end_row();

                    ui.label("Fiscal");
                    ui.label(format!(
                        "rolling rev {:.1}/day | debt cap {:.1} | debt brake {:.0}% | mil share {:.0}%, sub share {:.0}%",
                        nation.revenue_ema,
                        nation.debt_cap(),
                        nation.debt_brake * 100.0,
                        p.gov_military_share() * 100.0,
                        p.gov_subsidy_share() * 100.0,
                    ));
                    ui.end_row();

                    ui.label("Military");
                    let m = &nation.military;
                    let draft_label = if m.drafting { "active" } else { "off" };
                    ui.label(format!(
                        "size {:.0} (eff {:.1}) / target {:.0} (hired {:.0}, drafted {:.0}) | enf {:.0}% / mil {:.0}% | force {:.1}, armor {:.1} | off {:.0}, def {:.0} | draft: {}, training {:.2}, morale {:.2}",
                        m.size, m.effective_size(), m.target_size, m.hired, m.drafted,
                        m.enforcement_share * 100.0, m.military_share() * 100.0,
                        m.force, m.armor,
                        m.offensive_power(), m.defensive_power(),
                        draft_label, m.training, m.morale
                    ));
                    ui.end_row();

                    ui.label("Last day budget");
                    let day = &nation.last_day;
                    ui.label(format!(
                        "income {:.1} (tax {:.1}) | expenses {:.1} (interest {:.1}, debt paid {:.1}, wages {:.1}, dividend {:.1}, losses {:.1}, goods {:.1})",
                        day.income(), day.tax_collected,
                        day.expenses(), day.interest_paid, day.debt_paid, day.wages_paid, day.ruler_dividend, day.losses_covered, day.goods_bought
                    ));
                    ui.end_row();

                    ui.label("Joined institutions");
                    if nation.institutions.is_empty() {
                        ui.label("(none)");
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            for &iid in &nation.institutions {
                                if ui
                                    .link(institution_name(&self.state, iid))
                                    .on_hover_text("Open in Institutions window.")
                                    .clicked()
                                {
                                    open_inst = Some(iid);
                                }
                            }
                        });
                    }
                    ui.end_row();
                });

            ui.add_space(4.0);
            ui.label(egui::RichText::new("Modules").strong());
            if nation.modules.is_empty() {
                ui.label("(none)");
            } else {
                egui::Grid::new(("gov_modules", nid))
                    .striped(true)
                    .num_columns(6)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("#").strong());
                        ui.label(egui::RichText::new("Law / Module").strong());
                        ui.label(egui::RichText::new("Eff").strong());
                        ui.label(egui::RichText::new("Rev EMA").strong());
                        ui.label(egui::RichText::new("Cost EMA").strong());
                        ui.label(egui::RichText::new("Net EMA").strong());
                        ui.end_row();
                        for (idx, module) in nation.modules.iter().enumerate() {
                            let st = nation.module_stats.get(idx);
                            let rank = st.map(|s| s.priority_rank + 1).unwrap_or(idx + 1);
                            let eff = st.map(|s| s.effectiveness * 100.0).unwrap_or(100.0);
                            let rev = st.map(|s| s.revenue_ema).unwrap_or(0.0);
                            let cost = st.map(|s| s.cost_ema).unwrap_or(0.0);
                            let net = st.map(|s| s.net_ema()).unwrap_or(0.0);
                            ui.label(format!("{rank}"));
                            ui.add(egui::Label::new(module_summary(&self.state, module)).wrap());
                            ui.label(format!("{eff:.0}%"));
                            ui.label(format!("{rev:.2}"));
                            ui.label(format!("{cost:.2}"));
                            ui.label(format!("{net:+.2}"));
                            ui.end_row();
                        }
                    });
            }

            ui.add_space(4.0);
            ui.label(egui::RichText::new(format!("Law history ({})", nation.law_history.len())).strong());
            if nation.law_history.is_empty() {
                ui.label("(no law changes yet)");
            } else {
                egui::ScrollArea::vertical()
                    .id_salt(("gov_law_history", nid))
                    .max_height(160.0)
                    .show(ui, |ui| {
                        egui::Grid::new(("gov_law_history_grid", nid))
                            .striped(true)
                            .num_columns(5)
                            .spacing([10.0, 3.0])
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new("Day").strong());
                                ui.label(egui::RichText::new("Action").strong());
                                ui.label(egui::RichText::new("Law").strong());
                                ui.label(egui::RichText::new("Auth cost").strong());
                                ui.label(egui::RichText::new("Reason").strong());
                                ui.end_row();
                                for entry in nation.law_history.iter().rev() {
                                    ui.label(format!("{}", entry.day));
                                    if entry.action == simpler_economy::game::nation::LawAction::Defaulted {
                                        ui.label(
                                            egui::RichText::new(entry.action.label())
                                                .strong()
                                                .color(egui::Color32::from_rgb(220, 70, 70)),
                                        );
                                    } else {
                                        ui.label(entry.action.label());
                                    }
                                    ui.add(egui::Label::new(&entry.summary).wrap());
                                    if entry.action == simpler_economy::game::nation::LawAction::Defaulted {
                                        ui.label("—");
                                    } else {
                                        ui.label(format!("-{:.2}", entry.authority_cost));
                                    }
                                    ui.add(egui::Label::new(&entry.reason).wrap());
                                    ui.end_row();
                                }
                            });
                    });
            }

            ui.add_space(4.0);
            ui.label(egui::RichText::new("Property").strong());
            let held_goods: Vec<(usize, f64)> = nation
                .property
                .iter()
                .filter(|(_, qty)| **qty > 0.0)
                .map(|(&g, &q)| (g, q))
                .collect();
            if held_goods.is_empty() {
                ui.label("(empty)");
            } else {
                egui::Grid::new(("gov_property", nid))
                    .striped(true)
                    .num_columns(2)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Good").strong());
                        ui.label(egui::RichText::new("Quantity").strong());
                        ui.end_row();
                        for (good, qty) in held_goods {
                            if ui
                                .link(good_name(&self.state, good))
                                .on_hover_text("View in Goods History.")
                                .clicked()
                            {
                                open_good = Some(good);
                            }
                            ui.label(format!("{:.2}", qty));
                            ui.end_row();
                        }
                    });
            }

            let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
            if let Some(hist) = self.nation_history.get(&nid).cloned() {
                let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
                let income: Vec<f64> = hist.iter().map(|d| d.income).collect();
                let expenses: Vec<f64> = hist.iter().map(|d| d.expenses).collect();
                let budget = ChartSpec::stack(format!("government/{}/budget", nid), "Budget", days, vec![
                    Layer::new("income", charts::INCOME, Side::Up, income.into_iter()),
                    Layer::new("expenses", charts::EXPENSES, Side::Down, expenses.into_iter()),
                ])
                .size(size)
                .symmetric();
                ui.add_space(4.0);
                self.chart(ui, budget);
            }
            ui.separator();
        }

        if let Some(rid) = open_ruler {
            if !self.popups.iter().any(|p| matches!(p, Popup::Actor(pid, false) if *pid == rid)) {
                self.popups.push(Popup::Actor(rid, false));
            }
            self.selected_actor = Some((rid, false));
        }
        if let Some(iid) = open_inst {
            self.selected_institution = Some(iid);
            self.show_institutions = true;
        }
        if let Some(good) = open_good {
            self.selected_good = Some(good);
            self.show_goods = true;
        }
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
        egui::ScrollArea::vertical().id_salt("actors_body").auto_shrink([false, false]).show(ui, |ui| {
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
            self.chart_controls(ui, "actors");
        });
        ui.separator();
        let detail_shown = match self.selected_actor {
            Some((id, true)) => self.firm_history.contains_key(&id),
            Some((id, false)) => self.pop_history.contains_key(&id),
            None => false,
        };
        if detail_shown {
            let title = self.section_title("actors/detail");
            self.show_section(ui, "actors/detail", &title);
        }
        if self.actor_tab == 0 {
            self.show_section(ui, "actors/pop-charts", "Pop charts");
            self.show_section(ui, "actors/pop-table", "Pops");
        } else {
            self.show_section(ui, "actors/firm-charts", "Firm charts");
            self.show_section(ui, "actors/firm-table", "Firms");
        }
        self.show_section(ui, "actors/life", "Foundings and deaths");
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
        ui.add(egui::Label::new(format!(
            "{} held. The goods table's supply for it is only what pops offer for sale, not what is held.",
            name
        )).wrap());
        let days: Vec<u64> = self.coin_history.iter().map(|d| d.day).collect();
        let coin = &self.coin_history;
        let held = ChartSpec::stack("goods/coin/held", "Held by actors", days, vec![
            Layer::new("pop", charts::POP, Side::Up, coin.iter().map(|d| d.pops)),
            Layer::new("firm", charts::FIRM, Side::Up, coin.iter().map(|d| d.firms)),
            Layer::new("institution", charts::INSTITUTION, Side::Up, coin.iter().map(|d| d.institutions)),
            Layer::new("nation", charts::NATION, Side::Up, coin.iter().map(|d| d.nations)),
        ]).total("total").size(size);
        let line = |key: &str, title: &str, color, value: fn(&CoinDay) -> f64| {
            ChartSpec::lines(key, title, vec![
                Series::new(0, title, coin.iter().map(|d| (d.day, value(d))).collect()).colored(color),
            ]).size(size)
        };
        let total = line("goods/coin/total", "Total held", charts::SAVINGS, |d| d.pops + d.firms);
        let minted = line("goods/coin/minted", "Minted by production (ledger)", charts::INCOME, |d| d.minted);
        let removed = line("goods/coin/removed", "Removed: destroyed, decayed, pruned (ledger)", charts::EXPENSES, |d| d.removed);
        // The charts and the pooling panel sit side by side. Until the user
        // drags the bar between them, the panel uses the leftover width of
        // the row, so its notes wrap and the table stays on screen. A stored
        // width is used only after a drag.
        let stored_panel = self.section_size.get("goods/coin/panel")
            .map(|v| v.x)
            .filter(|&w| w > 0.0)
            .map(|w| w.clamp(240.0, 1600.0));
        let mut panel_changed = false;
        let mut panel_next = stored_panel.unwrap_or(0.0);
        let mut clear_panel = false;
        ui.horizontal_top(|ui| {
            let charts = ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    self.chart(ui, held);
                    self.chart(ui, total);
                });
                ui.horizontal(|ui| {
                    self.chart(ui, minted);
                    self.chart(ui, removed);
                });
            });
            let split_h = charts.response.rect.height().max(80.0);
            let (handle, resp) = ui.allocate_exact_size(egui::vec2(SECTION_HANDLE, split_h), egui::Sense::click_and_drag());
            let hover = resp.hovered() || resp.dragged();
            if hover {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let color = if hover {
                ui.visuals().widgets.active.bg_fill
            } else {
                ui.visuals().widgets.noninteractive.bg_stroke.color
            };
            let mid = handle.center();
            ui.painter().vline(mid.x, mid.y - 18.0..=mid.y + 18.0, egui::Stroke::new(2.0, color));
            let leftover = ui.available_width().max(SECTION_MIN_W);
            let panel_w = stored_panel.unwrap_or(leftover);
            ui.allocate_ui_with_layout(
                egui::vec2(panel_w, split_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(panel_w);
                    ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                    egui::ScrollArea::vertical()
                        .id_salt("coin_panel_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_max_width(panel_w);
                            self.coin_panel(ui);
                        });
                },
            );
            if resp.double_clicked() {
                clear_panel = true;
            } else if resp.dragged() {
                panel_next = (panel_w - resp.drag_delta().x).clamp(240.0, 1600.0);
                panel_changed = true;
            }
            resp.on_hover_text("Drag to change the width of the coin panel. Double-click to restore its natural width.");
        });
        if clear_panel {
            self.section_size.remove("goods/coin/panel");
        } else if panel_changed {
            self.section_size.insert("goods/coin/panel".to_string(), egui::vec2(panel_next, 0.0));
        }
    }

    /// # Coin Panel
    ///
    /// The ten actors holding the most coin, and why it is not leaving them.
    ///
    /// Above the table is what the ten hold together, raw and as a share of
    /// all coin (pops plus firms, the total the charts count), and what they
    /// took in and spent today. Each row has the actor, its coin and share,
    /// today's coin from sales, which is craft and labor combined, today's
    /// owner pay (pops) or other flow (firms), coin spent, how much is held
    /// back and how much is loose, and why it stopped buying or spending.
    /// A click on the actor selects it.
    fn coin_panel(&mut self, ui: &mut egui::Ui) {
        let Some(currency) = self.state.market.principal() else {
            ui.label("No principal currency.");
            return;
        };
        let mut rows: Vec<(bool, usize, f64)> = Vec::new();
        for (&id, pop) in &self.state.actors.pops {
            rows.push((false, id, pop.holding(currency)));
        }
        for (&id, firm) in &self.state.actors.firms {
            rows.push((true, id, firm.holding(currency)));
        }
        let pops_total: f64 = rows.iter().filter(|r| !r.0).map(|r| r.2).sum();
        let firms_total: f64 = rows.iter().filter(|r| r.0).map(|r| r.2).sum();
        let inst_total: f64 = self.state.actors.institutions.values().map(|i| i.holding(currency)).sum();
        let nation_total: f64 = self.state.actors.nations.values().map(|n| n.holding(currency)).sum();
        let all: f64 = pops_total + firms_total + inst_total + nation_total;
        rows.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
        rows.truncate(10);
        let top: f64 = rows.iter().map(|r| r.2).sum();
        let pct = |v: f64| if all > 0.0 { v / all * 100.0 } else { 0.0 };
        // Notes wrap to the panel's width so they cannot widen it and push
        // the table sideways. The table, if still wider, scrolls on its own.
        let wrap = |ui: &mut egui::Ui, text: egui::WidgetText| {
            ui.add(egui::Label::new(text).wrap());
        };
        wrap(ui, egui::RichText::new("Who holds the coin").strong().into());
        wrap(ui, format!(
            "The top {} pops/firms hold {:.0} coin between them, {:.1}% of all {:.0} (pops {:.0}, firms {:.0}, institutions {:.0}, nations {:.0}).",
            rows.len(), top, pct(top), all, pops_total, firms_total, inst_total, nation_total
        ).into());
        let flows: Vec<CoinFlow> = rows.iter().map(|r| self.coin_flow.get(&(r.0, r.1)).copied().unwrap_or_default()).collect();
        let sales: f64 = flows.iter().map(|f| f.sales_in).sum();
        let spent: f64 = flows.iter().map(|f| f.spent).sum();
        let owner: f64 = rows.iter().filter(|r| !r.0)
            .filter_map(|r| self.state.actors.pops.get(&r.1)).map(|p| p.records.owner_pay).sum();
        wrap(ui, format!(
            "Last turn they took in {:.1} from sales (craft and labor), {:.1} as owner pay (pops), and spent {:.1}.",
            sales, owner, spent
        ).into());
        let mut kinds: Vec<(&'static str, usize)> = Vec::new();
        for (firm, id, _) in &rows {
            let kind = self.coin_stop_kind(*firm, *id);
            match kinds.iter_mut().find(|k| k.0 == kind) {
                Some(k) => k.1 += 1,
                None => kinds.push((kind, 1)),
            }
        }
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        wrap(ui, format!(
            "Stopped by: {}.",
            kinds.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")
        ).into());
        let mut short_of: Vec<(String, usize)> = Vec::new();
        for (firm, id, _) in &rows {
            let Some(pop) = (!*firm).then(|| self.state.actors.pops.get(id)).flatten() else { continue };
            let ShopStop::Short { tier } = pop.shop_stop else { continue };
            let mut seen: HashSet<String> = HashSet::new();
            for (goods, _, offered) in self.unfilled_desires(pop, tier) {
                let Some(first) = goods.first() else { continue };
                let name = format!("{}{}", good_name(&self.state, *first), if offered <= 0.0 { " (none offered)" } else { "" });
                if seen.insert(name.clone()) {
                    match short_of.iter_mut().find(|k| k.0 == name) {
                        Some(k) => k.1 += 1,
                        None => short_of.push((name, 1)),
                    }
                }
            }
        }
        short_of.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        if !short_of.is_empty() {
            wrap(ui, format!(
                "Unfilled desires of the short ones (pops): {}.",
                short_of.iter().take(8).map(|(k, n)| format!("{k} ×{n}")).collect::<Vec<_>>().join(", ")
            ).into());
        }
        ui.add_space(4.0);
        let mut select = None;
        // Horizontal scroll stays on the table alone, so a wide row cannot
        // drag the notes or the rest of the box sideways.
        egui::ScrollArea::horizontal()
            .id_salt("coin_pool_table")
            .auto_shrink([false, true])
            .show(ui, |ui| {
        egui::Grid::new("coin_pool_grid").striped(true).min_col_width(32.0).spacing([6.0, 2.0]).show(ui, |ui| {
            for (head, tip) in [
                ("actor", "Click to select. Pops and firms together."),
                ("role", "Pop: owner of a firm, craft and labor job. Firm: its owner pop and strategy."),
                ("coin", "Coin held, loose and saved, as the charts count it."),
                ("%", "Share of all coin."),
                ("sales", "Coin received last turn for goods and labor sold. This is craft and labor combined."),
                ("pay", "Pop: owner wage and dividends received. Firm: change in coin that trades do not explain (owner pay out is negative; minted coin and capital are positive)."),
                ("spent", "Coin paid to sellers last turn."),
                ("held", "Pop: coin parked as savings. Firm: the dividend buffer plus unreleased founding capital."),
                ("loose", "Coin not held back."),
                ("stopped", "Pop: where the last shop walk stopped. Firm: why the coin was not spent. Hover for more."),
            ] {
                ui.label(head).on_hover_text(tip);
            }
            ui.end_row();
            for (i, (firm, id, coin)) in rows.iter().enumerate() {
                let (firm, id, coin) = (*firm, *id, *coin);
                let name = if firm { format!("firm {id}") } else { format!("pop {id}") };
                if ui.small_button(name).clicked() {
                    select = Some((id, firm));
                }
                let (role, held_back, pay, stop, detail) = self.coin_row_facts(firm, id, currency, coin, &flows[i]);
                ui.allocate_ui(egui::vec2(120.0, ui.spacing().interact_size.y), |ui| {
                    ui.add(egui::Label::new(&role).truncate()).on_hover_text(&role);
                });
                ui.label(format!("{coin:.0}"));
                ui.label(format!("{:.1}%", pct(coin)));
                ui.label(format!("{:.1}", flows[i].sales_in));
                ui.label(format!("{pay:.1}"));
                ui.label(format!("{:.1}", flows[i].spent));
                ui.label(format!("{held_back:.0}"));
                ui.label(format!("{:.0}", (coin - held_back).max(0.0)));
                ui.allocate_ui(egui::vec2(90.0, ui.spacing().interact_size.y), |ui| {
                    ui.add(egui::Label::new(&stop).truncate()).on_hover_text(&detail);
                });
                ui.end_row();
            }
        });
            });
        if let Some((id, firm)) = select {
            if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == id && *f == firm)) {
                self.popups.push(Popup::Actor(id, firm));
            }
            self.selected_actor = Some((id, firm));
        }
    }

    /// # Unfilled Desires
    ///
    /// The desires of `tier` that `pop` did not fill last turn.
    ///
    /// Each is the goods that can fill it, the share filled, and the units of
    /// those goods offered on the market last turn. An offer of 0 means no one
    /// was selling it.
    fn unfilled_desires(&self, pop: &Pop, tier: u8) -> Vec<(Vec<usize>, f64, f64)> {
        let Some(desires) = pop.desires.get(tier as usize) else { return Vec::new() };
        desires.iter().filter_map(|desire| {
            let filled: f64 = desire.last_fill.iter().map(|(good, units)| {
                let eff = desire.target.iter().find(|t| t.good == *good).map(|t| t.efficiency).unwrap_or(1.0);
                units * eff
            }).sum();
            if desire.amount <= 0.0 || filled + 1e-9 >= desire.amount {
                return None;
            }
            let goods: Vec<usize> = desire.target.iter().map(|t| t.good).collect();
            let offered: f64 = goods.iter()
                .filter_map(|g| self.state.market.goods.get(g)).map(|row| row.offered).sum();
            Some((goods, filled / desire.amount, offered))
        }).collect()
    }

    /// # Coin Stop Kind
    ///
    /// One word for why the actor is not spending its coin, to count rows by.
    fn coin_stop_kind(&self, firm: bool, id: usize) -> &'static str {
        if firm {
            let Some(f) = self.state.actors.firms.get(&id) else { return "gone" };
            return if f.dead {
                "dead"
            } else if f.purse_cut > 1e-9 {
                "purse-capped"
            } else {
                match f.strategy.mode {
                    StrategyMode::Hold => "hold",
                    StrategyMode::Grow => "grow",
                    StrategyMode::Shrink => "shrink",
                }
            };
        }
        match self.state.actors.pops.get(&id).map(|p| p.shop_stop) {
            Some(ShopStop::Idle) => "idle",
            Some(ShopStop::Finished) => "finished",
            Some(ShopStop::Purse { .. }) => "purse",
            Some(ShopStop::Transport { .. }) => "transport",
            Some(ShopStop::Short { .. }) => "short",
            Some(ShopStop::Savings { .. }) => "savings",
            None => "gone",
        }
    }

    /// # Coin Row Facts
    ///
    /// The role, the coin held back, the owner pay or other flow, the short
    /// stop text and the long stop text for one row of [`Self::coin_panel`].
    ///
    /// A pop holds back its saved coin. A firm holds back the dividend buffer
    /// (`dividend_buffer_days` of its running cost) and the founding capital
    /// not yet released, each capped by the coin it has.
    fn coin_row_facts(&self, firm: bool, id: usize, currency: usize, coin: f64, flow: &CoinFlow) -> (String, f64, f64, String, String) {
        let state = &self.state;
        if !firm {
            let Some(pop) = state.actors.pops.get(&id) else {
                return ("gone".into(), 0.0, 0.0, "gone".into(), String::new());
            };
            let (craft, labor) = job_names(state, id);
            let owns = self.entities.get(&ActorKey::Pop(id)).and_then(|e| e.owns);
            let role = match owns {
                Some(fid) => format!("owner of firm {fid}; {craft}/{labor}"),
                None => format!("{craft}/{labor}"),
            };
            let saved = pop.savings().get(&currency).copied().unwrap_or(0.0).min(coin);
            let target = pop.records.save_target;
            let day_cost = pop.day_savings(&state.market);
            let name = |g: usize| good_name(state, g);
            let mut stop = pop.shop_stop.label(name);
            let mut unfilled_text = String::new();
            if let ShopStop::Short { tier } = pop.shop_stop {
                let unfilled = self.unfilled_desires(pop, tier);
                if let Some((goods, _, offered)) = unfilled.first() {
                    let names: Vec<String> = goods.iter().take(2).map(|g| good_name(state, *g)).collect();
                    stop = format!("{stop}: {}{}", names.join("/"), if *offered <= 0.0 { " (none offered)" } else { "" });
                }
                for (goods, frac, offered) in unfilled.iter().take(6) {
                    let names: Vec<String> = goods.iter().take(3).map(|g| good_name(state, *g)).collect();
                    unfilled_text.push_str(&format!("\n  {} filled {:.0}%, {:.1} offered on the market", names.join("/"), frac * 100.0, offered));
                }
                if !unfilled_text.is_empty() {
                    unfilled_text = format!("\nDesires not filled:{unfilled_text}");
                }
            }
            let why = match pop.shop_stop {
                ShopStop::Idle => "Did not shop.".to_string(),
                ShopStop::Finished => "Bought every tier it wants, including the top luxury level, and reached its top savings target. The rest of its coin has nothing left to buy.".to_string(),
                ShopStop::Purse { good } => format!("Its loose coin could not pay for the next unit of {}. It is out of budget; the saved coin is not spent.", name(good)),
                ShopStop::Transport { good } => format!("Its transport cover could not move the next unit of {}.", name(good)),
                ShopStop::Short { tier } => format!("Stopped on the {} desire tier with coin left. The goods it wants are not on offer in enough supply: a shortage, not a budget limit.", match tier { 0 => "basic", 1 => "common", _ => "luxury" }),
                ShopStop::Savings { days } => format!("Buying done up to the savings phase, which wants {days} days of basic desires saved. It is still short of that target and holds its coin."),
            };
            let detail = format!(
                "{why}{unfilled_text}\nSavings target {target:.0} coin (one day of basic desires costs {day_cost:.1}). Saved {saved:.0}, loose {:.0}.",
                (coin - saved).max(0.0)
            );
            return (role, saved, pop.records.owner_pay, stop, detail);
        }
        let Some(f) = state.actors.firms.get(&id) else {
            return ("gone".into(), 0.0, 0.0, "gone".into(), String::new());
        };
        let config = &state.factuals.config.firm;
        let owner = self.owner_pop_of(id).map(|p| format!("pop {p}")).unwrap_or_else(|| "no owner".into());
        let mode = match f.strategy.mode {
            StrategyMode::Hold => "hold",
            StrategyMode::Grow => "grow",
            StrategyMode::Shrink => "shrink",
        };
        let role = format!("owner {owner}; {mode}");
        let buffer = config.dividend_buffer_days * f.buffer_cost;
        let start = if config.found_hold_days > 0 {
            f.starting_capital.unwrap_or(0.0) * f.held_days.min(config.found_hold_days) as f64 / config.found_hold_days as f64
        } else {
            0.0
        };
        let held_back = (buffer + start).min(coin);
        let mut parts: Vec<String> = Vec::new();
        if f.dead {
            parts.push("dead".into());
        }
        if f.purse_cut > 1e-9 {
            parts.push(format!("plan cut {:.1} runs by purse", f.purse_cut));
        }
        parts.push(format!("mode {mode}"));
        if held_back > 0.0 {
            parts.push(format!("buffer {held_back:.0} held"));
        }
        let excess = (coin - held_back).max(0.0);
        let stop = parts.join(", ");
        let span = simpler_economy::game::personality::plan_days(&f.personality);
        let plan = if let Some(step) = f.plan.active() {
            format!("Step: {:?}\nFund {:.0}  aim {:.1}  day {}/{}\n", step, f.plan.fund, f.plan.aim, f.plan.elapsed, span)
        } else {
            "Plan: none\n".to_string()
        };
        let base = simpler_economy::game::personality::firm_step_weights(&f.personality);
        let w = simpler_economy::game::personality::leaned_weights(base, true, f.starve_days > 0, f.plan.last_kind);
        let names = ["save", "add", "drop", "gather", "price", "sales", "cut-cost", "buyback", "reissue", "acquire", "research"];
        let weights: String = names.iter().zip(w.iter()).map(|(n, v)| format!("{n} {v:.1}")).collect::<Vec<_>>().join(", ");
        let detail = format!(
            "{}Strategy mode {mode}; intent {:?}.\n{plan}Aggression {:.2}  novelty {:.2}\nNext: {weights}\nPlan capped by purse: {:.2} runs cut last planning.\nDividend buffer {:.0} ({} days of running cost {:.1}) plus unreleased founding capital {:.0}. Coin above that, {excess:.0}, pays out up to {:.1}x the recent margin a day, or a share of it from {:.0}% that grows with the purse and its {} days over, as a dividend.\nOther flow last turn is the change in coin that trades do not explain: owner pay out is negative, minted coin and capital positive.",
            if f.dead { "Dead: it could not fund one run of its first line, so it neither shops nor pays. Its coin sits.\n" } else { "" },
            f.strategy.intent, f.personality.aggression, f.personality.novelty, f.purse_cut, buffer, config.dividend_buffer_days, f.buffer_cost, start, config.excess_profit_multiple, config.excess_share_base * 100.0, f.days_over
        );
        (role, held_back, flow.other_net, stop, detail)
    }

    /// # Pop Chart
    ///
    /// One chart of every shown pop by `value`. Left-click selects a pop and
    /// right-click hides it.
    fn pop_chart(&mut self, ui: &mut egui::Ui, name: &str, title: &str, size: egui::Vec2, value: impl Fn(&PopDay) -> f64) {
        let spec = ChartSpec::lines(format!("actors/pops/{name}"), title, self.pop_series(value))
            .size(size)
            .clickable();
        let action = self.chart(ui, spec);
        self.hide_actor(action);
    }

    /// # Firm Chart
    ///
    /// One chart of every shown firm by `value`, clicked like [`Self::pop_chart`].
    fn firm_chart(&mut self, ui: &mut egui::Ui, name: &str, title: &str, size: egui::Vec2, value: impl Fn(&FirmDay) -> f64) {
        let spec = ChartSpec::lines(format!("actors/firms/{name}"), title, self.firm_series(value))
            .size(size)
            .clickable();
        let action = self.chart(ui, spec);
        self.hide_actor(action);
    }

    /// # Firm Detail Charts
    ///
    /// Wealth, reserve and budget for firm `id`.
    fn firm_detail_charts(&mut self, ui: &mut egui::Ui, id: usize, size: egui::Vec2) {
        let Some(hist) = self.firm_history.get(&id) else { return };
        let line = |name: &str, title: &str, color, value: fn(&FirmDay) -> f64| {
            ChartSpec::lines(format!("actors/firm-detail/{name}"), title, vec![
                Series::new(id, title, hist.iter().map(|d| (d.day, value(d))).collect()).colored(color),
            ]).size(size)
        };
        let wealth = line("wealth", "Wealth (goods at market price)", charts::LINE, |d| d.savings);
        let reserve = line("reserve", "Reserve", charts::SAVINGS, |d| d.reserve_rate);
        let budget = ChartSpec::stack(
            "actors/firm-detail/budget", "Budget",
            hist.iter().map(|d| d.day).collect(),
            vec![
                Layer::new("income", charts::INCOME, Side::Up, hist.iter().map(|d| d.income)),
                Layer::new("coin", charts::INCOME, Side::Up, hist.iter().map(|d| d.coin)),
                Layer::new("assets", charts::SAVINGS, Side::Up, hist.iter().map(|d| d.assets)),
                Layer::new("expenses", charts::EXPENSES, Side::Down, hist.iter().map(|d| d.expenses)),
            ],
        ).size(egui::vec2(size.x * 2.0 + 20.0, size.y * 1.1)).symmetric();
        ui.horizontal(|ui| {
            self.chart(ui, wealth);
            self.chart(ui, reserve);
        });
        self.chart(ui, budget);
        self.shareholder_panel(ui, id);
    }

    /// # Pop Detail Charts
    ///
    /// Size, migration, time use, standard of living and budget for pop `id`.
    fn pop_detail_charts(&mut self, ui: &mut egui::Ui, id: usize, size: egui::Vec2) {
        let Some(hist) = self.pop_history.get(&id) else { return };
        let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
        let line = |name: &str, title: &str, color, value: fn(&PopDay) -> f64| {
            ChartSpec::lines(format!("actors/pop-detail/{name}"), title, vec![
                Series::new(id, title, hist.iter().map(|d| (d.day, value(d))).collect()).colored(color),
            ]).size(size)
        };
        let pop_size = line("size", "Size", charts::LINE, |d| d.size);
        let migration = line("migration", "Migration", charts::LINE_ALT, |d| d.migration);
        // Subsistence, craft and labor are shares of the pop's time.
        let time = ChartSpec::stack("actors/pop-detail/time", "Time", days.clone(), vec![
            Layer::new("sub", charts::TIME_SUBSISTENCE, Side::Up, hist.iter().map(|d| d.subsistence_pct)),
            Layer::new("craft", charts::CRAFT, Side::Up, hist.iter().map(|d| d.craft_pct)),
            Layer::new("labor", charts::LABOR, Side::Up, hist.iter().map(|d| d.labor_pct)),
        ]).y_range(0.0, 1.0).percent().size(size);
        // Each tier fills to 1 at most, so the three stack to 3.
        let sol = ChartSpec::stack("actors/pop-detail/sol", "SOL", days.clone(), vec![
            Layer::new("basic", charts::TIER_BASIC, Side::Up, hist.iter().map(|d| d.basic)),
            Layer::new("common", charts::TIER_COMMON, Side::Up, hist.iter().map(|d| d.common)),
            Layer::new("luxury", charts::TIER_LUXURY, Side::Up, hist.iter().map(|d| d.luxury)),
        ]).y_range(0.0, 3.0).total("SOL").size(size);
        let budget = ChartSpec::stack("actors/pop-detail/budget", "Budget", days, vec![
            Layer::new("income", charts::INCOME, Side::Up, hist.iter().map(|d| d.income)),
            Layer::new("subsistence", charts::SUBSISTENCE, Side::Up, hist.iter().map(|d| d.subsistence_income)),
            Layer::new("coin", charts::INCOME, Side::Up, hist.iter().map(|d| d.coin)),
            Layer::new("assets", charts::SAVINGS, Side::Up, hist.iter().map(|d| d.assets)),
            Layer::new("expenses", charts::EXPENSES, Side::Down, hist.iter().map(|d| d.expenses)),
        ]).size(size).symmetric();
        ui.horizontal(|ui| {
            self.chart(ui, pop_size);
            self.chart(ui, migration);
        });
        ui.horizontal(|ui| {
            self.chart(ui, time);
            self.chart(ui, sol);
            self.chart(ui, budget);
        });
        self.pop_ownership_panel(ui, id);
    }

    /// Shareholders of firm `id`: who holds its share good and how many.
    fn shareholder_panel(&mut self, ui: &mut egui::Ui, firm_id: usize) {
        use simpler_economy::game::share::share_id;
        let sid = share_id(firm_id);
        let treasury = self.state.actors.firms.get(&firm_id).map(|f| f.holding(sid)).unwrap_or(0.0);
        let mut holders: Vec<(usize, f64)> = self.state.actors.pops.iter()
            .filter_map(|(&pid, pop)| {
                let held = pop.holding(sid);
                (held >= 1.0).then_some((pid, held))
            })
            .collect();
        let pop_held: f64 = holders.iter().map(|(_, n)| n).sum();
        let outstanding = pop_held + treasury;
        ui.separator();
        ui.label(format!("Shares: {outstanding:.0} outstanding, {treasury:.0} treasury"));
        holders.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        if holders.is_empty() && treasury < 1.0 {
            ui.label("No shareholders.");
            return;
        }
        for (pid, held) in holders {
            let pct = if outstanding > 0.0 { held / outstanding * 100.0 } else { 0.0 };
            ui.horizontal(|ui| {
                if ui.small_button(format!("pop {pid}")).clicked() {
                    if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == pid && !*f)) {
                        self.popups.push(Popup::Actor(pid, false));
                    }
                    self.selected_actor = Some((pid, false));
                }
                ui.label(format!("{held:.0} shares ({pct:.0}%)"));
            });
        }
        if treasury >= 1.0 {
            let pct = if outstanding > 0.0 { treasury / outstanding * 100.0 } else { 0.0 };
            ui.label(format!("  firm {firm_id} (treasury): {treasury:.0} ({pct:.0}%)"));
        }
    }

    /// Auction goods and shares this pop holds.
    fn pop_ownership_panel(&self, ui: &mut egui::Ui, pop_id: usize) {
        let Some(pop) = self.state.actors.pops.get(&pop_id) else { return };
        ui.separator();
        ui.label("Owns:");
        let mut rows: Vec<(usize, f64, String)> = pop.property.iter()
            .filter(|(good, row)| row.quantity >= 1.0 && self.state.factuals.get_good(**good).is_some_and(|g| g.is_auctioned() || g.is_share()))
            .map(|(&good, row)| {
                let name = self.state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {good}"));
                (good, row.quantity, name)
            })
            .collect();
        rows.sort_by(|a, b| a.2.cmp(&b.2));
        if rows.is_empty() {
            ui.label("  nothing auctioned");
            return;
        }
        for (_good, qty, name) in rows {
            ui.label(format!("  {name}: {qty:.0}"));
        }
    }

    /// Auction goods and who holds them.
    fn auction_owners_section(&self, ui: &mut egui::Ui) {
        let auctioned: Vec<usize> = self.state.factuals.each_good()
            .filter(|g| g.is_auctioned() || g.is_share())
            .map(|g| g.id)
            .collect();
        if auctioned.is_empty() {
            ui.label("No auction goods.");
            return;
        }
        egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
            for &good in &auctioned {
                let name = self.state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {good}"));
                let price = self.state.market.price(good);
                ui.separator();
                ui.label(format!("{name} (id {good}) — price {price:.2}"));
                let mut holders: Vec<(String, f64)> = Vec::new();
                for (&pid, pop) in &self.state.actors.pops {
                    let held = pop.holding(good);
                    if held >= 1.0 {
                        holders.push((format!("pop {pid}"), held));
                    }
                }
                for (&fid, firm) in &self.state.actors.firms {
                    let held = firm.holding(good);
                    if held >= 1.0 {
                        holders.push((format!("firm {fid} (treasury)"), held));
                    }
                }
                holders.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                if holders.is_empty() {
                    ui.label("  nobody holds it");
                } else {
                    for (who, qty) in holders {
                        ui.label(format!("  {who}: {qty:.0}"));
                    }
                }
            }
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
        egui::ScrollArea::vertical().id_salt("pop_table").auto_shrink([false, false]).max_height(ui.available_height().max(80.0)).show(ui, |ui| {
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
        egui::ScrollArea::vertical().id_salt("firm_table").auto_shrink([false, false]).max_height(ui.available_height().max(80.0)).show(ui, |ui| {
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

    /// # Show Floated
    ///
    /// Opens every popped section in its own native window.
    ///
    /// Each section is drawn by [`Self::render_section`], the same function
    /// its docked form calls, inside the shared window frame of
    /// [`Self::show_native`]. Closing the window or pressing Dock back docks
    /// the section again.
    fn show_floated(&mut self, ctx: &egui::Context) {
        let mut keys: Vec<String> = self.floated.iter().cloned().collect();
        keys.sort();
        for key in keys {
            let title = self.section_title(&key);
            let scale = self.chart_scale;
            let size = match key.as_str() {
                "goods/totals" => [1020.0 * scale, 600.0 * scale],
                "goods/coin" => [1560.0 * scale.max(1.0), 560.0 * scale],
                "goods/detail" => [720.0 * scale, 520.0 * scale],
                "goods/actors" => [520.0, 480.0],
                "goods/table" => [720.0, 560.0],
                "actors/detail" => [980.0, 640.0],
                "actors/pop-charts" | "actors/firm-charts" => [980.0, 560.0],
                "actors/pop-table" | "actors/firm-table" => [1100.0, 500.0],
                "actors/life" => [520.0, 400.0],
                "institutions/list" => [620.0, 420.0],
                "institutions/detail" => [560.0 * scale, 540.0 * scale],
                "government/overview" => [780.0 * scale, 640.0 * scale],
                _ => [720.0 * scale, 520.0 * scale],
            };
            let scope = section_chart_scope(&key);
            let exit = self.show_native(ctx, &format!("section/{key}"), &title, size, |this, ui| {
                if let Some(scope) = scope {
                    ui.horizontal(|ui| this.chart_controls(ui, scope));
                    ui.separator();
                }
                egui::ScrollArea::both()
                    .id_salt(format!("float_{key}"))
                    .auto_shrink([false, false])
                    .show(ui, |ui| this.render_section(ui, &key));
            });
            if exit != NativeExit::Open {
                self.floated.remove(&key);
            }
        }
    }

    /// # Show Native
    ///
    /// Shows `body` in its own native window and reports how it ended.
    ///
    /// Every popped window goes through here, so they share one look. The
    /// shared style is applied to the window's context, the content sits on
    /// the same panel as the main window's, and the first row is a Dock back
    /// button. Closing the window reports [`NativeExit::Closed`] and the
    /// button [`NativeExit::Docked`].
    fn show_native(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        title: &str,
        size: [f32; 2],
        mut body: impl FnMut(&mut Self, &mut egui::Ui),
    ) -> NativeExit {
        let mut exit = NativeExit::Open;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(id),
            egui::ViewportBuilder::default()
                .with_title(title)
                .with_inner_size(size)
                .with_min_inner_size([360.0, 240.0]),
            |ui, _class| {
                apply_style(ui.ctx());
                if ui.input(|i| i.viewport().close_requested()) {
                    exit = NativeExit::Closed;
                }
                egui::CentralPanel::default().show(ui, |ui| {
                    if ui.button("Dock back").on_hover_text("Close this window and put its contents back where they came from.").clicked() {
                        exit = NativeExit::Docked;
                    }
                    ui.separator();
                    body(self, ui);
                });
            },
        );
        exit
    }

    /// # Render Section
    ///
    /// Draws the body of the section `key`. The docked and the popped form
    /// both call this, so they cannot drift apart.
    fn render_section(&mut self, ui: &mut egui::Ui, key: &str) {
        let size = egui::vec2(320.0 * self.chart_scale, 180.0 * self.chart_scale);
        match key {
            "goods/compare" => self.goods_compare_charts(ui, size),
            "goods/totals" => self.market_total_charts(ui, size),
            "goods/coin" => self.coin_section(ui, size),
            "goods/detail" => match self.selected_good {
                Some(id) => {
                    ui.horizontal(|ui| self.good_detail_charts(ui, id, size));
                }
                None => {
                    ui.label("Select a good in the goods window to see its detail.");
                }
            },
            "goods/actors" => match self.selected_good {
                Some(id) => self.good_actor_tables(ui, id, size),
                None => {
                    ui.label("Select a good in the goods window to see its producers and buyers.");
                }
            },
            "goods/table" => self.goods_table_section(ui),
            "auction/owners" => self.auction_owners_section(ui),
            "actors/detail" => self.actor_detail_section(ui),
            "actors/pop-charts" => self.pop_charts_section(ui),
            "actors/firm-charts" => self.firm_charts_section(ui),
            "actors/pop-table" => self.pop_table(ui),
            "actors/firm-table" => self.firm_table(ui),
            "actors/life" => self.life_table(ui),
            "institutions/list" => self.institutions_list_section(ui),
            "institutions/detail" => match self.selected_institution {
                Some(id) => self.institution_detail_body(ui, id),
                None => {
                    ui.label("Select an institution to see its detail.");
                }
            },
            "government/overview" => self.government_overview_section(ui),
            other => {
                ui.label(other);
            }
        }
    }

    /// # Actor Detail Section
    ///
    /// The detail charts of the selected pop or firm.
    fn actor_detail_section(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
        if let Some((id, firm)) = self.selected_actor {
            ui.horizontal(|ui| {
                let label = if firm { format!("Firm {id}") } else { format!("Pop {id}") };
                ui.label(label);
                if firm {
                    if let Some(f) = self.state.actors.firms.get(&id) {
                        if let Some(step) = f.plan.active() {
                            ui.label(format!("{:?}  day {}/{}", step, f.plan.elapsed, simpler_economy::game::personality::plan_days(&f.personality)));
                        }
                    }
                } else if let Some(pop) = self.state.actors.pops.get(&id) {
                    ui.label(format!("{:?}  day {}/{}", pop.goal, pop.goal_elapsed, pop.goal_span));
                }
                if ui.button("Details").on_hover_text("Open the full detail window for this actor.").clicked() {
                    if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == id && *f == firm)) {
                        self.popups.push(Popup::Actor(id, firm));
                    }
                }
            });
        }
        match self.selected_actor {
            Some((id, true)) if self.firm_history.contains_key(&id) => self.firm_detail_charts(ui, id, size),
            Some((id, false)) if self.pop_history.contains_key(&id) => self.pop_detail_charts(ui, id, size),
            _ => {
                ui.label("Click a pop or firm id in a table to see its detail.");
            }
        }
    }

    /// # Pop Charts Section
    ///
    /// The charts that compare every shown pop.
    fn pop_charts_section(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 150.0 * self.chart_scale);
        ui.horizontal(|ui| {
            self.pop_chart(ui, "income", "Income", size, |d| d.income);
            self.pop_chart(ui, "expenses", "Expenses", size, |d| d.expenses);
            self.pop_chart(ui, "coin", "Coin savings", size, |d| d.coin);
            self.pop_chart(ui, "assets", "Asset savings", size, |d| d.assets);
        });
        ui.horizontal(|ui| {
            self.pop_chart(ui, "sol", "SOL", size, |d| d.sol);
            self.pop_chart(ui, "size", "Size", size, |d| d.size);
            self.pop_chart(ui, "growth", "Growth", size, |d| d.growth);
        });
    }

    /// # Firm Charts Section
    ///
    /// The charts that compare every shown firm.
    fn firm_charts_section(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 150.0 * self.chart_scale);
        ui.horizontal(|ui| {
            self.firm_chart(ui, "income", "Income", size, |d| d.income);
            self.firm_chart(ui, "expenses", "Expenses", size, |d| d.expenses);
            self.firm_chart(ui, "pnl", "P&L", size, |d| d.profits);
        });
        ui.horizontal(|ui| {
            self.firm_chart(ui, "coin", "Coin", size, |d| d.coin);
            self.firm_chart(ui, "assets", "Assets", size, |d| d.assets);
            self.firm_chart(ui, "reserve", "Reserve", size, |d| d.reserve_rate);
        });
    }


    /// # Goods Table Section
    ///
    /// The goods table, with its sticky header and sort buttons.
    ///
    /// The search box is here so it comes along when the table is popped.
    /// Left-click a name to select it. Right-click hides it.
    /// Currency tab: coin charts and the active currencies.
    fn currency_tab(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
        self.coin_section(ui, size);
        ui.separator();
        let currencies: Vec<usize> = self.state.market.currencies().to_vec();
        if currencies.is_empty() {
            ui.label("No currencies.");
            return;
        }
        ui.label("Active currencies");
        egui::Grid::new("currency_table").striped(true).min_col_width(80.0).show(ui, |ui| {
            for h in ["Currency", "Price", "Held (pops)", "Held (firms)", "Offered"] {
                ui.label(h);
            }
            ui.end_row();
            for &id in &currencies {
                let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
                let price = self.state.market.price(id);
                let mut pops = 0.0;
                let mut firms = 0.0;
                for pop in self.state.actors.pops.values() { pops += pop.holding(id); }
                for firm in self.state.actors.firms.values() { firms += firm.holding(id); }
                let offered = self.state.market.goods.get(&id).map(|r| r.offered).unwrap_or(0.0);
                if ui.small_button(&name).clicked() { self.selected_good = Some(id); }
                ui.label(format!("{price:.3}"));
                ui.label(format!("{pops:.0}"));
                ui.label(format!("{firms:.0}"));
                ui.label(format!("{offered:.0}"));
                ui.end_row();
            }
        });
        if let Some(id) = self.selected_good {
            if currencies.contains(&id) {
                if let Some(hist) = self.history.get(&id) {
                    let hist: Vec<_> = hist.iter().cloned().collect();
                    ui.separator();
                    ui.horizontal(|ui| {
                        self.chart(ui, ChartSpec::lines(format!("cur/{id}/price"), "Price", vec![
                            Series::new(id, "price", hist.iter().map(|d| (d.day, d.price)).collect()),
                        ]).size(size));
                        self.chart(ui, ChartSpec::lines(format!("cur/{id}/volume"), "Volume", vec![
                            Series::new(id, "traded", hist.iter().map(|d| (d.day, d.trade)).collect()),
                        ]).size(size));
                    });
                }
            }
        }
    }

    /// Auction goods tab: combined charts, detail above the table.
    fn auction_tab(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
        let auctioned: Vec<usize> = self.state.factuals.each_good()
            .filter(|g| (g.is_auctioned() || g.is_share()) && g.id != simpler_economy::game::good::SHARE_BASE)
            .map(|g| g.id)
            .collect();
        if auctioned.is_empty() {
            ui.label("No auction goods.");
            return;
        }
        // Combined charts
        let price_series: Vec<Series> = auctioned.iter().filter_map(|&id| {
            let hist = self.history.get(&id)?;
            let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
            Some(Series::new(id, &name, hist.iter().map(|d| (d.day, d.price)).collect()))
        }).collect();
        let vol_series: Vec<Series> = auctioned.iter().filter_map(|&id| {
            let hist = self.history.get(&id)?;
            let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
            Some(Series::new(id, &name, hist.iter().map(|d| (d.day, d.trade)).collect()))
        }).collect();
        let rev_series: Vec<Series> = auctioned.iter().map(|&id| {
            let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
            let points: Vec<(u64, f64)> = self.history.get(&id)
                .map(|h| h.iter().map(|d| (d.day, d.price)).collect())
                .unwrap_or_default();
            Series::new(id, &name, points)
        }).collect();
        ui.horizontal(|ui| {
            if !price_series.is_empty() {
                let spec = ChartSpec::lines("auction/prices", "Prices", price_series).size(size).clickable();
                let action = self.chart(ui, spec);
                self.handle_chart(action);
            }
            if !vol_series.is_empty() {
                self.chart(ui, ChartSpec::lines("auction/volume", "Volume traded", vol_series).size(size));
            }
        });
        // Detail for selected, above the table
        if let Some(id) = self.selected_good {
            if auctioned.contains(&id) {
                ui.separator();
                let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
                ui.horizontal(|ui| {
                    ui.label(format!("{name}"));
                    ui.label(format!("price {:.2}", self.state.market.price(id)));
                    ui.label(format!("revenue {:.1}", self.auction_revenue(id)));
                });
                if let Some(hist) = self.history.get(&id) {
                    let hist: Vec<_> = hist.iter().cloned().collect();
                    ui.horizontal(|ui| {
                        self.chart(ui, ChartSpec::lines(format!("auction/{id}/price"), "Price", vec![
                            Series::new(id, "price", hist.iter().map(|d| (d.day, d.price)).collect()),
                        ]).size(size));
                        self.chart(ui, ChartSpec::lines(format!("auction/{id}/volume"), "Volume", vec![
                            Series::new(id, "traded", hist.iter().map(|d| (d.day, d.trade)).collect()),
                        ]).size(size));
                    });
                }
                if let Some(rec) = self.state.market.auction_records.get(&id) {
                    let hist: Vec<_> = rec.history.iter().cloned().collect();
                    ui.label(format!("revenue {:.2}  liquidation {:.1}  trend {:.3}", rec.revenue, rec.liquidation, rec.trend));
                    if !hist.is_empty() {
                        ui.horizontal(|ui| {
                            self.chart(ui, ChartSpec::lines(format!("auction/{id}/revenue"), "Revenue", vec![
                                Series::new(id, "revenue", hist.iter().map(|d| (d.day, d.revenue)).collect()),
                            ]).size(size));
                            self.chart(ui, ChartSpec::lines(format!("auction/{id}/liq"), "Liquidation", vec![
                                Series::new(id, "liquidation", hist.iter().map(|d| (d.day, d.liquidation)).collect()),
                            ]).size(size));
                        });
                    }
                }
                // Owners
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label("Owners:");
                        egui::Grid::new(format!("owners_{id}")).striped(true).min_col_width(60.0).show(ui, |ui| {
                            ui.label("actor"); ui.label("held"); ui.end_row();
                            for (pid, pop) in &self.state.actors.pops {
                                let held = pop.holding(id);
                                if held >= 1.0 {
                                    ui.label(format!("pop {pid}"));
                                    ui.label(format!("{held:.0}"));
                                    ui.end_row();
                                }
                            }
                            for (fid, firm) in &self.state.actors.firms {
                                let held = firm.holding(id);
                                if held >= 1.0 {
                                    ui.label(format!("firm {fid}"));
                                    ui.label(format!("{held:.0}"));
                                    ui.end_row();
                                }
                            }
                        });
                    });
                    ui.vertical(|ui| {
                        ui.label("Bids and asks:");
                        let h = size.y * 2.0;
                        egui::ScrollArea::vertical().id_salt(format!("ba_scroll_{id}")).max_height(h).show(ui, |ui| {
                        egui::Grid::new(format!("ba_{id}")).striped(true).min_col_width(60.0).show(ui, |ui| {
                            ui.label("actor"); ui.label("bid"); ui.label("ask"); ui.end_row();
                            for (pid, pop) in &self.state.actors.pops {
                                if let Some(note) = pop.auction_notes.get(&id) {
                                    if note.bid > 0.0 || note.ask > 0.0 {
                                        ui.label(format!("pop {pid}"));
                                        ui.label(format!("{:.2}", note.bid));
                                        ui.label(format!("{:.2}", note.ask));
                                        ui.end_row();
                                    }
                                }
                            }
                            for (fid, firm) in &self.state.actors.firms {
                                if let Some(note) = firm.auction_notes.get(&id) {
                                    if note.bid > 0.0 || note.ask > 0.0 {
                                        ui.label(format!("firm {fid}"));
                                        ui.label(format!("{:.2}", note.bid));
                                        ui.label(format!("{:.2}", note.ask));
                                        ui.end_row();
                                    }
                                }
                            }
                        });
                        }); // scroll
                    });
                });
            }
        }
        ui.separator();
        // Summary table
        egui::Grid::new("auction_summary").striped(true).min_col_width(80.0).show(ui, |ui| {
            for h in ["Good", "Price", "Volume", "Revenue", "Liquidation", "Trend", "Bids", "Asks"] {
                ui.label(h);
            }
            ui.end_row();
            for &good in &auctioned {
                let name = self.state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("{good}"));
                let price = self.state.market.price(good);
                let volume = self.history.get(&good).and_then(|h| h.back()).map(|d| d.trade).unwrap_or(0.0);
                let revenue = self.auction_revenue(good);
                let rec = self.state.market.auction_records.get(&good);
                let liq = rec.map(|r| r.liquidation).unwrap_or(0.0);
                let trend = rec.map(|r| r.trend).unwrap_or(0.0);
                let mut bids = 0;
                let mut asks = 0;
                for pop in self.state.actors.pops.values() {
                    if let Some(note) = pop.auction_notes.get(&good) {
                        if note.bid > 0.0 { bids += 1; }
                        if note.ask > 0.0 { asks += 1; }
                    }
                }
                for firm in self.state.actors.firms.values() {
                    if let Some(note) = firm.auction_notes.get(&good) {
                        if note.bid > 0.0 { bids += 1; }
                        if note.ask > 0.0 { asks += 1; }
                    }
                }
                if ui.small_button(&name).clicked() {
                    self.selected_good = Some(good);
                }
                ui.label(format!("{price:.2}"));
                ui.label(format!("{volume:.0}"));
                ui.label(format!("{revenue:.1}"));
                ui.label(format!("{liq:.1}"));
                ui.label(format!("{trend:.3}"));
                ui.label(format!("{bids}"));
                ui.label(format!("{asks}"));
                ui.end_row();
            }
        });
    }

        /// Revenue for one auction good today.
    ///
    /// Land: sum of each holder's daily land-use stream times units held.
    /// Shares: the dividend the firm paid today.
    fn auction_revenue(&self, good: usize) -> f64 {
        let is_share = self.state.factuals.get_good(good).is_some_and(|g| g.is_share());
        if is_share {
            let firm_id = good.saturating_sub(simpler_economy::game::good::SHARE_BASE);
            return self.state.actors.firms.get(&firm_id).map(|f| f.budget.dividend).unwrap_or(0.0);
        }
        // Land and other auctioned goods: daily stream from notes times held.
        let mut total = 0.0;
        for pop in self.state.actors.pops.values() {
            let held = pop.holding(good);
            if held > 0.0 {
                if let Some(note) = pop.auction_notes.get(&good) {
                    total += note.daily * held;
                }
            }
        }
        for firm in self.state.actors.firms.values() {
            let held = firm.holding(good);
            if held > 0.0 {
                if let Some(note) = firm.auction_notes.get(&good) {
                    total += note.daily * held;
                }
            }
        }
        total
    }

    fn goods_table_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Search");
            ui.add(egui::TextEdit::singleline(&mut self.goods_search).hint_text("part of a good's name"))
                .on_hover_text("Shows only goods whose name contains this text, ignoring case.");
            if ui.button("Show all").on_hover_text("Bring back every good hidden by a click on a chart line or a right-click in the table.").clicked() {
                self.hidden_goods.clear();
            }
            ui.label(format!("{} hidden", self.hidden_goods.len()));
        });
        let query = self.goods_search.to_lowercase();
        let mut rows: Vec<(usize, String, f64, f64, f64, f64)> = Vec::new();
        for id in self.history.keys().copied() {
            if self.hidden_goods.contains(&id) || self.tag_hidden(id) || id == simpler_economy::game::good::SHARE_BASE || self.state.factuals.get_good(id).is_some_and(|g| g.is_auctioned() || g.is_share()) || self.state.market.is_currency(&self.state.factuals, id) {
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
        egui::ScrollArea::vertical()
            .id_salt("goods_table")
            .auto_shrink([false, false])
            .max_height(ui.available_height().max(80.0))
            .show(ui, |ui| {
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
        ui.label("Left-click a name to select it. Right-click to hide it. Show all brings them back. Clicking a line on a comparison chart works the same way: left-click selects, right-click hides.");
    }

    /// # Life Table
    ///
    /// Founding and death days for pops or firms, matching the current tab.
    fn life_table(&mut self, ui: &mut egui::Ui) {
        let want = if self.actor_tab == 0 { "pop" } else { "firm" };
        let mut ids: Vec<usize> = self.life_events.iter()
            .filter(|e| e.actor == want)
            .map(|e| e.id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        egui::ScrollArea::vertical()
            .id_salt("actor_events")
            .auto_shrink([false, false])
            .max_height(ui.available_height().max(80.0))
            .show(ui, |ui| {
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

    fn show_goods_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_goods;
        egui::Window::new("Goods History")
            .open(&mut open)
            .default_width(1160.0)
            .default_height(800.0)
            .show(ctx, |ui| {
                self.goods_body(ui, true);
            });
        self.show_goods = open;
    }

    fn goods_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        egui::ScrollArea::vertical().id_salt("goods_body").auto_shrink([false, false]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.goods_tab == 0, "Market").clicked() {
                        self.goods_tab = 0;
                    }
                    if ui.selectable_label(self.goods_tab == 1, "Auction").clicked() {
                        self.goods_tab = 1;
                    }
                    if ui.selectable_label(self.goods_tab == 2, "Currency").clicked() {
                        self.goods_tab = 2;
                    }
                    if allow_popout && ui.button("Pop out").clicked() {
                        self.goods_detached = true;
                    }
                });
                ui.separator();
                if self.goods_tab == 1 {
                    self.auction_tab(ui);
                    return;
                }
                if self.goods_tab == 2 {
                    self.currency_tab(ui);
                    return;
                }

                ui.horizontal(|ui| {
                    ui.label("Search");
                    ui.add(egui::TextEdit::singleline(&mut self.goods_search).hint_text("part of a good's name"))
                        .on_hover_text("Shows only goods whose name contains this text, ignoring case.");
                    if ui.button("Show all").on_hover_text("Bring back every good hidden by a click on a chart line or a right-click in the table.").clicked() {
                        self.hidden_goods.clear();
                    }
                    ui.label(format!("{} hidden", self.hidden_goods.len()));
                    self.chart_controls(ui, "goods");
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
                ui.horizontal(|ui| {
                    ui.label("Chart size");
                    if ui.button("−").clicked() {
                        self.chart_scale = (self.chart_scale - 0.1).max(0.6);
                    }
                    if ui.button("+").clicked() {
                        self.chart_scale = (self.chart_scale + 0.1).min(2.5);
                    }
                });
                self.show_section(ui, "goods/compare", "All visible goods");
                self.show_section(ui, "goods/totals", "Market totals (AMV)");

                // Individual graphs and actor tables for the selected good
                if let Some(id) = self.selected_good {
                    if self.history.contains_key(&id) {
                        let title = self.section_title("goods/detail");
                        self.show_section(ui, "goods/detail", &title);
                        let title = self.section_title("goods/actors");
                        self.show_section(ui, "goods/actors", &title);
                    }
                }

                self.show_section(ui, "goods/table", "Goods table");
                self.show_section(ui, "auction/owners", "Auction goods — who owns what");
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
        if self.viz_on {
            ctx.request_repaint();
        }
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
                if ui.selectable_label(self.viz_on, "Viz")
                    .on_hover_text("Turn the canvas animation on or off. Off skips entity tracking and animation so data updates faster.")
                    .clicked()
                {
                    self.viz_on = !self.viz_on;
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
                if ui.button("Institutions").on_hover_text("Open or close the institutions window.").clicked() {
                    self.show_institutions = !self.show_institutions;
                }
                if ui.button("Government").on_hover_text("Open or close the government window.").clicked() {
                    self.show_government = !self.show_government;
                }
                if ui.button("Pull").on_hover_text("Draw every wandering pop toward the center of the view for a moment. Firms stay put. Left plus right click on the canvas pulls toward the pointer.").clicked() {
                    self.pulse = Some((self.view_center, 8.0));
                }
            });
        });

        // Main canvas. When viz is off, show a placeholder but keep going
        // so the data windows still draw.
        if !self.viz_on {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label("Visualization off. Data windows still work. Turn Viz on for the canvas.");
                });
            });
        } else {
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
                ent.angle += dt as f64 * 0.6;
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
            // Share lines only for the selected actor.
            if let Some((sel, is_firm)) = self.selected_actor {
                let from = if is_firm { ActorKey::Firm(sel) } else { ActorKey::Pop(sel) };
                if let Some(ent) = self.entities.get(&from) {
                    let a = ent.pos * self.zoom + self.camera;
                    let holdings: Vec<(usize, f64)> = if is_firm {
                        self.state.actors.firms.get(&sel).map(|f| {
                            f.property.iter().filter(|(g, r)| r.quantity >= 1.0 && self.state.factuals.get_good(**g).is_some_and(|good| good.is_share()))
                                .map(|(g, r)| (*g, r.quantity)).collect()
                        }).unwrap_or_default()
                    } else {
                        self.state.actors.pops.get(&sel).map(|p| {
                            p.property.iter().filter(|(g, r)| r.quantity >= 1.0 && self.state.factuals.get_good(**g).is_some_and(|good| good.is_share()))
                                .map(|(g, r)| (*g, r.quantity)).collect()
                        }).unwrap_or_default()
                    };
                    for (good, qty) in holdings {
                        let firm_id = good.saturating_sub(simpler_economy::game::good::SHARE_BASE);
                        if let Some(firm_ent) = self.entities.get(&ActorKey::Firm(firm_id)) {
                            let b = firm_ent.pos * self.zoom + self.camera;
                            let width = ((1.0 + qty.ln().max(0.0)).min(4.0)) as f32;
                            painter.line_segment([a, b], egui::Stroke::new(width, egui::Color32::from_gray(120)));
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

        } // end viz_on else

        if self.actors_detached {
            let exit = self.show_native(&ctx, "actor_records", "Actor Records", [1100.0, 760.0], |this, ui| {
                this.actors_body(ui, false);
            });
            if exit != NativeExit::Open {
                self.actors_detached = false;
            }
            if exit == NativeExit::Docked {
                self.show_actors = true;
            }
        } else if self.show_actors {
            self.show_actors_window(&ctx);
        }

        // Goods history window
        if self.goods_detached {
            let exit = self.show_native(&ctx, "goods_history", "Goods History", [1000.0, 800.0], |this, ui| {
                this.goods_body(ui, false);
            });
            if exit != NativeExit::Open {
                self.goods_detached = false;
            }
            if exit == NativeExit::Docked {
                self.show_goods = true;
            }
        } else if self.show_goods {
            self.show_goods_window(&ctx);
        }

        // Institutions window
        if self.institutions_detached {
            let exit = self.show_native(&ctx, "institutions", "Institutions", [760.0, 620.0], |this, ui| {
                this.institutions_body(ui, false);
            });
            if exit != NativeExit::Open {
                self.institutions_detached = false;
            }
            if exit == NativeExit::Docked {
                self.show_institutions = true;
            }
        } else if self.show_institutions {
            self.show_institutions_window(&ctx);
        }
        if self.selected_institution.is_some() && !self.show_institutions && !self.institutions_detached {
            self.show_institution_details(&ctx);
        }

        // Government window
        if self.government_detached {
            let exit = self.show_native(&ctx, "government", "Government", [820.0, 680.0], |this, ui| {
                this.government_body(ui, false);
            });
            if exit != NativeExit::Open {
                self.government_detached = false;
            }
            if exit == NativeExit::Docked {
                self.show_government = true;
            }
        } else if self.show_government {
            self.show_government_window(&ctx);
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

/// # Config Path
///
/// Where the visualizer reads its config.
///
/// Takes no inputs. The command line `--config <path>` wins, else
/// [`VISUALIZER_CONFIG`]. A relative path is under `data/`. Returns the
/// path, joined to `data/` so an absolute path is used as given.
fn config_path() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" {
            if let Some(path) = args.next() {
                return root.join(path);
            }
            eprintln!("--config needs a path");
            std::process::exit(1);
        }
    }
    root.join(VISUALIZER_CONFIG)
}

/// # Stand Up
///
/// The world folder, the scenario folder, and the config file, at turn 0.
///
/// Inputs are the scenario folder name under `data/` and the config path.
/// The config file replaces the world config, as the firm tester's scenario
/// `config.toml` does; keys it leaves out keep their defaults. A file that
/// is missing or does not load stops the program with the path and error.
/// Returns the play state.
fn stand_up(scenario: &str, config: &PathBuf) -> PlayState {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data");
    let world = root.join(WORLD_DIR);
    let mut factuals = Factuals::load_from_path(&world).expect("world load");
    let scenario_path = root.join(scenario);
    let loaded = load_scenario(&scenario_path, &mut factuals).expect("scenario load");
    // The visualizer's own config replaces the world config.
    factuals.config = GameConfig::load_from_path(config).unwrap_or_else(|err| {
        eprintln!("load {}: {err}", config.display());
        std::process::exit(1);
    });
    // The new config may change which input types take a bucket.
    factuals.check_buckets().unwrap_or_else(|err| {
        eprintln!("load {}: {err}", config.display());
        std::process::exit(1);
    });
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
    for mut firm in loaded.firms {
        // Mint shares for loaded firms so the visualizer can show holders.
        if firm.shares_outstanding < 1.0 {
            if let Some(owner_id) = loaded.market.owners_of(simpler_economy::game::market::OwnershipSubject::Firm(firm.id)).first().copied() {
                if let Some(owner) = actors.pops.get_mut(&owner_id) {
                    simpler_economy::game::share::mint_for_firm(&mut factuals, &mut firm, owner);
                }
            }
        }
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

fn pop_coin(state: &PlayState, pop: &Pop) -> f64 {
    state.market.currencies.iter().map(|&c| pop.holding(c) * market_price(Some(&state.market), c)).sum()
}
fn pop_assets(state: &PlayState, pop: &Pop) -> f64 {
    pop.savings().iter().map(|(&g, &a)| a * market_price(Some(&state.market), g)).sum()
}
fn firm_coin(state: &PlayState, firm: &Firm) -> f64 {
    state.market.currencies.iter().map(|&c| firm.holding(c) * market_price(Some(&state.market), c)).sum()
}
fn firm_assets(state: &PlayState, firm: &Firm) -> f64 {
    firm.property.iter().filter(|(g, _)| **g != simpler_economy::game::good::TIME && !state.market.currencies.contains(g))
        .map(|(&g, r)| r.quantity * market_price(Some(&state.market), g)).sum()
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
    // Production lines are listed with the firm's lines, not here.
    let other_modules: Vec<_> = firm
        .econ_modules
        .iter()
        .filter(|module| !matches!(module, simpler_economy::game::econ_module::EconomicModule::Production(_)))
        .collect();
    if !other_modules.is_empty() {
        ui.label("Economic modules:");
        for module in other_modules {
            ui.label(format!("  {}: {}", module.label(), module.summary()));
        }
    }
    ui.separator();
    let sid = simpler_economy::game::share::share_id(id);
    let treasury = firm.holding(sid);
    let mut holders: Vec<(usize, f64)> = state.actors.pops.iter()
        .filter_map(|(&pid, pop)| {
            let held = pop.holding(sid);
            (held >= 1.0).then_some((pid, held))
        })
        .collect();
    holders.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let pop_held: f64 = holders.iter().map(|(_, n)| n).sum();
    let outstanding = pop_held + treasury;
    ui.label(format!("Shares outstanding: {outstanding:.0} (treasury {treasury:.0})"));
    if holders.is_empty() && treasury < 1.0 {
        ui.label("No shareholders.");
    } else {
        ui.label("Shareholders:");
        for (pid, held) in &holders {
            let pct = if outstanding > 0.0 { held / outstanding * 100.0 } else { 0.0 };
            ui.label(format!("  pop {pid}: {held:.0} ({pct:.0}%)"));
        }
        if treasury >= 1.0 {
            let pct = if outstanding > 0.0 { treasury / outstanding * 100.0 } else { 0.0 };
            ui.label(format!("  firm {id} (treasury): {treasury:.0} ({pct:.0}%)"));
        }
    }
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
    ui.label(format!("Goal: {:?}", pop.goal));
    ui.label(format!("Day {}/{}   aggression {:.2}  novelty {:.2}", pop.goal_elapsed, pop.goal_span, pop.personality.aggression, pop.personality.novelty));
    let w = simpler_economy::game::personality::pop_goal_weights(&pop.personality);
    let names = ["gather", "reserve", "savings", "reduce", "party"];
    ui.label("Next draw:");
    for (name, weight) in names.iter().zip(w.iter()) {
        ui.label(format!("  {name}: {weight:.2}"));
    }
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
    ui.heading("Plan");
    let span = simpler_economy::game::personality::plan_days(&firm.personality);
    if let Some(step) = firm.plan.active() {
        ui.label(format!("Goal: {:?}", step));
        let (have, need, unit) = match step {
            simpler_economy::game::personality::FirmGoal::SaveFor { days } => {
                let cost = firm.day_cost().unwrap_or(1.0);
                (firm.plan.fund, days * cost, "coin")
            }
            simpler_economy::game::personality::FirmGoal::AddLine { process } | simpler_economy::game::personality::FirmGoal::DropLine { process } => {
                let ended = firm.production_lines().find(|l| l.process == *process).map(|l| if l.completed > 0.0 { l.completed } else { l.attempted }).unwrap_or(0.0);
                (ended, firm.plan.aim, "runs")
            }
            simpler_economy::game::personality::FirmGoal::Gather { good, target } => {
                (firm.holding(*good), *target, "units")
            }
            simpler_economy::game::personality::FirmGoal::PriceTarget { good, target } => {
                (state.market.price(*good), *target, "price")
            }
            simpler_economy::game::personality::FirmGoal::SalesTarget { good, per_day } => {
                let sold = state.market.goods.get(good).map(|r| r.volume).unwrap_or(0.0);
                (sold, *per_day, "sold/day")
            }
            _ => (firm.plan.fund, firm.plan.aim.max(1.0), "fund"),
        };
        let pct = if need.abs() > 1e-9 { (have / need * 100.0).clamp(0.0, 999.0) } else { 0.0 };
        ui.label(format!("Toward goal: {have:.1} / {need:.1} {unit} ({pct:.0}%)"));
        ui.label(format!("Day {}/{}    Fund {:.0}", firm.plan.elapsed, span, firm.plan.fund));
    } else {
        ui.label("No active goal.");
    }
    ui.label(format!("Aggression {:.2}    Novelty {:.2}", firm.personality.aggression, firm.personality.novelty));
    ui.label(format!("Research budget {:.2} a day", firm.research_budget));
    ui.separator();
    ui.label("Next draw weights:");
    let base = simpler_economy::game::personality::firm_step_weights(&firm.personality);
    let w = simpler_economy::game::personality::leaned_weights(base, true, firm.starve_days > 0, firm.plan.last_kind);
    let names = ["save", "add line", "drop line", "gather", "price", "sales", "cut cost", "buyback", "reissue", "acquire", "research"];
    for (name, weight) in names.iter().zip(w.iter()) {
        ui.label(format!("  {name}: {weight:.2}"));
    }
    ui.separator();
    ui.label(format!("Strategy mode: {:?}    Intent: {:?}", firm.strategy.mode, firm.strategy.intent));
    ui.separator();
    ui.label("Production lines:");
    for line in firm.production_lines() {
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
        if firm.production_lines().any(|line| makes(line.process)) {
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
        GoodTag::Auctioned => "Auctioned".into(),
        GoodTag::Skill => "Skill".into(),
        GoodTag::Industrial => "Industrial".into(),
        GoodTag::Research => "Research".into(),
        GoodTag::LandUse => "LandUse".into(),
        GoodTag::Share => "Share".into(),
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
    // --check N runs N days and prints coin imbalances, then exits.
    let args: Vec<String> = std::env::args().collect();
    if let Some(at) = args.iter().position(|a| a == "--check") {
        let days: u64 = args.get(at + 1).and_then(|s| s.parse().ok()).unwrap_or(30);
        let mut state = stand_up(SCENARIO_DIR, &config_path());
        for day in 1..=days {
            // Snapshot holdings before
            let before: std::collections::HashMap<(bool, usize), f64> = state.actors.pops.iter()
                .map(|(&id, p)| ((false, id), p.holding(45)))
                .chain(state.actors.firms.iter().map(|(&id, f)| ((true, id), f.holding(45))))
                .collect();
            state.advance_turn();
            if let Some(last) = state.ledger.days.last() {
                for (good, flows) in &last.coins {
                    if !flows.balances() {
                        eprintln!("turn {day} coin {good} off by {} (open {} close {} minted {} destroyed {} decayed {})",
                            flows.imbalance(), flows.opening, flows.closing, flows.minted, flows.destroyed, flows.decayed);
                        if *good == 45 {
                            let mut gains: Vec<(String, f64)> = Vec::new();
                            for (&id, pop) in &state.actors.pops {
                                let now = pop.holding(45);
                                let was = before.get(&(false, id)).copied().unwrap_or(0.0);
                                if (now - was).abs() > 1.0 { gains.push((format!("pop {id}"), now - was)); }
                            }
                            for (&id, firm) in &state.actors.firms {
                                let now = firm.holding(45);
                                let was = before.get(&(true, id)).copied().unwrap_or(0.0);
                                if (now - was).abs() > 1.0 { gains.push((format!("firm {id}"), now - was)); }
                            }
                            gains.sort_by(|a, b| b.1.abs().partial_cmp(&a.1.abs()).unwrap_or(std::cmp::Ordering::Equal));
                            for (who, delta) in gains.iter().take(10) {
                                eprintln!("  {who}: {delta:+.1}");
                            }
                        }
                        std::process::exit(1);
                    }
                }
            }
            if day % 5 == 0 { eprintln!("day {day} ok"); }
        }
        eprintln!("all {days} days balanced");
        std::process::exit(0);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1200.0, 860.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Market Visualizer",
        options,
        Box::new(|cc| {
            apply_style(&cc.egui_ctx);
            Ok(Box::new(Visualizer::new()))
        }),
    )
}

fn religion_name(state: &PlayState, id: usize) -> String {
    state
        .factuals
        .religions
        .get(&id)
        .map(|r| r.name.clone())
        .unwrap_or_else(|| format!("Religion {id}"))
}

fn process_name(state: &PlayState, id: usize) -> String {
    state
        .factuals
        .processes
        .get(&id)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| format!("Process {id}"))
}

fn institution_name(state: &PlayState, id: usize) -> String {
    state
        .factuals
        .institutions
        .get(&id)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| format!("Institution {id}"))
}

fn nation_name(state: &PlayState, id: usize) -> String {
    state
        .actors
        .nations
        .get(&id)
        .map(|n| n.name.clone())
        .unwrap_or_else(|| format!("Nation {id}"))
}

fn institution_kind_name(kind: simpler_economy::game::institution::InstitutionKind) -> &'static str {
    use simpler_economy::game::institution::InstitutionKind;
    match kind {
        InstitutionKind::Church => "Church",
    }
}

fn actor_name(state: &PlayState, actor: simpler_economy::game::actor::Actor) -> String {
    use simpler_economy::game::actor::Actor;
    match actor {
        Actor::Pop(id) => format!("Pop {id}"),
        Actor::Firm(id) => state
            .actors
            .firms
            .get(&id)
            .map(|f| f.name.clone())
            .unwrap_or_else(|| format!("Firm {id}")),
        Actor::Institution(id) => institution_name(state, id),
        Actor::Nation(id) => nation_name(state, id),
    }
}

fn format_price(price: &simpler_economy::game::module::Price, as_percent: bool) -> String {
    use simpler_economy::game::module::{Price, PriceUnit};
    match price {
        Price::Static(v) if as_percent => format!("{:.1}%", v * 100.0),
        Price::Static(v) => format!("{:.2}", v),
        Price::Unit { amount, unit: PriceUnit::DaysNeeds } => format!("{:.2}× days' needs", amount),
    }
}

fn format_good_target(state: &PlayState, target: &simpler_economy::game::module::GoodTarget) -> String {
    let mut parts: Vec<String> = Vec::new();
    for &g in &target.goods {
        parts.push(good_name(state, g));
    }
    for cat in &target.categories {
        parts.push(format!("#{cat}"));
    }
    let base = if parts.is_empty() { "all goods".to_string() } else { parts.join(", ") };
    if target.require_categories.is_empty() {
        base
    } else {
        format!("{base} (requiring {})", target.require_categories.join(" & "))
    }
}

fn format_public_pricing(pricing: &simpler_economy::game::module::PublicPricing) -> String {
    use simpler_economy::game::module::PublicPricing;
    match pricing {
        PublicPricing::Competitive => "competitive".to_string(),
        PublicPricing::Margin(m) => format!("{:+.0}% margin", m * 100.0),
        PublicPricing::Fixed(p) => format!("fixed {}", format_price(p, false)),
        PublicPricing::Free => "free".to_string(),
    }
}

fn module_summary(state: &PlayState, module: &simpler_economy::game::module::Module) -> String {
    use simpler_economy::game::module::{Module, TaxKind};
    match module {
        Module::Produce { good, price, .. } => {
            let p = price.as_ref().map(|p| format_price(p, false)).unwrap_or_else(|| "free".to_string());
            format!("Produce {} ({})", good_name(state, *good), p)
        }
        Module::Services { process, .. } => format!("Services: {}", process_name(state, *process)),
        Module::Research { per_time } => format!("Research: {:.2} exp/time", per_time),
        Module::Festival { reserve_per_household, per_household } => {
            format!("Festival: {:.1}/hh (reserve {:.1}/hh)", per_household, reserve_per_household)
        }
        Module::SalesTax { target, rate, kind, .. } => {
            let is_pct = matches!(kind, TaxKind::Percent);
            format!("Sales tax {} on {}", format_price(rate, is_pct), format_good_target(state, target))
        }
        Module::Charter { target, holders } => {
            let who = if holders.is_empty() {
                "no holders".to_string()
            } else {
                holders.iter().map(|&a| actor_name(state, a)).collect::<Vec<_>>().join(", ")
            };
            format!("Charter on {} ({})", format_good_target(state, target), who)
        }
        Module::MonopolyCharter { target, holder } => {
            format!("Monopoly on {} ({})", format_good_target(state, target), actor_name(state, *holder))
        }
        Module::Ban { target, .. } => format!("Ban on {}", format_good_target(state, target)),
        Module::WealthTax { target, rate, floor, .. } => {
            format!("Wealth tax {} on {} (floor {:.1})", format_price(rate, true), format_good_target(state, target), floor)
        }
        Module::IncomeTax { rate } => format!("Income tax {}", format_price(rate, true)),
        Module::Vat { rate } => format!("VAT {}", format_price(rate, true)),
        Module::PollTax { rate, .. } => format!("Poll tax {}/target", format_price(rate, false)),
        Module::BabyTax { rate } => format!("Baby tax {}/birth", format_price(rate, false)),
        Module::Tariff { good, rate, import, export } => {
            let scope = good.map_or("all goods".to_string(), |g| good_name(state, g));
            let way = match (import, export) {
                (true, true) => "import & export",
                (true, false) => "import",
                (false, true) => "export",
                (false, false) => "none",
            };
            format!("Tariff {:.1}% on {scope} ({way})", rate * 100.0)
        }
        Module::Subvention { good, rate, import, export } => {
            let scope = good.map_or("all goods".to_string(), |g| good_name(state, g));
            let way = match (import, export) {
                (true, true) => "import & export",
                (true, false) => "import",
                (false, true) => "export",
                (false, false) => "none",
            };
            format!("Subvention {:.1}% on {scope} ({way})", rate * 100.0)
        }
        Module::PublicProvision { good, target_units, pricing, owned_firm, .. } => {
            let mode = match owned_firm {
                Some(fid) => format!("owned {}", actor_name(state, simpler_economy::game::actor::Actor::Firm(*fid))),
                None => "buy & resell".to_string(),
            };
            format!(
                "Public provision: {} (target {:.0}, {}, {})",
                good_name(state, *good),
                target_units,
                format_public_pricing(pricing),
                mode
            )
        }
    }
}
