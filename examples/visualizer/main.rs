//! Market visualizer.
//!
//! Loads `data/world`, the firm-tester scenario (pops + firms + owners), then
//! `data/visualizer/config.toml` (or `--config <path>`) and opens an
//! interactive window. Pops are circles, firms are squares, the government is a
//! hexagon, institutions are pentagons, and the foreign market is a big triangle.
//!
//! The app is split into sibling modules: `canvas`, `canvas_draw`, and
//! `canvas_overlays` for the canvas; `goods`, `coin`, and `auction` for the goods
//! window; `actors`, `structures`, `banking`, `trade_view`, and `relations_view`
//! for data windows; `government` and `nation_view` for institutions and
//! government; `popups` and `details` for click popups; `history`, `layout`,
//! `labels`, `common`, `action_book`, `charts`, and `load` for shared plumbing.
//! Data refreshes after each completed turn.
//!
//! ```text
//! cargo run --example visualizer
//! cargo run --example visualizer -- --config visualizer/config.toml
//! ```

mod charts;
mod load;
mod scenario_state;
mod export;
mod scenario_ui;
mod editor_ops;
mod editor_ui;
mod history;
mod layout;
mod goods;
mod actors;
mod government;
mod player;
mod research;
mod canvas;
mod action_book;
mod common;
mod popups;
mod labels;
pub(crate) use labels::*;
mod details;
mod coin;
mod canvas_draw;
mod canvas_overlays;
mod nation_view;
pub(crate) use canvas_overlays::*;
mod auction;

pub(crate) use details::*;
mod structures;
mod banking;
mod trade_view;
mod relations_view;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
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
    /// A government (nation), drawn as a hexagon.
    Nation(usize),
    /// An institution, drawn as a pentagon.
    Institution(usize),
    /// The foreign market, drawn as a big triangle.
    Foreign,
}

impl ActorKey {
    fn id(self) -> usize {
        match self {
            ActorKey::Pop(id) | ActorKey::Firm(id) | ActorKey::Nation(id) | ActorKey::Institution(id) => id,
            ActorKey::Foreign => 0,
        }
    }

    fn is_firm(self) -> bool {
        matches!(self, ActorKey::Firm(_))
    }

    fn is_pop(self) -> bool {
        matches!(self, ActorKey::Pop(_))
    }

    /// Nations, institutions, and the foreign market stay where they are put.
    fn is_landmark(self) -> bool {
        matches!(self, ActorKey::Nation(_) | ActorKey::Institution(_) | ActorKey::Foreign)
    }

    /// Hit radius in world units.
    fn hit_radius(self) -> f32 {
        match self {
            ActorKey::Firm(_) => 22.0,
            ActorKey::Pop(_) => 18.0,
            ActorKey::Nation(_) => 34.0,
            ActorKey::Institution(_) => 26.0,
            ActorKey::Foreign => 56.0,
        }
    }
}

/// Screen position and motion state for one actor.
#[derive(Clone)]
struct Entity {
    pos: egui::Pos2,
    /// Wander angle for pops.
    angle: f64,
    /// Preferred distance from home (firm for owners, personal home otherwise).
    #[allow(dead_code)]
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
    /// A nation, institution, or the foreign market clicked on the canvas.
    Landmark(ActorKey),
    #[allow(dead_code)]
    OwnerLink(usize, usize), // pop, firm
    Inventory(usize, bool),
    PopDetails(usize),
    FirmDetails(usize),
    /// Detail charts for one good.
    GoodDetail(usize),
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
    /// Per-line budget history: (firm, process) -> (day, revenue, cost).
    line_history: HashMap<(usize, usize), VecDeque<(u64, f64, f64)>>,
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
    /// Whether the player control window is open.
    show_player: bool,
    /// Whether the research window is open.
    show_research: bool,
    /// Selected tech for the detail popup.
    selected_tech: Option<usize>,
    /// Search filter for the process dropdown.
    player_search: String,
    /// Selected process in the dropdown.
    player_selected: Option<usize>,
    /// Selected good in the price mode dropdown.
    player_good_selected: Option<usize>,
    /// Process list sort (0=name, 1=id).
    process_sort: usize,
    /// Goods list sort (0=name, 1=id).
    goods_sort: usize,
    /// Shared inventory filter.
    inventory_filter: String,
    /// Shared inventory sort column (0=name, 1=qty).
    inventory_sort: usize,
    inventory_sort_asc: bool,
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
    /// Firms & Structures window open.
    show_structures: bool,
    /// Banking & Merchants window open.
    show_banking: bool,
    /// Foreign Trade window open.
    show_trade: bool,
    /// Relations & Reputation window open.
    show_relations: bool,
    /// Relations table shows only mutual rapport pairs.
    relations_only_mutual: bool,
    /// Last days of (day, market_trust, signal), oldest first.
    trust_history: VecDeque<(u64, f64, f64)>,
    /// Draw parent -> child ownership lines on the canvas.
    show_ownership_lines: bool,
    /// Draw mutual-alliance lines on the canvas.
    show_alliance_lines: bool,
    /// Draw trade pulses along active trade links.
    show_trade_pulses: bool,
    /// Active trade links: (buyer, seller, seconds since last trade).
    scenario: scenario_ui::ScenarioUi,
    editor: editor_ui::EditorUi,
    /// Whether `--config` was given on the command line.
    explicit_config: bool,
    trade_links: Vec<(ActorKey, ActorKey, f32)>,
}

impl Visualizer {
    fn new() -> Self {
        let (scenario, config, explicit) = startup_paths();
        let state = stand_up_dir(&scenario, &config, explicit).unwrap_or_else(|err| {
            eprintln!("{err}");
            std::process::exit(1);
        });
        let mut vis = Self::from_state(state);
        vis.scenario = scenario_ui::ScenarioUi::new(scenario, config);
        vis.explicit_config = explicit;
        vis
    }

    /// A visualizer showing `state`, with fresh canvas entities.
    fn from_state(state: PlayState) -> Self {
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
            line_history: HashMap::new(),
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
            show_player: false,
            show_research: false,
            selected_tech: None,
            player_search: String::new(),
            player_selected: None,
            player_good_selected: None,
            process_sort: 0,
            goods_sort: 0,
            inventory_filter: String::new(),
            inventory_sort: 0,
            inventory_sort_asc: true,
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
            show_structures: false,
            show_banking: false,
            show_trade: false,
            show_relations: false,
            relations_only_mutual: false,
            trust_history: VecDeque::new(),
            show_ownership_lines: true,
            show_alliance_lines: true,
            show_trade_pulses: true,
            trade_links: Vec::new(),
            scenario: scenario_ui::ScenarioUi::new(PathBuf::new(), PathBuf::new()),
            editor: editor_ui::EditorUi::default(),
            explicit_config: false,
        };
        vis.seed_life_sets();
        vis
    }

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
        self.scenario_window(&ctx);
        self.editor_window(&ctx);

        // Top control bar: row 1 is playback and stepping, row 2 is windows,
        // canvas overlays, and Pull. Row 2 wraps so narrow windows never clip it.
        egui::Panel::top("controls").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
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
                if ui.selectable_label(self.action_mode, "Action step")
                    .on_hover_text("Replay each trade, dividend and migration as an animation. While on, Play steps one action at a time instead of whole turns, so the animations can play out.")
                    .clicked()
                {
                    self.action_mode = !self.action_mode;
                }
                if self.action_mode && ui.button("Next action").on_hover_text("Play the next queued action. Nothing happens while the queue is empty; +1 Turn or Play fills it.").clicked() {
                    self.step_action();
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Goods").on_hover_text("Open or close the goods table and charts.").clicked() {
                    self.show_goods = !self.show_goods;
                }
                if ui.selectable_label(self.viz_on, "Viz")
                    .on_hover_text("Turn the canvas animation on or off. Off skips entity tracking and animation so data updates faster.")
                    .clicked()
                {
                    self.viz_on = !self.viz_on;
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
                if ui.button("Player").on_hover_text("Open or close the player control window.").clicked() {
                    self.show_player = !self.show_player;
                }
                if ui.button("Research").on_hover_text("Open or close the research tech tree.").clicked() {
                    self.show_research = !self.show_research;
                }
                if ui.button("Structures").on_hover_text("Open or close Firms & Structures: structures, ownership tree, complexity, partnerships, group members.").clicked() {
                    self.show_structures = !self.show_structures;
                }
                if ui.button("Banking").on_hover_text("Open or close Banking & Merchants: banks, deposits, loans, domestic merchants.").clicked() {
                    self.show_banking = !self.show_banking;
                }
                if ui.button("Trade").on_hover_text("Open or close Foreign Trade: external market, border merchants, sovereign foreign debt, charters.").clicked() {
                    self.show_trade = !self.show_trade;
                }
                if ui.button("Relations").on_hover_text("Open or close Relations & Reputation: market trust, reputations, bilateral relations, offer tilts, personalities.").clicked() {
                    self.show_relations = !self.show_relations;
                }
                ui.separator();
                ui.label("Overlays:");
                ui.checkbox(&mut self.show_ownership_lines, "Ownership").on_hover_text("Draw parent -> child ownership lines on the canvas.");
                ui.checkbox(&mut self.show_alliance_lines, "Alliances").on_hover_text("Draw dashed lines between partners, mutual-rapport firms, and groups and their members.");
                ui.checkbox(&mut self.show_trade_pulses, "Trades").on_hover_text("Draw recent trade links, with moving pulses while playing.");
                if ui.button("Editor").on_hover_text("Open the Sandbox Editor: actors and stock, ownership and structures, personalities, econ modules, laws, relations and config. An edit while running pauses, applies, then resumes.").clicked() {
                    self.editor.open = !self.editor.open;
                }
                if ui.button("Scenario").on_hover_text("Open Scenario (Load / Export): save the current world as a scenario folder, or load one from data/ or exports/.").clicked() {
                    self.scenario.open = !self.scenario.open;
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
                self.draw_canvas(ui);
            });
        }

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
        if self.show_player {
            self.show_player_window(&ctx);
        }
        if self.show_research {
            self.show_research_window(&ctx);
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

        if self.show_structures {
            self.show_structures_window(&ctx);
        }
        if self.show_banking {
            self.show_banking_window(&ctx);
        }
        if self.show_trade {
            self.show_trade_window(&ctx);
        }
        if self.show_relations {
            self.show_relations_window(&ctx);
        }

        self.show_floated(&ctx);

        if self.action_mode {
            self.show_action_book(&ctx);
        }

        self.show_popups(&ctx);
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
    let root = data_root().join("data");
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


/// # Stand Up Dir
///
/// The world in scenario folder `scenario_path`, at its stored turn.
///
/// A normal scenario is laid over `data/world`. An exported scenario (one
/// holding `export.toml`) is a whole world and is loaded from its own
/// folder. `explicit_config` says `--config` was given; otherwise an
/// exported scenario uses its own `config.toml`. Returns the play state or
/// the load error.
pub(crate) fn stand_up_dir(scenario_path: &Path, config: &Path, explicit_config: bool) -> Result<PlayState, String> {
    let root = data_root().join("data");
    let exported = scenario_path.join(load::EXPORT_MARKER).exists();
    let world = if exported { scenario_path.to_path_buf() } else { root.join(WORLD_DIR) };
    let mut factuals = Factuals::load_from_path(&world).map_err(|err| format!("load {}: {err}", world.display()))?;
    let loaded = load_scenario(scenario_path, &mut factuals).map_err(|err| err.to_string())?;
    // The visualizer's own config replaces the world config, except for an
    // exported scenario, which carries the config it ran with.
    let own = scenario_path.join("config.toml");
    let config_used = if exported && !explicit_config && own.exists() { own.as_path() } else { config };
    factuals.config = GameConfig::load_from_path(config_used).map_err(|err| format!("load {}: {err}", config_used.display()))?;
    // The new config may change which input types take a bucket.
    factuals.check_buckets().map_err(|err| format!("load {}: {err}", config_used.display()))?;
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
    if let Some(id) = loaded.player_pop {
        if let Some(pop) = actors.pops.get_mut(&id) {
            pop.controlled = true;
        }
    }
    if let Some(id) = loaded.player_firm {
        if let Some(firm) = actors.firms.get_mut(&id) {
            firm.controlled = true;
        }
    }
    let mut state = PlayState {
        factuals,
        market: loaded.market,
        actors,
        ledger: CoinLedger::default(),
        turn: loaded.turn,
        is_paused: false,
        player_pop: loaded.player_pop,
        player_firm: loaded.player_firm,
    };
    let applied = scenario_state::apply_nations(scenario_path, &mut state)
        .and_then(|_| scenario_state::apply_institutions(scenario_path, &mut state))
        .and_then(|_| scenario_state::apply_shareholders(scenario_path, &mut state))
        .and_then(|_| scenario_state::apply_relations(scenario_path, &mut state))
        .and_then(|_| scenario_state::apply_external_state(scenario_path, &mut state));
    applied.map_err(|err| err.to_string())?;
    // Institutions defined by the world open now, as the first turn would.
    for &id in state.factuals.institutions.keys() {
        state.actors.institutions.entry(id).or_insert_with(|| simpler_economy::game::institution::Institution::new(id));
    }
    scenario_state::rebuild_derived(&mut state);
    state.seed_government();
    state.seed_player();
    Ok(state)
}

fn main() -> eframe::Result {
    eprintln!("visualizer starting");
    // --check N runs N days and prints coin imbalances, then exits.
    let args: Vec<String> = std::env::args().collect();
    if let Some(at) = args.iter().position(|a| a == "--check") {
        let days: u64 = args.get(at + 1).and_then(|s| s.parse().ok()).unwrap_or(30);
        let (scenario, config, explicit) = startup_paths();
        let mut state = stand_up_dir(&scenario, &config, explicit).unwrap_or_else(|err| {
            eprintln!("{err}");
            std::process::exit(1);
        });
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
    eprintln!("loading data from {:?}", data_root());
    let make_options = |renderer| eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1200.0, 860.0]),
        renderer,
        ..Default::default()
    };
    let app_creator = |cc: &eframe::CreationContext| {
        apply_style(&cc.egui_ctx);
        Ok(Box::new(Visualizer::new()) as Box<dyn eframe::App>)
    };
    eprintln!("opening window");
    // Try Glow first, fall back to Wgpu if the GL context fails.
    match eframe::run_native("Market Visualizer", make_options(eframe::Renderer::Glow), Box::new(app_creator)) {
        Ok(()) => Ok(()),
        Err(e) => {
            eprintln!("Glow failed ({e}), trying Wgpu");
            eframe::run_native("Market Visualizer", make_options(eframe::Renderer::Wgpu), Box::new(app_creator))
        }
    }
}

/// # Startup Paths
///
/// The scenario folder, the config file, and whether `--config` was given.
///
/// `--scenario <path>` picks the scenario: an absolute path, a path under
/// the crate root, or a name under `data/`. Without it the firm tester.
fn startup_paths() -> (PathBuf, PathBuf, bool) {
    let root = data_root();
    let args: Vec<String> = std::env::args().collect();
    let explicit = args.iter().any(|a| a == "--config");
    let scenario = match args.iter().position(|a| a == "--scenario").and_then(|at| args.get(at + 1)) {
        Some(text) => scenario_ui::resolve_path(text),
        None => root.join("data").join(SCENARIO_DIR),
    };
    (scenario, config_path(), explicit)
}

/// # Data Root
///
/// The folder that holds `data/`. Prefers the folder next to the executable
/// so a portable build works. Falls back to the crate root from the build.
fn data_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("data").is_dir() {
                return dir.to_path_buf();
            }
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}
