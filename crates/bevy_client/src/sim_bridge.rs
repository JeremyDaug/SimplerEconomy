//! # Sim Bridge
//!
//! The boundary between the Bevy client and the SimplerEconomy sim.
//!
//! The client reads the sim only through [SimSnapshot], a plain copy of
//! the numbers the screens show, taken after each simulated day. The client
//! writes to the sim only by queueing [SimCommand]s, which
//! [SimBridge::apply] carries out. Most commands touch only the clock and
//! which world is loaded; player actions and debug console commands are
//! stubbed here so later passes have one place to add them.
//!
//! A world or scenario editor (mods, scenario files) edits data outside a
//! running game, so it gets its own unrestricted interface later rather
//! than widening [SimCommand].

use bevy::prelude::*;
use simpler_economy::game::process::ProcessTag;
use simpler_economy::playstate::PlayState;

use crate::player_firm_data::{
    apply_player_action, capture_firm_screen, FirmBudgetHistory, FirmScreenSnapshot,
    WarmupProgress, NEW_GAME_WARMUP_DAYS, STARTER_COIN_DAYS,
};
pub use crate::player_firm_data::PlayerAction;
use crate::scenario::{load_example, EXAMPLES};

/// # Sector
///
/// One region of the Home Hex. The core hex holds five; Harbor,
/// Extraction, and Agriculture sit outside its rim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sector {
    Government,
    Firms,
    Pops,
    Market,
    Player,
    Harbor,
    Extraction,
    Agriculture,
}

impl Sector {
    /// Every sector, core first.
    pub const ALL: [Sector; 8] = [
        Sector::Government,
        Sector::Firms,
        Sector::Pops,
        Sector::Market,
        Sector::Player,
        Sector::Harbor,
        Sector::Extraction,
        Sector::Agriculture,
    ];

    /// # Name
    ///
    /// The display name of this sector.
    pub fn name(self) -> &'static str {
        match self {
            Sector::Government => "Government & Institutions",
            Sector::Firms => "Industrial & Commercial Firms",
            Sector::Pops => "Residential Pops & Crafts",
            Sector::Market => "Market Plaza",
            Sector::Player => "Player Compound",
            Sector::Harbor => "Global Harbor",
            Sector::Extraction => "Extraction",
            Sector::Agriculture => "Agriculture",
        }
    }

    /// # Index
    ///
    /// This sector's position in [Sector::ALL].
    pub fn index(self) -> usize {
        Sector::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// # Good Quote
///
/// One traded good: spot (last day) price and volume, the change in spot
/// price since the day before, rolling averages over the last
/// [ROLLING_WINDOW_DAYS] days, trend, market share, and the market's own
/// supply and demand records for that good.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GoodQuote {
    pub good: usize,
    pub name: String,
    /// Spot price on the last simulated day.
    pub price: f64,
    /// Spot units exchanged on the last simulated day.
    pub volume: f64,
    /// Spot price minus the previous day's spot price.
    pub change: f64,
    /// Mean spot price over the rolling window.
    pub rolling_price: f64,
    /// Mean units exchanged a day over the rolling window.
    pub rolling_volume: f64,
    /// Rolling price now minus the rolling price one window ago (or at the
    /// oldest day recorded), so it reads as the window's drift.
    pub rolling_trend: f64,
    /// Share of all goods' rolling volume, in percent (0..=100).
    pub market_share: f64,
    /// Units offered by sellers on the last day.
    pub offered: f64,
    /// Units sought by buyers on the last day.
    pub sought: f64,
    /// Units buyers would have taken whatever their purse, last day.
    pub wanted: f64,
    /// Units made on the last day.
    pub production: f64,
    /// Units consumed on the last day.
    pub consumption: f64,
    /// Units carried over from the day before.
    pub stock: f64,
    /// Live firms with a line whose first output is this good.
    pub makers: u32,
    /// The market's own smoothed fractional price change a day.
    pub price_trend: f64,
    /// The market's own smoothed recent value.
    pub recent_price: f64,
    /// Mean units made a day over the rolling window.
    pub rolling_production: f64,
    /// Mean units offered a day over the rolling window.
    pub rolling_offered: f64,
    /// Mean units sought a day over the rolling window.
    pub rolling_sought: f64,
    /// [rolling_trend] as a percent of the earlier rolling price, so goods
    /// at different price levels compare. The multi-day move the tickers show.
    pub trend_pct: f64,
    /// Participants by actor type, each split into buyers and sellers.
    pub pops: ActorCounts,
    pub firms: ActorCounts,
    pub government: ActorCounts,
    pub institutions: ActorCounts,
    pub foreign: ActorCounts,
}

/// # Actor Counts
///
/// How many actors of one type buy and sell a good.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActorCounts {
    pub buyers: u32,
    pub sellers: u32,
}

impl ActorCounts {
    pub fn total(&self) -> u32 {
        self.buyers + self.sellers
    }
}

impl GoodQuote {
    /// All buyers of this good, every actor type.
    pub fn buyers(&self) -> u32 {
        self.pops.buyers + self.firms.buyers + self.government.buyers + self.institutions.buyers + self.foreign.buyers
    }

    /// All sellers of this good, every actor type.
    pub fn sellers(&self) -> u32 {
        self.pops.sellers + self.firms.sellers + self.government.sellers + self.institutions.sellers + self.foreign.sellers
    }
}

/// Most goods the Market chart shows at once. The snapshot itself lists
/// every market good that has traded, so the ticker never drops one.
pub const MAX_CHART_GOODS: usize = 128;

/// Days in the rolling window used for rolling price and volume.
pub const ROLLING_WINDOW_DAYS: usize = 10;

/// # Good History
///
/// Recent spot prices and volumes of one good, oldest first, plus the
/// rolling price recorded a window ago for the trend.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GoodHistory {
    pub prices: Vec<f64>,
    pub volumes: Vec<f64>,
    /// Units made on each recorded day, oldest first.
    pub productions: Vec<f64>,
    /// Units offered on each recorded day, oldest first.
    pub offereds: Vec<f64>,
    /// Units sought on each recorded day, oldest first.
    pub soughts: Vec<f64>,
    /// Rolling prices recorded on earlier captures, oldest first, at most
    /// [ROLLING_WINDOW_DAYS] + 1 long.
    pub rolling_prices: Vec<f64>,
    /// True once this good has been ranked as active in this world. A good
    /// that has traded stays listed afterwards, even through quiet spells,
    /// so the ticker never loses a good it has already shown.
    pub listed: bool,
}

fn mean(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f64>() / values.len() as f64
    }
}

/// Days of per-good daily history kept for the Expanded Good Details charts.
pub const DETAIL_HISTORY_DAYS: usize = 200;

/// # Good Day Sample
///
/// One simulated day's market record for one good, kept for the Expanded
/// Good Details charts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GoodDaySample {
    pub day: u64,
    /// Spot price that day.
    pub price: f64,
    /// Mean spot price over the last [ROLLING_WINDOW_DAYS] recorded days.
    pub rolling_avg: f64,
    /// Units exchanged that day.
    pub volume: f64,
    /// Units offered by sellers that day.
    pub offered: f64,
    /// Units sought by buyers that day.
    pub sought: f64,
    /// Units made that day.
    pub production: f64,
    /// Units consumed that day.
    pub consumption: f64,
}

/// # Actor Breakdown Row
///
/// One actor type's part in a good: participant counts, units held, and
/// the market's own per-type records where it keeps them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActorBreakdownRow {
    pub kind: String,
    pub buyers: u32,
    pub sellers: u32,
    /// Units of the good held by actors of this type.
    pub inventory: f64,
    /// Units of `offered` posted by this type (pops and firms only).
    pub offered: Option<f64>,
    /// Units of `sought` bid by this type (pops and firms only).
    pub sought: Option<f64>,
    /// Units bought today by this type (pops and firms only).
    pub bought: Option<f64>,
    /// Units sold today by this type (pops and firms only).
    pub sold: Option<f64>,
    /// Units made today by this type (pops and firms only).
    pub produced: Option<f64>,
    /// Units consumed today by this type (pops and firms only).
    pub consumed: Option<f64>,
    /// Units imported across the border today (foreign market only).
    pub imported: Option<f64>,
    /// Units exported across the border today (foreign market only).
    pub exported: Option<f64>,
}

/// # Actor Good Row
///
/// One individual actor's involvement with a good.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActorGoodRow {
    /// "Firm", "Pop", "Government", or "Institution".
    pub actor: String,
    pub id: usize,
    pub name: String,
    pub amount: f64,
}

/// # Process Link
///
/// A process that makes or draws a good.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessLink {
    pub process: usize,
    pub name: String,
    /// Units of this good made (produced by) or drawn (consumed by) per run.
    pub amount: f64,
    /// The recipe as text, e.g. "2 wood + 1 time -> 1 plank".
    pub recipe: String,
    /// Live firms with a line running this process.
    pub active_firms: u32,
    /// Pops whose job runs this process.
    pub active_pops: u32,
    /// Technology that unlocks the process, by name, when it has one.
    pub tech: Option<String>,
}

/// # Good Detail Snapshot
///
/// Everything the Expanded Good Details screen shows for one good, read
/// from the play state. Built only for the good being inspected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GoodDetailSnapshot {
    pub good: usize,
    pub name: String,
    pub is_auctioned: bool,
    /// Day this detail was read on.
    pub day: u64,
    pub price: f64,
    /// Mean spot price over the rolling window.
    pub rolling_price: f64,
    /// Rolling price drift over the window, in percent.
    pub trend_pct: f64,
    pub volume: f64,
    pub rolling_volume: f64,
    pub offered: f64,
    pub sought: f64,
    pub wanted: f64,
    /// Percent share of offered units that sold.
    pub salability: f64,
    /// Percent share of sought units that were bought.
    pub availability: f64,
    pub production: f64,
    pub consumption: f64,
    /// Units carried over from the day before (market record).
    pub stock: f64,
    pub makers: u32,
    pub short_days: u32,
    pub unmet: f64,
    /// Units held across pops, firms, government, and institutions.
    pub total_inventory: f64,
    /// Daily history, oldest first, at most [DETAIL_HISTORY_DAYS] long.
    pub history: Vec<GoodDaySample>,
    pub actors: Vec<ActorBreakdownRow>,
    /// Largest holders of the good, biggest first.
    pub top_holders: Vec<ActorGoodRow>,
    /// Actors that made the most of the good today, most first.
    pub top_producers: Vec<ActorGoodRow>,
    /// Actors that consumed the most of the good (pops: yesterday's record), most first.
    pub top_consumers: Vec<ActorGoodRow>,
    /// Sellers that sold the most of the good in today's deals (only when deals are on).
    pub top_sellers: Vec<ActorGoodRow>,
    pub produced_by: Vec<ProcessLink>,
    pub consumed_by: Vec<ProcessLink>,
}

/// # Sector Summary
///
/// The headline numbers for one sector, shown in the sector card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SectorSummary {
    /// 0..=1 activity, used to scale ambient motion such as factory smoke.
    pub activity: f32,
    pub lines: Vec<String>,
}

/// # Tech Status
///
/// Where one tech stands for the market, see [TechSnapshot::status].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TechStatus {
    /// Known by the market (shared by everyone) or by at least one firm.
    Discovered,
    /// Not known yet, but it has no parents or at least one known parent,
    /// so experience and research can go toward it.
    Available,
    /// Not known, and none of its parents is known yet.
    #[default]
    Locked,
}

impl TechStatus {
    pub fn label(self) -> &'static str {
        match self {
            TechStatus::Discovered => "Discovered",
            TechStatus::Available => "Available",
            TechStatus::Locked => "Locked",
        }
    }
}

/// # Tech Snapshot
///
/// One technology of the world's tech tree with its current standing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TechSnapshot {
    pub id: usize,
    pub name: String,
    pub description: String,
    /// Industry tags; the first is the industry column the Tech Tree uses.
    pub categories: Vec<String>,
    /// 0 with no parents, else one more than the highest parent's tier.
    pub tier: usize,
    /// Experience needed to unlock.
    pub cost: f64,
    /// Known everywhere from day 1.
    pub start: bool,
    pub parents: Vec<usize>,
    /// Techs that list this one as a parent.
    pub children: Vec<usize>,
    /// Processes this tech unlocks, by name.
    pub processes: Vec<String>,
    /// Goods this tech unlocks, by name.
    pub goods: Vec<String>,
    /// Desire changes this tech makes, as readable lines.
    pub effects: Vec<String>,
    pub status: TechStatus,
    /// The market itself knows it (shared by everyone).
    pub market_known: bool,
    /// Firms that know it on their own.
    pub firms_knowing: usize,
    /// Day it was first unlocked here, if the market recorded it.
    pub unlocked_day: Option<u64>,
    /// Experience the market has gathered toward it.
    pub market_experience: f64,
    /// Best experience any one firm has gathered toward it.
    pub best_firm_experience: f64,
    /// Spread progress (0..1) of a firm-known tech toward the market.
    pub spread: f64,
}

impl TechSnapshot {
    /// Industry column: the first category tag, or "General".
    pub fn industry(&self) -> &str {
        self.categories.first().map(String::as_str).unwrap_or("General")
    }
}

/// Reads every tech of the world's tree with its standing in this market.
pub fn capture_techs(state: &PlayState) -> Vec<TechSnapshot> {
    use simpler_economy::game::tech::DesireChange;
    let tree = &state.factuals.tech_tree;
    let market = &state.market.tech;
    let firms: Vec<&simpler_economy::game::techtree::TechState> = state.actors.firms.values().map(|f| &f.tech).collect();
    let good = |id: usize| state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {id}"));
    let process = |id: usize| state.factuals.get_process(id).map(|p| p.name.clone()).unwrap_or_else(|| format!("process {id}"));
    tree.techs
        .values()
        .map(|t| {
            let market_known = t.start || market.knows(t.id);
            let firms_knowing = firms.iter().filter(|f| f.knows(t.id)).count();
            let known = market_known || firms_knowing > 0;
            let parent_known = |p: &usize| {
                tree.get_tech(*p).is_none_or(|row| row.start || market.knows(*p) || firms.iter().any(|f| f.knows(*p)))
            };
            let status = if known {
                TechStatus::Discovered
            } else if t.parents.is_empty() || t.parents.iter().any(parent_known) {
                TechStatus::Available
            } else {
                TechStatus::Locked
            };
            let effects = t
                .desire_changes
                .iter()
                .map(|c| match c {
                    DesireChange::AddDesire { goods, tier, .. } => {
                        let names: Vec<String> = goods.iter().map(|g| good(g.good)).collect();
                        let kind = match tier {
                            0 => "basic",
                            1 => "common",
                            _ => "luxury",
                        };
                        format!("Adds a {kind} desire for {}", names.join(", "))
                    }
                    DesireChange::AddGood { to, good: g } => format!("Adds {} to desires that hold {}", good(g.good), good(*to)),
                    DesireChange::RemoveGood { good: g } => format!("Removes {} from desires", good(*g)),
                    DesireChange::RemoveDesire { with } => format!("Removes desires that hold {}", good(*with)),
                    DesireChange::LowerDesire { with } => format!("Makes luxury desires for {} common", good(*with)),
                })
                .collect();
            TechSnapshot {
                id: t.id,
                name: t.name.clone(),
                description: t.description.clone(),
                categories: t.categories.clone(),
                tier: t.tier,
                cost: t.cost,
                start: t.start,
                parents: t.parents.clone(),
                children: t.children.clone(),
                processes: t.processes.iter().map(|&p| process(p)).collect(),
                goods: t.goods.iter().map(|&g| good(g)).collect(),
                effects,
                status,
                market_known,
                firms_knowing,
                unlocked_day: state.market.tech_unlocks.iter().filter(|u| u.tech == t.id).map(|u| u.turn).min(),
                market_experience: market.experience_toward(t.id),
                best_firm_experience: firms.iter().map(|f| f.experience_toward(t.id)).fold(0.0, f64::max),
                spread: state.market.tech_spread.get(&t.id).copied().unwrap_or(0.0),
            }
        })
        .collect()
}

/// # Tech Details Snapshot
///
/// Research leaders and holders of the one tech selected in the Tech Tree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TechDetailsSnapshot {
    pub tech: usize,
    pub cost: f64,
    pub start: bool,
    /// The market (named "Market") and live firms tied for the most
    /// experience toward this tech. Empty when nobody has any.
    pub leaders: Vec<String>,
    pub experience: f64,
    /// The market knows it, or it is a start tech: everyone holds it.
    pub everyone: bool,
    /// Live firms holding it, filled only when not everyone holds it.
    pub holders: Vec<String>,
    /// Market spread progress, only when firms alone hold it.
    pub spread: Option<f64>,
}

impl TechDetailsSnapshot {
    /// # Capture
    ///
    /// Reads the research and holders of [tech] from the market and live
    /// firms. Returns None when the world has no such tech.
    pub fn capture(state: &PlayState, tech: usize) -> Option<Self> {
        let row = state.factuals.tech_tree.get_tech(tech)?;
        let everyone = row.start || state.market.tech.knows(tech);
        let mut out = Self { tech, cost: row.cost, start: row.start, everyone, ..default() };
        let market_exp = state.market.tech.experience_toward(tech);
        if market_exp > 0.0 {
            out.experience = market_exp;
            out.leaders.push("Market".into());
        }
        let mut firms: Vec<_> = state.actors.firms.values().filter(|f| !f.dead).collect();
        firms.sort_by_key(|f| f.id);
        for f in firms {
            let exp = f.tech.experience_toward(tech);
            if exp > 0.0 {
                if exp > out.experience {
                    out.experience = exp;
                    out.leaders.clear();
                    out.leaders.push(f.name.clone());
                } else if exp == out.experience {
                    out.leaders.push(f.name.clone());
                }
            }
            if !everyone && f.tech.knows(tech) {
                out.holders.push(f.name.clone());
            }
        }
        if !everyone && !out.holders.is_empty() {
            out.spread = Some(state.market.tech_spread.get(&tech).copied().unwrap_or(0.0));
        }
        Some(out)
    }
}

/// # Actor Key
///
/// Identifies one actor across the four actor kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ActorKey {
    Pop(usize),
    Firm(usize),
    Government(usize),
    Institution(usize),
}

impl ActorKey {
    pub fn id(self) -> usize {
        match self {
            ActorKey::Pop(id) | ActorKey::Firm(id) | ActorKey::Government(id) | ActorKey::Institution(id) => id,
        }
    }

    pub fn kind(self) -> ActorSummaryKind {
        match self {
            ActorKey::Pop(_) => ActorSummaryKind::Pop,
            ActorKey::Firm(_) => ActorSummaryKind::Firm,
            ActorKey::Government(_) => ActorSummaryKind::Government,
            ActorKey::Institution(_) => ActorSummaryKind::Institution,
        }
    }

    fn from_actor(actor: simpler_economy::game::actor::Actor) -> Option<ActorKey> {
        use simpler_economy::game::actor::Actor;
        match actor {
            Actor::Pop(id) => Some(ActorKey::Pop(id)),
            Actor::Firm(id) => Some(ActorKey::Firm(id)),
            Actor::Institution(id) => Some(ActorKey::Institution(id)),
            Actor::Nation(id) => Some(ActorKey::Government(id)),
        }
    }
}

/// # Actor Summary Kind
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActorSummaryKind {
    Pop,
    Firm,
    Government,
    Institution,
}

impl ActorSummaryKind {
    pub fn name(self) -> &'static str {
        match self {
            ActorSummaryKind::Pop => "Pop",
            ActorSummaryKind::Firm => "Firm",
            ActorSummaryKind::Government => "Government",
            ActorSummaryKind::Institution => "Institution",
        }
    }
}

/// # Work Mode
///
/// How an actor makes its living, which decides how it flies on the Actor
/// Summary screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkMode {
    /// Governments, institutions, firms, and pops that neither sell labor
    /// nor live off subsistence or a cottage craft (for example owners).
    Independent,
    /// A pop whose labor someone bought today, or that works for an
    /// institution or the government.
    Employed,
    /// A pop living mostly off subsistence.
    Subsistence,
    /// A pop running its own cottage craft.
    Craft,
}

impl WorkMode {
    pub fn label(self) -> &'static str {
        match self {
            WorkMode::Independent => "Independent",
            WorkMode::Employed => "Employed",
            WorkMode::Subsistence => "Subsistence",
            WorkMode::Craft => "Craft",
        }
    }
}

/// # Actor Node Snapshot
///
/// One actor on the Actor Summary screen.
#[derive(Clone, Debug, PartialEq)]
pub struct ActorNodeSnapshot {
    pub key: ActorKey,
    pub name: String,
    pub kind: ActorSummaryKind,
    /// Market value of everything the actor holds (coin, savings, bank
    /// deposits, goods, capital), time and untradeable goods left out.
    /// Governments subtract their debt.
    pub wealth: f64,
    /// Mean wealth over the last [ROLLING_WINDOW_DAYS] recorded days
    /// (fewer while the world is younger), so daily swings do not whip
    /// the Actor Summary fliers up and down.
    pub rolling_wealth: f64,
    /// Coin in the actor's purse (the principal currency on hand).
    pub cash: f64,
    /// Log-scaled rolling-average wealth across all actors, 0 for the
    /// poorest and 1 for the richest.
    pub relative_wealth: f64,
    /// Who this actor orbits: for an employed pop, the actor that bought
    /// most of its labor today (or the institution or government it works
    /// for); for a sub-firm, its controlling parent firm, or the
    /// government whose chancellery it is; for an institution joined to a
    /// government, that government. `None` for independent actors and for
    /// subsistence and craft pops.
    pub parent: Option<ActorKey>,
    pub work_mode: WorkMode,
    /// Households in a pop.
    pub households: f64,
    /// Pops that orbit this actor because it buys their labor.
    pub workers: u32,
    /// Units of labor this pop sold today.
    pub labor_sold: f64,
    /// Primary activity: a pop's main job line, a firm's main production
    /// line, an institution's kind, or a government's chancellery.
    pub activity: String,
    /// Share of the day a pop spends on subsistence.
    pub subsistence_rate: f64,
    /// Standard of living for a pop (`Pop::recorded_living`).
    pub sol: Option<f64>,
    /// Daily return on costs / ROI for a firm (profit / costs, or profit / wealth).
    pub roi: Option<f64>,
    /// Believer households for an institution.
    pub followers: Option<f64>,
    /// Daily fiscal balance (income - expenses) for a government.
    pub balance: Option<f64>,
}

fn process_name(state: &PlayState, process: usize) -> Option<String> {
    if process == 0 {
        return None;
    }
    state.factuals.get_process(process).map(|p| p.name.clone())
}


/// # Actor Day Sample
///
/// One actor's wealth and raw parent (labor buyer) on one recorded day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActorDaySample {
    pub day: u64,
    pub wealth: f64,
    /// Parent as captured that day, before employer smoothing.
    pub parent: Option<ActorKey>,
}

/// # Smooth Actors
///
/// Fills each actor's 10-day rolling-average wealth and, for pops, keeps
/// the employer steady: the smoothed employer is the one that bought the
/// pop's labor on the most of the last [ROLLING_WINDOW_DAYS] days (ties
/// keep the previous employer, then today's), so a one-day flip does not
/// move a worker to another orbit. Also returns the updated history.
fn smooth_actors(
    day: u64,
    previous: Option<&SimSnapshot>,
    nodes: &mut [ActorNodeSnapshot],
) -> std::collections::BTreeMap<ActorKey, Vec<ActorDaySample>> {
    use std::collections::BTreeMap;
    let restarted = previous.is_none_or(|p| day < p.day);
    let mut history: BTreeMap<ActorKey, Vec<ActorDaySample>> = if restarted {
        BTreeMap::new()
    } else {
        previous.map(|p| (*p.actor_history).clone()).unwrap_or_default()
    };
    let prev_parent: BTreeMap<ActorKey, Option<ActorKey>> = if restarted {
        BTreeMap::new()
    } else {
        previous.map(|p| p.actors.iter().map(|n| (n.key, n.parent)).collect()).unwrap_or_default()
    };
    let live: std::collections::BTreeSet<ActorKey> = nodes.iter().map(|n| n.key).collect();
    history.retain(|k, _| live.contains(k));
    for n in nodes.iter_mut() {
        let series = history.entry(n.key).or_default();
        if series.last().is_some_and(|s| s.day == day) {
            series.pop();
        }
        // A restarted day counter inside the same world: drop newer samples.
        series.retain(|s| s.day < day);
        series.push(ActorDaySample { day, wealth: n.wealth, parent: n.parent });
        if series.len() > ROLLING_WINDOW_DAYS {
            let drop = series.len() - ROLLING_WINDOW_DAYS;
            series.drain(0..drop);
        }
        n.rolling_wealth = series.iter().map(|s| s.wealth).sum::<f64>() / series.len().max(1) as f64;

        if n.kind == ActorSummaryKind::Pop {
            let mut counts: BTreeMap<Option<ActorKey>, usize> = BTreeMap::new();
            for s in series.iter() {
                *counts.entry(s.parent).or_insert(0) += 1;
            }
            let best = counts.values().copied().max().unwrap_or(0);
            let leaders: Vec<Option<ActorKey>> = counts.iter().filter(|(_, c)| **c == best).map(|(k, _)| *k).collect();
            let prev = prev_parent.get(&n.key).copied().flatten();
            let chosen = if leaders.contains(&n.parent) && leaders.len() == 1 {
                n.parent
            } else if prev.is_some_and(|p| leaders.contains(&Some(p))) {
                prev
            } else if leaders.contains(&n.parent) {
                n.parent
            } else {
                leaders.first().copied().flatten()
            };
            let chosen = chosen.filter(|p| live.contains(p));
            if chosen != n.parent {
                n.parent = chosen;
                if chosen.is_some() {
                    n.work_mode = WorkMode::Employed;
                } else if n.work_mode == WorkMode::Employed {
                    // No steady employer: fall back to its own living.
                    n.work_mode = if n.subsistence_rate >= 0.5 { WorkMode::Subsistence } else { WorkMode::Independent };
                }
            } else if chosen.is_some() {
                n.work_mode = WorkMode::Employed;
            }
        }
    }
    // Worker counts follow the smoothed employers.
    let mut workers: BTreeMap<ActorKey, u32> = BTreeMap::new();
    for n in nodes.iter() {
        if n.kind == ActorSummaryKind::Pop
            && let Some(p) = n.parent
        {
            *workers.entry(p).or_insert(0) += 1;
        }
    }
    for n in nodes.iter_mut() {
        n.workers = workers.get(&n.key).copied().unwrap_or(0);
    }
    history
}

/// # Capture Actors
///
/// Copies every live actor into an [ActorNodeSnapshot], with wealth from
/// real holdings and parents from real labor purchases, hiring, roles,
/// and ownership.
pub fn capture_actors(
    state: &PlayState,
    previous: Option<&SimSnapshot>,
) -> (Vec<ActorNodeSnapshot>, std::collections::BTreeMap<ActorKey, Vec<ActorDaySample>>) {
    use simpler_economy::game::actor::Actor;
    use simpler_economy::game::good::TIME;
    use simpler_economy::game::pop::PopRole;
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    let factuals = &state.factuals;
    let market = &state.market;
    let coin = market.principal();
    let price = |good: usize| -> f64 {
        if good == TIME || factuals.get_good(good).is_some_and(|g| g.is_untradeable()) {
            return 0.0;
        }
        let p = market.price(good);
        if p.is_finite() && p > 0.0 { p } else { 0.0 }
    };
    let labor_goods: BTreeSet<usize> = factuals
        .processes
        .values()
        .filter(|p| p.is_labor())
        .flat_map(|p| p.outputs.iter().map(|o| o.good))
        .collect();

    let live_firms: BTreeSet<usize> = state.actors.firms.values().filter(|f| !f.dead).map(|f| f.id).collect();
    let mut nodes: Vec<ActorNodeSnapshot> = Vec::new();
    let blank = |key: ActorKey, name: String| ActorNodeSnapshot {
        key,
        name,
        kind: key.kind(),
        wealth: 0.0,
        rolling_wealth: 0.0,
        cash: 0.0,
        relative_wealth: 0.5,
        parent: None,
        work_mode: WorkMode::Independent,
        households: 0.0,
        workers: 0,
        labor_sold: 0.0,
        activity: String::new(),
        subsistence_rate: 0.0,
        sol: None,
        roi: None,
        followers: None,
        balance: None,
    };

    // Governments.
    let mut nation_ids: Vec<usize> = state.actors.nations.keys().copied().collect();
    nation_ids.sort_unstable();
    for id in &nation_ids {
        let n = &state.actors.nations[id];
        let mut node = blank(ActorKey::Government(*id), if n.name.is_empty() { format!("Government {id}") } else { n.name.clone() });
        node.wealth = n.property.iter().map(|(&g, &q)| q * price(g)).sum::<f64>() - n.debt.max(0.0) - n.foreign_debt.max(0.0);
        node.cash = coin.and_then(|c| n.property.get(&c).copied()).unwrap_or(0.0);
        node.balance = Some(n.last_day.income() - n.last_day.expenses());
        node.activity = match n.bureaucracy_firm.filter(|f| live_firms.contains(f)) {
            Some(f) => format!("Chancellery: {}", state.actors.firms[&f].name),
            None => "Government".into(),
        };
        nodes.push(node);
    }

    // Institutions.
    let mut inst_ids: Vec<usize> = state.actors.institutions.keys().copied().collect();
    inst_ids.sort_unstable();
    for id in &inst_ids {
        let inst = &state.actors.institutions[id];
        let data = factuals.institutions.get(id);
        let name = data.map(|d| d.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Institution {id}"));
        let mut node = blank(ActorKey::Institution(*id), name);
        let holdings = inst.holdings();
        node.wealth = holdings.iter().map(|&(g, q)| q * price(g)).sum();
        node.cash = coin.and_then(|c| holdings.iter().find(|(g, _)| *g == c).map(|(_, q)| *q)).unwrap_or(0.0);
        node.followers = Some(inst.last_day.believer_households.max(0.0));
        node.activity = data.map(|d| format!("{:?}", d.kind)).unwrap_or_else(|| "Institution".into());
        node.parent = inst.nation_id.filter(|n| state.actors.nations.contains_key(n)).map(ActorKey::Government);
        nodes.push(node);
    }

    // Firms.
    let mut firm_ids: Vec<usize> = live_firms.iter().copied().collect();
    firm_ids.sort_unstable();
    let bureau_owner: HashMap<usize, usize> = state
        .actors
        .nations
        .values()
        .filter_map(|n| n.bureaucracy_firm.map(|f| (f, n.id)))
        .collect();
    for id in &firm_ids {
        let f = &state.actors.firms[id];
        let mut node = blank(ActorKey::Firm(*id), if f.name.is_empty() { format!("Firm {id}") } else { f.name.clone() });
        node.wealth = f.property.iter().map(|(&g, row)| row.quantity * price(g)).sum();
        node.cash = coin.and_then(|c| f.property.get(&c).map(|r| r.quantity)).unwrap_or(0.0);
        let b = &f.budget;
        let costs = b.input_cost + b.rot_cost + b.depreciation + b.wage + b.research;
        let profit = b.sold_value - costs;
        node.roi = Some(if costs > 1e-9 {
            profit / costs
        } else if node.wealth > 1e-9 {
            profit / node.wealth
        } else {
            0.0
        });
        let mut lines: Vec<(f64, usize)> = f
            .production_lines()
            .filter(|l| l.process != 0)
            .map(|l| (l.completed.max(l.target.unwrap_or(0.0)), l.process))
            .collect();
        lines.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        node.activity = lines.first().and_then(|(_, p)| process_name(state, *p)).unwrap_or_else(|| "No production line".into());
        node.parent = market
            .ownership_graph
            .controlling_parent_of(*id)
            .filter(|p| live_firms.contains(p) && p != id)
            .map(ActorKey::Firm)
            .or_else(|| bureau_owner.get(id).map(|n| ActorKey::Government(*n)));
        nodes.push(node);
    }

    // Break parent cycles between firms (mutual holdings) by dropping the
    // link of the higher id.
    {
        let parents: HashMap<ActorKey, ActorKey> = nodes.iter().filter_map(|n| n.parent.map(|p| (n.key, p))).collect();
        let mut drop: Vec<ActorKey> = Vec::new();
        for start in parents.keys() {
            let mut seen = vec![*start];
            let mut cur = *start;
            while let Some(&next) = parents.get(&cur) {
                if let Some(at) = seen.iter().position(|k| *k == next) {
                    let cycle = &seen[at..];
                    if let Some(&top) = cycle.iter().max() {
                        drop.push(top);
                    }
                    break;
                }
                seen.push(next);
                cur = next;
            }
        }
        for n in nodes.iter_mut() {
            if drop.contains(&n.key) {
                n.parent = None;
            }
        }
    }

    // Labor buyers per pop: units of labor goods each buyer took from it today.
    let mut labor_buyers: HashMap<usize, BTreeMap<ActorKey, f64>> = HashMap::new();
    for (&(seller, buyer, good), &units) in &market.deal_pairs {
        if let Actor::Pop(pop) = seller
            && labor_goods.contains(&good)
            && units > 0.0
            && let Some(b) = ActorKey::from_actor(buyer)
        {
            if b == ActorKey::Pop(pop) {
                continue;
            }
            *labor_buyers.entry(pop).or_default().entry(b).or_insert(0.0) += units;
        }
    }
    // Priest time hired by institutions.
    let mut priest_of: HashMap<usize, (usize, f64)> = HashMap::new();
    for inst in state.actors.institutions.values() {
        for (&pop, &time) in &inst.last_day.priests {
            // Token priest time (tiny slivers of spare time) does not make a
            // pop an institution's worker.
            if time >= 0.25 {
                let slot = priest_of.entry(pop).or_insert((inst.id, 0.0));
                if time > slot.1 {
                    *slot = (inst.id, time);
                }
            }
        }
    }
    let exists = |k: ActorKey| match k {
        ActorKey::Pop(id) => state.actors.pops.contains_key(&id),
        ActorKey::Firm(id) => live_firms.contains(&id),
        ActorKey::Government(id) => state.actors.nations.contains_key(&id),
        ActorKey::Institution(id) => state.actors.institutions.contains_key(&id),
    };

    let mut pop_ids: Vec<usize> = state.actors.pops.keys().copied().collect();
    pop_ids.sort_unstable();
    for id in &pop_ids {
        let p = &state.actors.pops[id];
        let mut node = blank(ActorKey::Pop(*id), format!("Pop {id}"));
        node.households = p.demographics.household.count;
        node.subsistence_rate = p.subsistence_rate;
        node.sol = p.recorded_living().filter(|s| s.is_finite());
        node.wealth = p.property.iter().map(|(&g, row)| row.quantity * price(g)).sum::<f64>()
            + p.savings().iter().map(|(&g, &q)| q * price(g)).sum::<f64>()
            + p.bank_deposits().max(0.0);
        node.cash = coin.and_then(|c| p.property.get(&c).map(|r| r.quantity)).unwrap_or(0.0)
            + coin.and_then(|c| p.savings().get(&c).copied()).unwrap_or(0.0);

        // Main job line: the one that finished the most runs.
        let mut best_labor: Option<(f64, usize)> = None;
        let mut best_craft: Option<(f64, usize)> = None;
        for line in p.job.lines.iter().filter(|l| l.process != 0) {
            let Some(proc) = factuals.get_process(line.process) else { continue };
            let work = line.completed.max(0.0);
            let slot = if proc.is_labor() { &mut best_labor } else { &mut best_craft };
            if slot.is_none_or(|(w, _)| work > w) {
                *slot = Some((work, line.process));
            }
        }

        let sold: f64 = labor_goods.iter().map(|g| market.sold.get(&(Actor::Pop(*id), *g)).map(|v| v.0).unwrap_or(0.0)).sum();
        node.labor_sold = sold;
        let buyer = labor_buyers
            .get(id)
            .and_then(|m| {
                m.iter()
                    .filter(|(k, _)| exists(**k))
                    .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal).then(b.0.cmp(a.0)))
                    .map(|(k, _)| *k)
            });
        let gov_role = matches!(p.role, PopRole::Soldier | PopRole::Conscript | PopRole::GovernmentAgent | PopRole::Politico);
        let government = nation_ids.first().map(|n| ActorKey::Government(*n));
        if gov_role && government.is_some() {
            node.parent = government;
            node.work_mode = WorkMode::Employed;
        } else if let Some(b) = buyer {
            node.parent = Some(b);
            node.work_mode = WorkMode::Employed;
        } else if let Some(&(inst, _)) = priest_of.get(id) {
            node.parent = Some(ActorKey::Institution(inst));
            node.work_mode = WorkMode::Employed;
        } else {
            let craft_work = best_craft.map(|(w, _)| w).unwrap_or(0.0);
            let labor_work = best_labor.map(|(w, _)| w).unwrap_or(0.0);
            node.work_mode = if craft_work > 1e-9 && craft_work >= labor_work {
                WorkMode::Craft
            } else if p.subsistence_rate >= 0.5 {
                WorkMode::Subsistence
            } else {
                WorkMode::Independent
            };
        }
        let labor_name = best_labor.and_then(|(_, pr)| process_name(state, pr));
        let craft_name = best_craft.and_then(|(_, pr)| process_name(state, pr));
        node.activity = match node.work_mode {
            WorkMode::Employed => labor_name.or(craft_name).unwrap_or_else(|| format!("{:?}", p.role)),
            WorkMode::Craft => craft_name.or(labor_name).unwrap_or_else(|| "Cottage craft".into()),
            _ => craft_name.or(labor_name).unwrap_or_else(|| "Subsistence".into()),
        };
        if gov_role {
            node.activity = format!("{:?}", p.role);
        }
        nodes.push(node);
    }

    // Worker counts.
    let mut workers: HashMap<ActorKey, u32> = HashMap::new();
    for n in &nodes {
        if n.kind == ActorSummaryKind::Pop
            && let Some(p) = n.parent
        {
            *workers.entry(p).or_insert(0) += 1;
        }
    }
    for n in nodes.iter_mut() {
        n.workers = workers.get(&n.key).copied().unwrap_or(0);
    }

    let history = smooth_actors(state.turn, previous, &mut nodes);

    // Relative wealth: log-scaled rolling-average wealth across all actors.
    let logs: Vec<f64> = nodes.iter().map(|n| (1.0 + n.rolling_wealth.max(0.0)).ln()).collect();
    let lo = logs.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = logs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    for (n, l) in nodes.iter_mut().zip(logs) {
        n.relative_wealth = if hi - lo > 1e-9 { ((l - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.5 };
    }
    (nodes, history)
}


/// # Sim Snapshot
///
/// A read-only copy of what the UI shows from the live sim.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct SimSnapshot {
    pub day: u64,
    pub example_name: String,
    pub pops: usize,
    pub households: f64,
    pub firms: usize,
    pub nations: usize,
    pub institutions: usize,
    pub market_volume: f64,
    pub treasury: f64,
    pub currency_name: String,
    /// Market goods that have traded in this world, by rolling volume,
    /// highest first, with no cap (the Market chart draws at most
    /// [MAX_CHART_GOODS] of them). A good stays listed once it has been
    /// active, even on quiet days. Currencies, money, time, and untradeable
    /// goods are left out, and so are auction goods (see [SimSnapshot::auction_goods]).
    pub top_goods: Vec<GoodQuote>,
    /// Auction goods (tagged auctioned: land, shoreline, firm shares, ...),
    /// kept apart from [SimSnapshot::top_goods] because they trade only
    /// intermittently. Same ranking and metrics as `top_goods`, with no
    /// cap (the Stock Market chart draws at most [MAX_CHART_GOODS]).
    pub auction_goods: Vec<GoodQuote>,
    /// Sum of rolling volumes over the goods ranked for `top_goods`.
    pub rolling_market_volume: f64,
    pub sectors: Vec<SectorSummary>,
    /// Recent prices and volumes per good, carried from snapshot to snapshot.
    pub history: std::collections::BTreeMap<usize, GoodHistory>,
    /// Whether the sim clock is paused when this snapshot was taken.
    pub paused: bool,
    /// Speed multiplier when this snapshot was taken.
    pub speed: f32,
    /// Loaded example index when this snapshot was taken.
    pub example: usize,
    /// Commands the worker had carried out when this snapshot was taken.
    pub commands_applied: u64,
    /// Daily market records per good, oldest first, up to
    /// [DETAIL_HISTORY_DAYS] days, carried from snapshot to snapshot.
    pub detail_history: std::sync::Arc<std::collections::BTreeMap<usize, Vec<GoodDaySample>>>,
    /// The good the Expanded Good Details screen is inspecting, if any.
    pub inspected_good: Option<usize>,
    /// Detail for [SimSnapshot::inspected_good], built only for that good.
    pub good_detail: Option<GoodDetailSnapshot>,
    /// Every tech of the world's tech tree with its standing, for the Tech Tree screen.
    pub techs: Vec<TechSnapshot>,
    /// Research and holders of the selected Tech Tree tech, captured only
    /// while the Tech Tree is open with a tech selected.
    pub tech_details: Option<TechDetailsSnapshot>,
    /// Every live actor with its wealth, work mode, and parent, for the
    /// Actor Summary screen.
    pub actors: Vec<ActorNodeSnapshot>,
    /// Per-actor daily wealth and raw parent, oldest first, up to
    /// [ROLLING_WINDOW_DAYS] days, carried from snapshot to snapshot.
    pub actor_history: std::sync::Arc<std::collections::BTreeMap<ActorKey, Vec<ActorDaySample>>>,
    /// Aggregate metrics of every actor category, for the overview.
    pub actor_overview: ActorOverviewSnapshot,
    /// Daily foreign exchange history, carried from snapshot to snapshot.
    pub foreign_history: std::sync::Arc<crate::foreign_data::ForeignHistory>,
    /// The Foreign Exchange screen's data, built only while it is open.
    pub foreign: Option<crate::foreign_data::ForeignScreenSnapshot>,
    /// Daily share history, carried from snapshot to snapshot.
    pub stock_history: std::sync::Arc<crate::stock_data::StockHistory>,
    /// The Stock Market screen's data, built only while it is open.
    pub stock: Option<crate::stock_data::StockScreenSnapshot>,
    /// Daily finance totals, carried from snapshot to snapshot.
    pub finance_history: std::sync::Arc<crate::finance_data::FinanceHistory>,
    /// The Finance screen's data, built only while it is open.
    pub finance: Option<crate::finance_data::FinanceScreenSnapshot>,
    /// Active player firm id, if a player firm has been seeded.
    pub player_firm_id: Option<usize>,
    /// Progress of a New Game market warmup before the player firm is seeded.
    pub warmup: Option<WarmupProgress>,
    /// Rolling daily cash-flow history for controlled firms.
    pub firm_history: std::sync::Arc<FirmBudgetHistory>,
    /// The Player Firm screen's data, built only while it is open.
    pub firm_screen: Option<FirmScreenSnapshot>,
    /// Last simulation or load error reported by the worker, if any.
    pub last_error: Option<String>,
}


/// # Participants
///
/// Real actor counts for one good, by actor type, read from the play state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Participants {
    pub pops: ActorCounts,
    pub firms: ActorCounts,
    pub government: ActorCounts,
    pub institutions: ActorCounts,
    pub foreign: ActorCounts,
}

fn process_makes(state: &PlayState, process: usize, good: usize) -> bool {
    process != 0 && state.factuals.get_process(process).is_some_and(|p| p.outputs.iter().any(|o| o.good == good))
}

fn process_draws(state: &PlayState, process: usize, good: usize) -> bool {
    process != 0
        && state
            .factuals
            .get_process(process)
            .is_some_and(|p| p.inputs.iter().any(|i| i.good == good || i.bucket.contains(&good)))
}

/// # Participants
///
/// Counts who buys and sells a good, by actor type:
/// - pops: buyers are pops whose desires name the good or whose job draws
///   it; sellers are pops whose job makes it;
/// - firms: buyers run a line that draws it; sellers run a line that makes it;
/// - government: buyers are nations bidding for it or provisioning it;
///   sellers are nations provisioning it (they resell what they bought);
/// - institutions: sellers are institutions whose charity or services good
///   it is; buyers are institutions holding it otherwise;
/// - foreign: the external market sells it here when it lists it or has
///   imported it, and buys it from here when it has exported it.
pub fn participants(state: &PlayState, good: usize) -> Participants {
    let mut out = Participants::default();
    let currency = state.market.principal();
    for pop in state.actors.pops.values() {
        let wants = pop.desires.iter().flatten().any(|d| d.target.iter().any(|t| t.good == good));
        let draws = pop.job.lines.iter().any(|l| process_draws(state, l.process, good));
        if wants || draws {
            out.pops.buyers += 1;
        }
        if pop.job.lines.iter().any(|l| process_makes(state, l.process, good)) {
            out.pops.sellers += 1;
        }
    }
    for firm in state.actors.firms.values() {
        if firm.production_lines().any(|l| process_draws(state, l.process, good)) {
            out.firms.buyers += 1;
        }
        if firm.production_lines().any(|l| process_makes(state, l.process, good)) {
            out.firms.sellers += 1;
        }
    }
    for nation in state.actors.nations.values() {
        let provisions = nation.modules.iter().any(|m| m.public_provision().is_some_and(|p| p.0 == good));
        if nation.buy_bids.contains_key(&good) || provisions {
            out.government.buyers += 1;
        }
        if provisions && nation.property.get(&good).copied().unwrap_or(0.0) > 0.0 {
            out.government.sellers += 1;
        }
    }
    for inst in state.actors.institutions.values() {
        let sells = state
            .factuals
            .institutions
            .get(&inst.id)
            .is_some_and(|d| d.charity_good == Some(good) || d.services_good == Some(good));
        if sells {
            out.institutions.sellers += 1;
        } else if inst.holding(good) > 0.0 && Some(good) != currency {
            out.institutions.buyers += 1;
        }
    }
    if let Some(ext) = state.market.external.as_ref() {
        let imported = ext.total.by_good.get(&good).is_some_and(|f| f.import_units > 0.0);
        let exported = ext.total.by_good.get(&good).is_some_and(|f| f.export_units > 0.0);
        if ext.goods.contains_key(&good) || imported {
            out.foreign.sellers = 1;
        }
        if exported {
            out.foreign.buyers = 1;
        }
    }
    out
}

impl SimSnapshot {

    /// # Sector Summary
    ///
    /// The summary for the sector, or an empty one before the first capture.
    pub fn sector(&self, sector: Sector) -> SectorSummary {
        self.sectors.get(sector.index()).cloned().unwrap_or_default()
    }

    /// # Capture
    ///
    /// Copies the UI-facing numbers out of the play state.
    ///
    /// example_name names the loaded world. previous is the last
    /// snapshot, used for price changes. Returns the new snapshot.
    pub fn capture(state: &PlayState, example_name: &str, previous: Option<&SimSnapshot>) -> SimSnapshot {
        let market = &state.market;
        let factuals = &state.factuals;
        let currency = market.principal();
        let currency_name = currency
            .and_then(|id| factuals.get_good(id))
            .map(|g| g.name.clone())
            .unwrap_or_else(|| "coin".into());

        let pops = state.actors.pops.len();
        let households: f64 = state.actors.pops.values().map(|p| p.demographics.household.count).sum();
        let firms = state.actors.firms.len();
        let nations = state.actors.nations.len();
        let institutions = state.actors.institutions.len();
        let treasury: f64 = match currency {
            Some(c) => state.actors.nations.values().map(|n| n.property.get(&c).copied().unwrap_or(0.0)).sum(),
            None => 0.0,
        };

        // Goods traded, currencies and time left out. A good stays ranked
        // while its rolling volume is above zero, so a quiet day does not
        // drop it from the lens.
        let mut history = previous.map(|p| p.history.clone()).unwrap_or_default();
        let detail_history = record_detail_history(state, previous);
        let stock_history = crate::stock_data::StockHistory::record(
            state,
            previous.map(|p| &*p.stock_history),
            previous.is_none_or(|p| state.turn < p.day),
        );
        let foreign_history = crate::foreign_data::ForeignHistory::record(
            state,
            previous.map(|p| &*p.foreign_history),
            previous.is_none_or(|p| state.turn < p.day),
        );
        // Time is the labor/utility unit, not a market good.
        let time_good = 0usize;
        let currency_or_money = |id: usize| {
            Some(id) == currency
                || factuals.is_money(id)
                || id == time_good
                || factuals.get_good(id).is_some_and(|g| g.name == "time" || g.is_untradeable())
        };
        for (&id, row) in market.goods.iter() {
            if currency_or_money(id) {
                continue;
            }
            let h = history.entry(id).or_default();
            h.prices.push(market.price(id));
            h.volumes.push(row.volume.max(0.0));
            h.productions.push(row.production.max(0.0));
            h.offereds.push(row.offered.max(0.0));
            h.soughts.push(row.sought.max(0.0));
            if h.prices.len() > ROLLING_WINDOW_DAYS {
                h.prices.remove(0);
                h.volumes.remove(0);
                h.productions.remove(0);
                h.offereds.remove(0);
                h.soughts.remove(0);
            }
        }
        let mut ranked: Vec<(usize, f64, f64)> = history
            .iter()
            .filter(|(id, _)| market.goods.contains_key(id))
            .map(|(id, h)| (*id, mean(&h.volumes), mean(&h.prices)))
            .filter(|(id, rolling_volume, _)| {
                // Traded lately, or active today: offered, sought, or made.
                // Once active, a good stays listed for the rest of this world.
                history.get(id).is_some_and(|h| h.listed)
                    || *rolling_volume > 0.0
                    || market.goods.get(id).is_some_and(|r| r.offered > 0.0 || r.sought > 0.0 || r.production > 0.0)
            })
            .collect();
        for &(good, _, _) in ranked.iter() {
            if let Some(h) = history.get_mut(&good) {
                h.listed = true;
            }
        }
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
        let rolling_market_volume: f64 = ranked.iter().map(|(_, v, _)| v).sum();
        let market_volume: f64 = market
            .goods
            .iter()
            .filter(|(id, row)| row.volume > 0.0 && !currency_or_money(**id))
            .map(|(_, row)| row.volume)
            .sum();
        let traded_today = market.goods.iter().filter(|(id, row)| row.volume > 0.0 && !currency_or_money(**id)).count();
        // Record each ranked good's rolling price so its trend can look back a window.
        let mut earlier: std::collections::BTreeMap<usize, f64> = std::collections::BTreeMap::new();
        for &(good, _, rolling_price) in ranked.iter() {
            let h = history.get_mut(&good).expect("ranked goods have history");
            earlier.insert(good, h.rolling_prices.first().copied().unwrap_or(rolling_price));
            h.rolling_prices.push(rolling_price);
            if h.rolling_prices.len() > ROLLING_WINDOW_DAYS + 1 {
                h.rolling_prices.remove(0);
            }
        }
        let quote_for = |good: usize, rolling_volume: f64, rolling_price: f64| -> GoodQuote {
            let row = &market.goods[&good];
            let price = market.price(good);
            let before = previous.and_then(|p| p.history.get(&good)).and_then(|h| h.prices.last().copied());
            let earlier_rolling = earlier[&good];
            let parts = participants(state, good);
            GoodQuote {
                good,
                name: factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {good}")),
                price,
                volume: row.volume,
                change: before.map(|b| price - b).unwrap_or(0.0),
                rolling_price,
                rolling_volume,
                rolling_trend: rolling_price - earlier_rolling,
                market_share: if rolling_market_volume > 0.0 { rolling_volume / rolling_market_volume * 100.0 } else { 0.0 },
                offered: row.offered,
                sought: row.sought,
                wanted: row.wanted,
                production: row.production,
                consumption: row.consumption,
                stock: row.stock,
                makers: row.makers,
                price_trend: row.price_trend,
                recent_price: row.recent_price,
                rolling_production: mean(&history[&good].productions),
                rolling_offered: mean(&history[&good].offereds),
                rolling_sought: mean(&history[&good].soughts),
                trend_pct: if earlier_rolling.abs() > 1e-12 { (rolling_price - earlier_rolling) / earlier_rolling * 100.0 } else { 0.0 },
                pops: parts.pops,
                firms: parts.firms,
                government: parts.government,
                institutions: parts.institutions,
                foreign: parts.foreign,
            }
        };
        // Auction goods trade only on the end-of-day auction walk, so they
        // sit idle most days; keep them out of the normal market list.
        let is_auction = |good: usize| factuals.is_auctioned(good);
        let top_goods: Vec<GoodQuote> = ranked
            .iter()
            .filter(|(good, _, _)| !is_auction(*good))
            .map(|&(good, rolling_volume, rolling_price)| quote_for(good, rolling_volume, rolling_price))
            .collect();
        let auction_goods: Vec<GoodQuote> = ranked
            .iter()
            .filter(|(good, _, _)| is_auction(*good))
            .map(|&(good, rolling_volume, rolling_price)| quote_for(good, rolling_volume, rolling_price))
            .collect();

        // Count production lines by process tag, for sector activity.
        let tag_of = |process: usize, tag: ProcessTag| {
            factuals.get_process(process).map(|p| p.process_tags.iter().any(|t| std::mem::discriminant(t) == std::mem::discriminant(&tag))).unwrap_or(false)
        };
        let mut craft_lines = 0usize;
        let mut farm_pops = 0usize;
        let mut extract_lines = 0usize;
        let mut pop_coin = 0.0;
        for pop in state.actors.pops.values() {
            let mut farms = false;
            for line in pop.job.lines.iter() {
                if line.process == 0 {
                    continue;
                }
                if tag_of(line.process, ProcessTag::Craft) {
                    craft_lines += 1;
                }
                if tag_of(line.process, ProcessTag::Agricultural) {
                    farms = true;
                }
                if tag_of(line.process, ProcessTag::Extraction) {
                    extract_lines += 1;
                }
            }
            if farms {
                farm_pops += 1;
            }
            if let Some(c) = currency {
                pop_coin += pop.property.get(&c).map(|r| r.quantity).unwrap_or(0.0);
            }
        }
        let mut industrial_lines = 0usize;
        let mut firm_coin = 0.0;
        for firm in state.actors.firms.values() {
            for line in firm.production_lines() {
                if tag_of(line.process, ProcessTag::Industrial) {
                    industrial_lines += 1;
                }
                if tag_of(line.process, ProcessTag::Extraction) {
                    extract_lines += 1;
                }
            }
            if let Some(c) = currency {
                firm_coin += firm.property.get(&c).map(|r| r.quantity).unwrap_or(0.0);
            }
        }
        let border: f64 = market.external.as_ref().map(|ext| ext.rolling_border_in).unwrap_or(0.0);

        let share = |n: f64, of: f64| if of > 0.0 { (n / of).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let sectors = Sector::ALL
            .iter()
            .map(|sector| match sector {
                Sector::Government => SectorSummary {
                    activity: share((nations + institutions) as f64, 6.0),
                    lines: vec![
                        format!("Nations: {nations}"),
                        format!("Institutions: {institutions}"),
                        format!("Treasury: {treasury:.0} {currency_name}"),
                    ],
                },
                Sector::Firms => SectorSummary {
                    activity: share(firms as f64, 12.0),
                    lines: vec![
                        format!("Firms: {firms}"),
                        format!("Industrial lines: {industrial_lines}"),
                        format!("Firm coin: {firm_coin:.0} {currency_name}"),
                    ],
                },
                Sector::Pops => SectorSummary {
                    activity: share(households, 2000.0),
                    lines: vec![
                        format!("Pops: {pops}"),
                        format!("Households: {households:.0}"),
                        format!("Craft lines: {craft_lines}"),
                        format!("Pop coin: {pop_coin:.0} {currency_name}"),
                    ],
                },
                Sector::Market => SectorSummary {
                    activity: share(traded_today as f64, 20.0),
                    lines: vec![
                        format!("Goods traded today: {}", traded_today),
                        format!("Volume: {market_volume:.0}"),
                        match top_goods.first() {
                            Some(q) => format!("Top good: {} at {:.2}", q.name, q.price),
                            None => "Top good: none traded yet".into(),
                        },
                    ],
                },
                Sector::Player => SectorSummary {
                    activity: 0.0,
                    lines: vec!["No player holdings yet.".into(), "Player controls arrive in a later pass.".into()],
                },
                Sector::Harbor => SectorSummary {
                    activity: share(border, 100.0),
                    lines: vec![
                        format!("External market: {}", if market.external.is_some() { "open" } else { "none" }),
                        format!("Border flow: {border:.0}"),
                    ],
                },
                Sector::Extraction => SectorSummary {
                    activity: share(extract_lines as f64, 8.0),
                    lines: vec![format!("Extraction lines: {extract_lines}")],
                },
                Sector::Agriculture => SectorSummary {
                    activity: share(farm_pops as f64, 8.0),
                    lines: vec![format!("Farming pops: {farm_pops}")],
                },
            })
            .collect();

        let (actors, actor_history) = capture_actors(state, previous);
        let actor_overview = capture_actor_overview(state, &actors);
        let mut firm_history = previous.map(|p| (*p.firm_history).clone()).unwrap_or_default();
        firm_history.record(state);

        SimSnapshot {
            day: state.turn,
            example_name: example_name.to_string(),
            pops,
            households,
            firms,
            nations,
            institutions,
            market_volume,
            treasury,
            currency_name,
            top_goods,
            auction_goods,
            rolling_market_volume,
            sectors,
            history,
            paused: false,
            speed: 1.0,
            example: 0,
            commands_applied: 0,
            detail_history: std::sync::Arc::new(detail_history),
            inspected_good: None,
            good_detail: None,
            techs: capture_techs(state),
            tech_details: None,
            actors,
            actor_history: std::sync::Arc::new(actor_history),
            actor_overview,
            foreign_history: std::sync::Arc::new(foreign_history),
            foreign: None,
            stock_history: std::sync::Arc::new(stock_history),
            stock: None,
            finance_history: previous
                .filter(|p| state.turn == p.day && p.finance_history.last_day() == Some(state.turn))
                .map(|p| {
                    let mut history = (*p.finance_history).clone();
                    history.refresh_loans(state);
                    std::sync::Arc::new(history)
                })
                .unwrap_or_else(|| {
                    let mut history = previous
                        .filter(|p| state.turn >= p.day)
                        .map(|p| (*p.finance_history).clone())
                        .unwrap_or_default();
                    history.record(state);
                    std::sync::Arc::new(history)
                }),
            finance: None,
            player_firm_id: state.player_firm,
            warmup: None,
            firm_history: std::sync::Arc::new(firm_history),
            firm_screen: None,
            last_error: None,
        }
    }

    /// # Attach Firm
    ///
    /// Fills [SimSnapshot::firm_screen] for `watched_firm` while the Player
    /// Firm screen is open, or clears it otherwise.
    pub fn attach_firm(&mut self, state: &PlayState, watched_firm: Option<usize>) {
        self.player_firm_id = state.player_firm;
        self.firm_screen = watched_firm.and_then(|id| capture_firm_screen(state, id, &self.firm_history));
        if let Some(screen) = self.firm_screen.as_mut()
            && state.actors.firms.get(&screen.firm_id).and_then(|f| f.bank()).is_some()
        {
            screen.recent_bank_accounts = self.finance_history.bank_accounts(state, screen.firm_id);
        }
        if let Some(screen) = self.firm_screen.as_mut()
            && state.actors.firms.get(&screen.firm_id).and_then(|f| f.checking_bank()).is_some()
        {
            screen.recent_checking_accounts = self.finance_history.checking_bank_accounts(state, screen.firm_id);
        }
    }

    /// # Attach Tech Details
    ///
    /// Captures research and holders only for [tech], or clears them when
    /// no Tech Tree tech is being watched.
    pub fn attach_tech_details(&mut self, state: &PlayState, tech: Option<usize>) {
        self.tech_details = tech.and_then(|id| TechDetailsSnapshot::capture(state, id));
    }

    /// # Attach Foreign
    ///
    /// Fills [SimSnapshot::foreign] from the foreign history while the
    /// Foreign Exchange screen watches it, or clears it otherwise.
    pub fn attach_foreign(&mut self, state: &PlayState, watching: bool) {
        self.foreign = watching.then(|| self.foreign_history.screen(state));
    }

    /// # Attach Stock
    ///
    /// Fills [SimSnapshot::stock] from the stock history while the Stock
    /// Market screen watches it, or clears it otherwise.
    pub fn attach_stock(&mut self, state: &PlayState, watching: bool) {
        self.stock = watching.then(|| self.stock_history.screen(state));
    }

    /// # Attach Finance
    ///
    /// Fills [SimSnapshot::finance] while the Finance screen watches it, or
    /// clears the screen data otherwise. Daily totals are recorded when the
    /// snapshot is captured.
    pub fn attach_finance(&mut self, state: &PlayState, watching: bool) {
        if watching {
            self.finance = Some(self.finance_history.screen(state));
        } else {
            self.finance = None;
        }
    }

    /// # Attach Detail
    ///
    /// Fills [SimSnapshot::good_detail] for the inspected good, or clears
    /// it when nothing is inspected. Cheap when nothing is inspected.
    pub fn attach_detail(&mut self, state: &PlayState, inspected: Option<usize>) {
        self.inspected_good = inspected;
        self.good_detail = inspected.map(|good| {
            let quote = self.top_goods.iter().chain(self.auction_goods.iter()).find(|q| q.good == good);
            GoodDetailSnapshot::capture(state, good, &self.detail_history, quote)
        });
    }
}

fn good_name(state: &PlayState, good: usize) -> String {
    state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {good}"))
}

fn fmt_amount(x: f64) -> String {
    if (x - x.round()).abs() < 1e-9 {
        format!("{}", x.round() as i64)
    } else {
        format!("{x:.2}")
    }
}

/// Recipe text of a process: inputs -> outputs, bucket slots list members.
fn recipe_text(state: &PlayState, process: &simpler_economy::game::process::Process) -> String {
    let inputs: Vec<String> = process
        .inputs
        .iter()
        .map(|i| {
            if i.bucket.is_empty() {
                format!("{} {}", fmt_amount(i.amount), good_name(state, i.good))
            } else {
                let members: Vec<String> = i.bucket.iter().map(|g| good_name(state, *g)).collect();
                format!("{} ({})", fmt_amount(i.amount), members.join(" / "))
            }
        })
        .collect();
    let outputs: Vec<String> = process.outputs.iter().map(|o| format!("{} {}", fmt_amount(o.amount), good_name(state, o.good))).collect();
    let lhs = if inputs.is_empty() { "nothing".to_string() } else { inputs.join(" + ") };
    let rhs = if outputs.is_empty() { "nothing".to_string() } else { outputs.join(" + ") };
    format!("{lhs} -> {rhs}")
}

/// Units of `good` a firm made today on lines whose process outputs it.
fn firm_made(state: &PlayState, firm: &simpler_economy::game::firm::Firm, good: usize) -> f64 {
    firm.production_lines()
        .map(|l| {
            state
                .factuals
                .get_process(l.process)
                .map(|p| p.outputs.iter().filter(|o| o.good == good).map(|o| o.amount * l.completed.max(0.0)).sum::<f64>())
                .unwrap_or(0.0)
        })
        .sum()
}

/// Units of `good` a pop made today on job lines whose process outputs it.
fn pop_made(state: &PlayState, pop: &simpler_economy::game::pop::Pop, good: usize) -> f64 {
    pop.job
        .lines
        .iter()
        .filter(|l| l.process != 0)
        .map(|l| {
            state
                .factuals
                .get_process(l.process)
                .map(|p| p.outputs.iter().filter(|o| o.good == good).map(|o| o.amount * l.completed.max(0.0)).sum::<f64>())
                .unwrap_or(0.0)
        })
        .sum()
}

fn top_rows(mut rows: Vec<ActorGoodRow>, limit: usize) -> Vec<ActorGoodRow> {
    rows.retain(|r| r.amount > 0.0);
    rows.sort_by(|a, b| b.amount.partial_cmp(&a.amount).unwrap_or(std::cmp::Ordering::Equal).then(a.id.cmp(&b.id)));
    rows.truncate(limit);
    rows
}

/// Most rows in each top-actors list.
pub const TOP_ACTOR_ROWS: usize = 8;

impl GoodDetailSnapshot {
    /// # Capture
    ///
    /// Reads one good's detail out of the play state. `history` is the
    /// per-good daily history carried by the snapshot.
    pub fn capture(state: &PlayState, good: usize, history: &std::collections::BTreeMap<usize, Vec<GoodDaySample>>, quote: Option<&GoodQuote>) -> GoodDetailSnapshot {
        let row = state.market.goods.get(&good);
        let parts = participants(state, good);
        let series = history.get(&good).cloned().unwrap_or_default();

        // Rolling price and trend: from the quote when the good is listed,
        // otherwise from the detail history itself.
        let (rolling_price, trend_pct) = match quote {
            Some(q) => (q.rolling_price, q.trend_pct),
            None => {
                let tail: Vec<f64> = series.iter().rev().take(ROLLING_WINDOW_DAYS).map(|s| s.price).collect();
                let now = mean(&tail);
                let earlier = if series.len() > ROLLING_WINDOW_DAYS {
                    let end = series.len() - ROLLING_WINDOW_DAYS;
                    let start = end.saturating_sub(ROLLING_WINDOW_DAYS);
                    mean(&series[start..end].iter().map(|s| s.price).collect::<Vec<_>>())
                } else {
                    series.first().map(|s| s.rolling_avg).unwrap_or(now)
                };
                (now, if earlier.abs() > 1e-12 { (now - earlier) / earlier * 100.0 } else { 0.0 })
            }
        };
        let rolling_volume = match quote {
            Some(q) => q.rolling_volume,
            None => mean(&series.iter().rev().take(ROLLING_WINDOW_DAYS).map(|s| s.volume).collect::<Vec<_>>()),
        };

        // Inventory by actor type.
        let pop_inv: f64 = state.actors.pops.values().map(|p| p.property.get(&good).map(|r| r.quantity).unwrap_or(0.0)).sum();
        let firm_inv: f64 = state.actors.firms.values().filter(|f| !f.dead).map(|f| f.property.get(&good).map(|r| r.quantity).unwrap_or(0.0)).sum();
        let gov_inv: f64 = state.actors.nations.values().map(|n| n.property.get(&good).copied().unwrap_or(0.0)).sum();
        let inst_inv: f64 = state.actors.institutions.values().map(|i| i.holding(good)).sum();
        let flow = state.market.external.as_ref().and_then(|e| e.total.by_good.get(&good).cloned());

        let actors = vec![
            ActorBreakdownRow {
                kind: "Pops".into(),
                buyers: parts.pops.buyers,
                sellers: parts.pops.sellers,
                inventory: pop_inv,
                offered: row.map(|r| r.pop_offered),
                sought: row.map(|r| r.pop_sought),
                bought: row.map(|r| r.pop_bought),
                sold: row.map(|r| r.pop_sold),
                produced: row.map(|r| r.pop_production),
                consumed: row.map(|r| r.pop_consumption),
                ..default()
            },
            ActorBreakdownRow {
                kind: "Firms".into(),
                buyers: parts.firms.buyers,
                sellers: parts.firms.sellers,
                inventory: firm_inv,
                offered: row.map(|r| r.firm_offered),
                sought: row.map(|r| r.firm_sought),
                bought: row.map(|r| r.firm_bought),
                sold: row.map(|r| r.firm_sold),
                produced: row.map(|r| r.firm_production),
                consumed: row.map(|r| r.firm_consumption),
                ..default()
            },
            ActorBreakdownRow {
                kind: "Government".into(),
                buyers: parts.government.buyers,
                sellers: parts.government.sellers,
                inventory: gov_inv,
                ..default()
            },
            ActorBreakdownRow {
                kind: "Institutions".into(),
                buyers: parts.institutions.buyers,
                sellers: parts.institutions.sellers,
                inventory: inst_inv,
                ..default()
            },
            ActorBreakdownRow {
                kind: "Foreign Market".into(),
                buyers: parts.foreign.buyers,
                sellers: parts.foreign.sellers,
                inventory: 0.0,
                imported: state.market.external.as_ref().map(|_| flow.as_ref().map(|f| f.import_units).unwrap_or(0.0)),
                exported: state.market.external.as_ref().map(|_| flow.as_ref().map(|f| f.export_units).unwrap_or(0.0)),
                ..default()
            },
        ];

        // Individual actors.
        let mut holders = Vec::new();
        let mut producers = Vec::new();
        let mut consumers = Vec::new();
        for f in state.actors.firms.values().filter(|f| !f.dead) {
            let name = if f.name.is_empty() { format!("Firm {}", f.id) } else { f.name.clone() };
            holders.push(ActorGoodRow { actor: "Firm".into(), id: f.id, name: name.clone(), amount: f.property.get(&good).map(|r| r.quantity).unwrap_or(0.0) });
            producers.push(ActorGoodRow { actor: "Firm".into(), id: f.id, name, amount: firm_made(state, f, good) });
        }
        for p in state.actors.pops.values() {
            let name = format!("Pop {}", p.id);
            holders.push(ActorGoodRow { actor: "Pop".into(), id: p.id, name: name.clone(), amount: p.property.get(&good).map(|r| r.quantity).unwrap_or(0.0) });
            producers.push(ActorGoodRow { actor: "Pop".into(), id: p.id, name: name.clone(), amount: pop_made(state, p, good) });
            consumers.push(ActorGoodRow { actor: "Pop".into(), id: p.id, name, amount: p.last_consumed.get(&good).copied().unwrap_or(0.0) });
        }
        for n in state.actors.nations.values() {
            holders.push(ActorGoodRow { actor: "Government".into(), id: n.id, name: n.name.clone(), amount: n.property.get(&good).copied().unwrap_or(0.0) });
        }
        for i in state.actors.institutions.values() {
            let name = state.factuals.institutions.get(&i.id).map(|d| d.name.clone()).unwrap_or_else(|| format!("Institution {}", i.id));
            holders.push(ActorGoodRow { actor: "Institution".into(), id: i.id, name, amount: i.holding(good) });
        }
        let mut sellers = Vec::new();
        for (&(actor, g), &(units, _)) in state.market.sold.iter() {
            if g != good {
                continue;
            }
            use simpler_economy::game::actor::Actor;
            let (kind, id, name) = match actor {
                Actor::Pop(id) => ("Pop", id, format!("Pop {id}")),
                Actor::Firm(id) => ("Firm", id, state.actors.firms.get(&id).map(|f| f.name.clone()).unwrap_or_default()),
                Actor::Nation(id) => ("Government", id, state.actors.nations.get(&id).map(|n| n.name.clone()).unwrap_or_default()),
                Actor::Institution(id) => ("Institution", id, state.factuals.institutions.get(&id).map(|d| d.name.clone()).unwrap_or_default()),
            };
            let name = if name.is_empty() { format!("{kind} {id}") } else { name };
            sellers.push(ActorGoodRow { actor: kind.into(), id, name, amount: units });
        }

        // Processes.
        let mut produced_by = Vec::new();
        let mut consumed_by = Vec::new();
        let mut processes: Vec<&simpler_economy::game::process::Process> = state.factuals.processes.values().collect();
        processes.sort_by_key(|p| p.id);
        for p in processes {
            if p.id == 0 {
                continue;
            }
            let makes: f64 = p.outputs.iter().filter(|o| o.good == good).map(|o| o.amount).sum();
            let draws: f64 = p.inputs.iter().filter(|i| i.good == good || i.bucket.contains(&good)).map(|i| i.amount).sum();
            if makes <= 0.0 && draws <= 0.0 {
                continue;
            }
            let active_firms = state
                .actors
                .firms
                .values()
                .filter(|f| !f.dead && f.production_lines().any(|l| l.process == p.id))
                .count() as u32;
            let active_pops = state.actors.pops.values().filter(|pop| pop.job.lines.iter().any(|l| l.process == p.id)).count() as u32;
            let tech = if p.tech_source == 0 { None } else { state.factuals.tech_tree.get_tech(p.tech_source).map(|t| t.name.clone()) };
            let link = |amount: f64| ProcessLink {
                process: p.id,
                name: p.name.clone(),
                amount,
                recipe: recipe_text(state, p),
                active_firms,
                active_pops,
                tech: tech.clone(),
            };
            if makes > 0.0 {
                produced_by.push(link(makes));
            }
            if draws > 0.0 {
                consumed_by.push(link(draws));
            }
        }

        GoodDetailSnapshot {
            good,
            name: good_name(state, good),
            is_auctioned: state.factuals.is_auctioned(good),
            day: state.turn,
            price: state.market.price(good),
            rolling_price,
            trend_pct,
            volume: row.map(|r| r.volume).unwrap_or(0.0),
            rolling_volume,
            offered: row.map(|r| r.offered).unwrap_or(0.0),
            sought: row.map(|r| r.sought).unwrap_or(0.0),
            wanted: row.map(|r| r.wanted).unwrap_or(0.0),
            salability: row.map(|r| r.salability).unwrap_or(0.0),
            availability: row.map(|r| r.availability).unwrap_or(0.0),
            production: row.map(|r| r.production).unwrap_or(0.0),
            consumption: row.map(|r| r.consumption).unwrap_or(0.0),
            stock: row.map(|r| r.stock).unwrap_or(0.0),
            makers: row.map(|r| r.makers).unwrap_or(0),
            short_days: row.map(|r| r.short_days).unwrap_or(0),
            unmet: row.map(|r| r.unmet).unwrap_or(0.0),
            total_inventory: pop_inv + firm_inv + gov_inv + inst_inv,
            history: series,
            actors,
            top_holders: top_rows(holders, TOP_ACTOR_ROWS),
            top_producers: top_rows(producers, TOP_ACTOR_ROWS),
            top_consumers: top_rows(consumers, TOP_ACTOR_ROWS),
            top_sellers: top_rows(sellers, TOP_ACTOR_ROWS),
            produced_by,
            consumed_by,
        }
    }
}

/// # Record Detail History
///
/// Appends today's market record of every market good to the long daily
/// history used by the Expanded Good Details charts. A capture repeated
/// on the same day replaces that day's sample instead of adding one.
fn record_detail_history(state: &PlayState, previous: Option<&SimSnapshot>) -> std::collections::BTreeMap<usize, Vec<GoodDaySample>> {
    let mut history = previous.map(|p| (*p.detail_history).clone()).unwrap_or_default();
    for (&id, row) in state.market.goods.iter() {
        let series = history.entry(id).or_default();
        if series.last().is_some_and(|s| s.day == state.turn) {
            series.pop();
        }
        series.push(GoodDaySample {
            day: state.turn,
            price: state.market.price(id),
            rolling_avg: 0.0,
            volume: row.volume.max(0.0),
            offered: row.offered.max(0.0),
            sought: row.sought.max(0.0),
            production: row.production.max(0.0),
            consumption: row.consumption.max(0.0),
        });
        if series.len() > DETAIL_HISTORY_DAYS {
            let drop = series.len() - DETAIL_HISTORY_DAYS;
            series.drain(0..drop);
        }
        let start = series.len().saturating_sub(ROLLING_WINDOW_DAYS);
        let avg = mean(&series[start..].iter().map(|s| s.price).collect::<Vec<_>>());
        if let Some(last) = series.last_mut() {
            last.rolling_avg = avg;
        }
    }
    history
}

/// # Debug Command
///
/// Dev console commands. Stubs for a later pass.
#[derive(Clone, Debug, PartialEq)]
pub enum DebugCommand {
    /// Advance exactly this many days, ignoring pause.
    RunDays(u32),
    /// Set the day seed.
    SetSeed(u64),
}

/// # Sim Command
///
/// The narrow write surface from the UI to the sim.
#[derive(Clone, Debug, PartialEq)]
pub enum SimCommand {
    /// Pause or resume the clock.
    SetPaused(bool),
    /// Flip the clock between paused and running, from its current state.
    TogglePause,
    /// Advance one day even while paused.
    StepOnce,
    /// Speed multiplier on the base days per second.
    SetSpeed(f32),
    /// Reload the current example from day 0.
    Reset,
    /// Load an example from day 0.
    SwitchExample(usize),
    /// Start a fresh game from an example (warms up the market, then seeds the player).
    NewGame(usize),
    /// Jump into the current live world, seeding a starter player firm if absent.
    JumpIn,
    /// A player choice for a controlled firm or owner pop.
    Player(PlayerAction),
    /// A dev console command. Stub: recorded, not yet applied.
    Debug(DebugCommand),
    /// Inspect one good in Expanded Good Details (None stops inspecting).
    /// The next published snapshot carries that good's detail, even while
    /// the clock is paused.
    InspectGood(Option<usize>),
    /// Watch the foreign exchange (true) or stop (false). While watched,
    /// each published snapshot carries the Foreign Exchange screen's data.
    WatchForeign(bool),
    /// Watch the stock market (true) or stop (false). While watched,
    /// each published snapshot carries the Stock Market screen's data.
    WatchStock(bool),
    /// Watch the finance screen (true) or stop (false). While watched,
    /// each published snapshot carries the Finance screen's data.
    WatchFinance(bool),
    /// Watch one selected tech (None stops). The next snapshot carries its
    /// research and holders, even while paused.
    WatchTech(Option<usize>),
    /// Watch one firm in the Player Firm screen (None stops).
    WatchFirm(Option<usize>),
}

/// # Sim Bridge
///
/// Owns the live play state, the clock, and the queued commands.
#[derive(Resource)]
pub struct SimBridge {
    pub state: PlayState,
    pub example: usize,
    pub paused: bool,
    /// Speed multiplier: 0.25, 0.5, 1, 2, or 5.
    pub speed: f32,
    /// Days per second at 1x.
    pub base_days_per_second: f32,
    accumulator: f32,
    queue: Vec<SimCommand>,
    /// Stub commands received so far, kept for the later passes that apply them.
    pub deferred: Vec<SimCommand>,
    /// Set when a command fails, shown by the UI.
    pub last_error: Option<String>,
    /// Counts simulated days so the snapshot knows when to refresh.
    pub days_run: u64,
    /// Remaining warmup days before seeding the starter player firm.
    pub warmup_remaining: u32,
    /// Total warmup days requested for the current New Game.
    pub warmup_total: u32,
}

impl SimBridge {
    /// # New
    ///
    /// A bridge running an example, paused or not as paused says.
    pub fn new(example: usize, paused: bool) -> Self {
        let example = example % EXAMPLES.len();
        let (state, last_error) = match load_example(example) {
            Ok(state) => (state, None),
            Err(err) => {
                eprintln!("bevy_client: {err}");
                (load_example(0).expect("the first example scenario loads"), Some(err))
            }
        };
        SimBridge {
            state,
            example,
            paused,
            speed: 1.0,
            base_days_per_second: 2.0,
            accumulator: 0.0,
            queue: Vec::new(),
            deferred: Vec::new(),
            last_error,
            days_run: 0,
            warmup_remaining: 0,
            warmup_total: 0,
        }
    }

    /// # Send
    ///
    /// Queues a command for the next apply.
    pub fn send(&mut self, command: SimCommand) {
        self.queue.push(command);
    }

    /// # Example Name
    ///
    /// The display name of the loaded example.
    pub fn example_name(&self) -> &'static str {
        EXAMPLES[self.example % EXAMPLES.len()].name
    }

    /// # Load
    ///
    /// Replaces the live state with an example at day 0.
    fn load(&mut self, index: usize) {
        let index = index % EXAMPLES.len();
        match load_example(index) {
            Ok(state) => {
                self.state = state;
                self.example = index;
                self.accumulator = 0.0;
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err),
        }
    }

    /// # Apply
    ///
    /// Carries out every queued command in order. Returns true when the
    /// world was replaced (reset, switch, or new game), so callers refresh
    /// the snapshot even if the day did not change.
    pub fn apply(&mut self) -> bool {
        let mut replaced = false;
        let queue = std::mem::take(&mut self.queue);
        for command in queue {
            match command {
                SimCommand::SetPaused(paused) => self.paused = paused,
                SimCommand::TogglePause => self.paused = !self.paused,
                SimCommand::StepOnce => {
                    self.advance_day_checked();
                }
                SimCommand::SetSpeed(speed) => self.speed = speed.clamp(0.25, 10.0),
                SimCommand::Reset => {
                    self.load(self.example);
                    self.warmup_remaining = 0;
                    self.warmup_total = 0;
                    replaced = true;
                }
                SimCommand::SwitchExample(index) => {
                    self.load(index);
                    self.warmup_remaining = 0;
                    self.warmup_total = 0;
                    replaced = true;
                }
                SimCommand::NewGame(index) => {
                    self.load(index);
                    self.paused = false;
                    self.warmup_remaining = NEW_GAME_WARMUP_DAYS;
                    self.warmup_total = NEW_GAME_WARMUP_DAYS;
                    replaced = true;
                }
                SimCommand::JumpIn => {
                    self.warmup_remaining = 0;
                    self.warmup_total = 0;
                    if self.state.player_firm.is_none() {
                        self.state.seed_player_starter(STARTER_COIN_DAYS);
                    }
                }
                SimCommand::Player(action) => {
                    let _ = apply_player_action(&mut self.state, &action);
                }
                stub @ SimCommand::Debug(_) => self.deferred.push(stub),
                // Inspection and view watching are tracked by the worker thread.
                SimCommand::InspectGood(_) | SimCommand::WatchForeign(_) | SimCommand::WatchStock(_) | SimCommand::WatchFinance(_) | SimCommand::WatchTech(_) | SimCommand::WatchFirm(_) => {}
            }
        }
        replaced
    }

    /// # Tick
    ///
    /// Advances the clock by dt seconds of real time, running whole days
    /// as they come due. Paused clocks run nothing. Returns the days run.
    pub fn tick(&mut self, dt: f32) -> u32 {
        if self.paused {
            return 0;
        }
        self.accumulator += dt * self.base_days_per_second * self.speed;
        let mut days = 0;
        // Cap days per frame so a slow frame does not spiral.
        while self.accumulator >= 1.0 && days < 8 {
            self.accumulator -= 1.0;
            if !self.advance_day_checked() {
                break;
            }
            days += 1;
        }
        if self.accumulator > 8.0 {
            self.accumulator = 0.0;
        }
        days
    }
}

/// # Drive Sim
///
/// Applies queued commands, runs the clock, and refreshes [SimSnapshot]
/// when a day ran or the world was replaced.
pub fn drive_sim(time: Res<Time>, mut bridge: ResMut<SimBridge>, mut snapshot: ResMut<SimSnapshot>) {
    let replaced = bridge.apply();
    let days = bridge.tick(time.delta_secs());
    if replaced || days > 0 || snapshot.day != bridge.state.turn {
        let previous = if replaced { None } else { Some(snapshot.clone()) };
        let name = bridge.example_name();
        *snapshot = SimSnapshot::capture(&bridge.state, name, previous.as_ref());
    }
}

impl SimBridge {
    /// # Stamp
    ///
    /// Writes the clock state and the carried-out command count into a
    /// snapshot, so the UI can read pause, speed, and example from it.
    /// # Advance Day Checked
    ///
    /// Runs one simulation day inside `catch_unwind` so a panic in the
    /// simulation pauses cleanly and surfaces `last_error` instead of
    /// killing the background worker thread silently.
    pub fn advance_day_checked(&mut self) -> bool {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.state.advance_turn_with_player_seed(false);
        }));
        match res {
            Ok(()) => {
                self.days_run += 1;
                true
            }
            Err(payload) => {
                let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                    (*s).to_string()
                } else if let Some(s) = payload.downcast_ref::<String>() {
                    s.clone()
                } else {
                    "simulation panicked".to_string()
                };
                self.paused = true;
                self.accumulator = 0.0;
                let text = format!("Day {} error: {msg}", self.state.turn);
                eprintln!("{text}");
                self.last_error = Some(text);
                false
            }
        }
    }

    /// # Warmup Progress
    ///
    /// Current New Game warmup progress, or `None` when not warming up.
    pub fn warmup_progress(&self) -> Option<WarmupProgress> {
        (self.warmup_remaining > 0 && self.warmup_total > 0).then(|| WarmupProgress {
            done: self.warmup_total.saturating_sub(self.warmup_remaining),
            total: self.warmup_total,
        })
    }

    pub fn stamp(&self, snapshot: &mut SimSnapshot, commands_applied: u64) {
        snapshot.paused = self.paused;
        snapshot.speed = self.speed;
        snapshot.example = self.example;
        snapshot.commands_applied = commands_applied;
        snapshot.player_firm_id = self.state.player_firm;
        snapshot.warmup = self.warmup_progress();
        snapshot.last_error = self.last_error.clone();
    }

    /// # Seconds Until Next Day
    ///
    /// How long until the clock runs its next day, or `None` while paused.
    pub fn seconds_until_next_day(&self) -> Option<f32> {
        if self.paused {
            return None;
        }
        let rate = (self.base_days_per_second * self.speed).max(0.01);
        Some(((1.0 - self.accumulator).max(0.0)) / rate)
    }
}

/// # Worker Message
///
/// What the UI sends the simulation thread.
enum WorkerMsg {
    Command(SimCommand),
    Shutdown,
}

/// # Completed Read
///
/// A read-only copy of the last completed simulation state. The UI can read
/// one good from it while the simulation thread is busy advancing a day.
struct CompletedRead {
    state: PlayState,
    snapshot: SimSnapshot,
}

type SharedRead = std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<CompletedRead>>>>;

/// # Save Completed Read
///
/// Copies the completed [state] and retains its matching [snapshot] for
/// immediate detail reads. The previous copy is dropped outside the lock.
fn save_completed_read(shared: &SharedRead, state: &PlayState, snapshot: &SimSnapshot) {
    let copy = PlayState {
        factuals: state.factuals.clone(),
        player_pop: state.player_pop,
        player_firm: state.player_firm,
        market: state.market.clone(),
        actors: simpler_economy::game::actors::Actors {
            pops: state.actors.pops.clone(),
            firms: state.actors.firms.clone(),
            institutions: state.actors.institutions.clone(),
            nations: state.actors.nations.clone(),
        },
        ledger: state.ledger.clone(),
        turn: state.turn,
        is_paused: state.is_paused,
    };
    let retained = snapshot.clone();
    let next = std::sync::Arc::new(CompletedRead { state: copy, snapshot: retained });
    let previous = shared.lock().unwrap_or_else(|e| e.into_inner()).replace(next);
    drop(previous);
}

/// # Pending Detail
///
/// An inspection request the simulation thread has not yet acknowledged.
struct PendingDetail {
    good: usize,
    command: u64,
    world_barrier: u64,
    delivered: bool,
}

/// # Threaded Sim
///
/// A [SimBridge] running on its own thread. The UI sends [SimCommand]s
/// without waiting and picks up the newest [SimSnapshot] each frame with
/// [ThreadedSim::poll], so a slow simulated day never stalls rendering.
///
/// The thread keeps the clock: it sleeps on `recv_timeout` until the next
/// command or the next day is due, so it never busy-spins. Dropping the
/// resource tells the thread to stop and joins it.
#[derive(Resource)]
pub struct ThreadedSim {
    tx: std::sync::mpsc::Sender<WorkerMsg>,
    rx: std::sync::Mutex<std::sync::mpsc::Receiver<SimSnapshot>>,
    handle: Option<std::thread::JoinHandle<()>>,
    /// Commands sent so far.
    commands_sent: u64,
    completed: SharedRead,
    latest: Option<SimSnapshot>,
    pending_detail: Option<PendingDetail>,
    world_barrier: u64,
    /// Clock mirror, updated when commands are sent and reconciled from
    /// snapshots that reflect every command sent so far.
    pub paused: bool,
    pub speed: f32,
    pub example: usize,
    /// Last error reported by loading an example, if any.
    pub last_error: Option<String>,
    /// Day of the newest snapshot the UI has taken, so the sim thread can
    /// stay at most one day ahead of what is displayed.
    displayed_day: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl ThreadedSim {
    /// # New
    ///
    /// Starts the simulation thread on an example, paused or not.
    pub fn new(example: usize, paused: bool) -> Self {
        let (tx, cmd_rx) = std::sync::mpsc::channel::<WorkerMsg>();
        let (snap_tx, rx) = std::sync::mpsc::channel::<SimSnapshot>();
        let bridge = SimBridge::new(example, paused);
        let example = bridge.example;
        let last_error = bridge.last_error.clone();
        let completed: SharedRead = Default::default();
        let worker_completed = completed.clone();
        let displayed_day = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker_displayed = displayed_day.clone();
        let handle = std::thread::Builder::new()
            .name("simpler-economy-sim".into())
            .spawn(move || run_worker(bridge, cmd_rx, snap_tx, worker_completed, worker_displayed))
            .expect("spawn the simulation thread");
        ThreadedSim {
            tx,
            rx: std::sync::Mutex::new(rx),
            handle: Some(handle),
            commands_sent: 0,
            completed,
            latest: None,
            pending_detail: None,
            world_barrier: 0,
            paused,
            speed: 1.0,
            example,
            last_error,
            displayed_day,
        }
    }

    /// # Send
    ///
    /// Queues a command for the simulation thread. Never blocks.
    pub fn send(&mut self, command: SimCommand) {
        match command {
            SimCommand::SetPaused(p) => self.paused = p,
            SimCommand::TogglePause => self.paused = !self.paused,
            SimCommand::SetSpeed(s) => self.speed = s.clamp(0.25, 10.0),
            SimCommand::Reset => {}
            SimCommand::SwitchExample(i) => self.example = i % EXAMPLES.len(),
            SimCommand::NewGame(i) => {
                self.example = i % EXAMPLES.len();
                self.paused = false;
            }
            SimCommand::StepOnce
            | SimCommand::JumpIn
            | SimCommand::Player(_)
            | SimCommand::Debug(_)
            | SimCommand::InspectGood(_)
            | SimCommand::WatchForeign(_)
            | SimCommand::WatchStock(_)
            | SimCommand::WatchFinance(_)
            | SimCommand::WatchTech(_)
            | SimCommand::WatchFirm(_) => {}
        }
        self.commands_sent += 1;
        match command {
            SimCommand::InspectGood(Some(good)) => {
                self.pending_detail = Some(PendingDetail {
                    good,
                    command: self.commands_sent,
                    world_barrier: self.world_barrier,
                    delivered: false,
                });
            }
            SimCommand::InspectGood(None) => self.pending_detail = None,
            SimCommand::Reset | SimCommand::SwitchExample(_) | SimCommand::NewGame(_) => {
                self.world_barrier = self.commands_sent;
                self.pending_detail = None;
            }
            _ => {}
        }
        let _ = self.tx.send(WorkerMsg::Command(command));
    }

    /// # Poll
    ///
    /// Takes the newest snapshot the thread has published since the last
    /// poll, if any. Never blocks. A requested good's detail is read from
    /// the last completed state when the simulation thread has not yet
    /// acknowledged the request.
    pub fn poll(&mut self) -> Option<SimSnapshot> {
        let mut newest = None;
        let rx = self.rx.get_mut().unwrap_or_else(|e| e.into_inner());
        while let Ok(snapshot) = rx.try_recv() {
            newest = Some(snapshot);
        }
        if let Some(s) = &newest {
            self.displayed_day.store(s.day, std::sync::atomic::Ordering::Relaxed);
            if s.commands_applied >= self.commands_sent {
                self.paused = s.paused;
                self.speed = s.speed;
                self.example = s.example;
            }
            self.last_error = s.last_error.clone();
            self.latest = Some(s.clone());
        } else if !self.is_running() {
            self.paused = true;
            let day = self.latest.as_ref().map(|s| s.day).unwrap_or(0);
            let stopped = "Simulation worker stopped unexpectedly";
            if !self.last_error.as_deref().is_some_and(|e| e.ends_with(stopped)) {
                let text = format!("Day {day} error: {stopped}");
                eprintln!("{text}");
                self.last_error = Some(text);
            }
        }

        let Some(request) = self.pending_detail.as_ref() else { return newest };
        let Some(latest) = self.latest.as_ref() else { return newest };
        if latest.commands_applied >= request.command {
            self.pending_detail = None;
            return newest;
        }
        if request.delivered && newest.is_none() {
            return None;
        }
        if latest.commands_applied < request.world_barrier {
            return newest;
        }
        let completed = self.completed.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(completed) = completed else { return newest };
        if completed.snapshot.commands_applied < request.world_barrier {
            return newest;
        }

        // Use the matching completed snapshot if the worker copied a newer
        // day just before this poll read the cache.
        let same = std::sync::Arc::ptr_eq(&latest.detail_history, &completed.snapshot.detail_history);
        let mut out = if same { latest.clone() } else { completed.snapshot.clone() };
        out.attach_detail(&completed.state, Some(request.good));
        if !same {
            self.latest = Some(completed.snapshot.clone());
        }
        if let Some(request) = self.pending_detail.as_mut() {
            request.delivered = true;
        }
        Some(out)
    }

    /// # Is Running
    ///
    /// Whether the simulation thread is still alive.
    pub fn is_running(&self) -> bool {
        self.handle.as_ref().is_some_and(|h| !h.is_finished())
    }
}

impl Drop for ThreadedSim {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerMsg::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// # Run Worker
///
/// The simulation thread body.
fn run_worker(mut bridge: SimBridge, rx: std::sync::mpsc::Receiver<WorkerMsg>, tx: std::sync::mpsc::Sender<SimSnapshot>, completed: SharedRead, displayed_day: std::sync::Arc<std::sync::atomic::AtomicU64>) {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::{Duration, Instant};

    let mut applied = 0u64;
    let mut inspected: Option<usize> = None;
    let mut watching_foreign = false;
    let mut watching_stock = false;
    let mut watching_finance = false;
    let mut watched_tech: Option<usize> = None;
    let mut watched_firm: Option<usize> = None;
    let mut snapshot = SimSnapshot::capture(&bridge.state, bridge.example_name(), None);
    snapshot.attach_detail(&bridge.state, inspected);
    snapshot.attach_foreign(&bridge.state, watching_foreign);
    snapshot.attach_stock(&bridge.state, watching_stock);
    snapshot.attach_finance(&bridge.state, watching_finance);
    snapshot.attach_tech_details(&bridge.state, watched_tech);
    snapshot.attach_firm(&bridge.state, watched_firm);
    bridge.stamp(&mut snapshot, applied);
    save_completed_read(&completed, &bridge.state, &snapshot);
    if tx.send(snapshot.clone()).is_err() {
        return;
    }
    let mut last = Instant::now();
    let mut pending: Vec<SimCommand> = Vec::new();
    loop {
        let shown = displayed_day.load(std::sync::atomic::Ordering::Relaxed);
        // At 1x the sim may compute one day while the previous day is displayed.
        // Faster speeds may run up to 2 days ahead of the displayed day.
        let lead = if bridge.speed > 1.0 { 1 } else { 0 };
        let ahead = bridge.state.turn > shown.saturating_add(lead);
        let wait = if !pending.is_empty() {
            Duration::from_millis(0)
        } else if ahead && !bridge.paused {
            Duration::from_millis(4)
        } else if bridge.warmup_remaining > 0 {
            Duration::from_millis(1)
        } else {
            match bridge.seconds_until_next_day() {
                // Wake a little after the day is due; cap so a clock change is never missed for long.
                Some(secs) => Duration::from_secs_f32(secs.clamp(0.0, 0.25)) + Duration::from_micros(200),
                None => Duration::from_millis(250),
            }
        };
        let mut commands = std::mem::take(&mut pending);
        let mut stop = false;
        if commands.is_empty() {
            match rx.recv_timeout(wait) {
                Ok(WorkerMsg::Shutdown) => break,
                Ok(WorkerMsg::Command(c)) => commands.push(c),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        loop {
            match rx.try_recv() {
                Ok(WorkerMsg::Shutdown) => {
                    stop = true;
                    break;
                }
                Ok(WorkerMsg::Command(c)) => commands.push(c),
                Err(_) => break,
            }
        }

        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f32();
        last = now;

        let mut changed = false;
        // Commands first, then the clock, matching the old synchronous order.
        for command in commands {
            if let SimCommand::InspectGood(good) = command {
                inspected = good;
                // Refresh the detail right away, even while paused.
                snapshot.attach_detail(&bridge.state, inspected);
                snapshot.attach_foreign(&bridge.state, watching_foreign);
                snapshot.attach_stock(&bridge.state, watching_stock);
                snapshot.attach_finance(&bridge.state, watching_finance);
                snapshot.attach_tech_details(&bridge.state, watched_tech);
            }
            if let SimCommand::WatchTech(tech) = command {
                watched_tech = tech;
                snapshot.attach_tech_details(&bridge.state, watched_tech);
            }
            if let SimCommand::WatchFirm(firm) = command {
                watched_firm = firm;
                snapshot.attach_firm(&bridge.state, watched_firm);
            }
            let is_jump_in = matches!(command, SimCommand::JumpIn);
            if let SimCommand::WatchForeign(watch) = command {
                watching_foreign = watch;
                // Refresh the foreign data right away, even while paused.
                snapshot.attach_foreign(&bridge.state, watching_foreign);
                snapshot.attach_tech_details(&bridge.state, watched_tech);
            }
            if let SimCommand::WatchStock(watch) = command {
                watching_stock = watch;
                // Refresh the stock data right away, even while paused.
                snapshot.attach_stock(&bridge.state, watching_stock);
                snapshot.attach_finance(&bridge.state, watching_finance);
            }
            if let SimCommand::WatchFinance(watch) = command {
                watching_finance = watch;
                // Refresh the finance data right away, even while paused.
                snapshot.attach_finance(&bridge.state, watching_finance);
            }
            bridge.send(command);
            let was_replaced = bridge.apply();
            applied += 1;
            changed = true;
            if was_replaced {
                // Publish the fresh world before later commands act on it.
                snapshot = SimSnapshot::capture(&bridge.state, bridge.example_name(), None);
                snapshot.attach_detail(&bridge.state, inspected);
                snapshot.attach_foreign(&bridge.state, watching_foreign);
                snapshot.attach_stock(&bridge.state, watching_stock);
                snapshot.attach_finance(&bridge.state, watching_finance);
                snapshot.attach_tech_details(&bridge.state, watched_tech);
                snapshot.attach_firm(&bridge.state, watched_firm);
                bridge.stamp(&mut snapshot, applied);
                save_completed_read(&completed, &bridge.state, &snapshot);
                if tx.send(snapshot.clone()).is_err() {
                    return;
                }
                changed = false;
            } else if is_jump_in || (bridge.days_run > 0 && snapshot.day != bridge.state.turn) {
                snapshot = SimSnapshot::capture(&bridge.state, bridge.example_name(), Some(&snapshot));
                snapshot.attach_detail(&bridge.state, inspected);
                snapshot.attach_foreign(&bridge.state, watching_foreign);
                snapshot.attach_stock(&bridge.state, watching_stock);
                snapshot.attach_finance(&bridge.state, watching_finance);
                snapshot.attach_tech_details(&bridge.state, watched_tech);
                snapshot.attach_firm(&bridge.state, watched_firm);
                bridge.stamp(&mut snapshot, applied);
                save_completed_read(&completed, &bridge.state, &snapshot);
                if tx.send(snapshot.clone()).is_err() {
                    return;
                }
                changed = false;
            }
        }

        // Publish command results, including inspection requests, before
        // starting any due days, so the UI does not wait for those days.
        if changed && (bridge.warmup_remaining > 0 || (!bridge.paused && bridge.accumulator + dt * bridge.base_days_per_second * bridge.speed >= 1.0)) {
            snapshot.attach_detail(&bridge.state, inspected);
            snapshot.attach_foreign(&bridge.state, watching_foreign);
            snapshot.attach_stock(&bridge.state, watching_stock);
            snapshot.attach_finance(&bridge.state, watching_finance);
            snapshot.attach_tech_details(&bridge.state, watched_tech);
            snapshot.attach_firm(&bridge.state, watched_firm);
            bridge.stamp(&mut snapshot, applied);
            if tx.send(snapshot.clone()).is_err() {
                return;
            }
            changed = false;
        }

        // Warm up a New Game market in small chunks so the UI stays responsive.
        if bridge.warmup_remaining > 0 {
            let mut chunk = 0;
            while bridge.warmup_remaining > 0 && chunk < 5 {
                let ok = bridge.advance_day_checked();
                bridge.warmup_remaining -= 1;
                chunk += 1;
                if !ok {
                    bridge.warmup_remaining = 0;
                    break;
                }
            }
            if bridge.warmup_remaining == 0 && bridge.state.player_firm.is_none() {
                bridge.state.seed_player_starter(STARTER_COIN_DAYS);
            }
            snapshot = SimSnapshot::capture(&bridge.state, bridge.example_name(), Some(&snapshot));
            snapshot.attach_detail(&bridge.state, inspected);
            snapshot.attach_foreign(&bridge.state, watching_foreign);
            snapshot.attach_stock(&bridge.state, watching_stock);
            snapshot.attach_finance(&bridge.state, watching_finance);
            snapshot.attach_tech_details(&bridge.state, watched_tech);
            snapshot.attach_firm(&bridge.state, watched_firm);
            bridge.stamp(&mut snapshot, applied);
            save_completed_read(&completed, &bridge.state, &snapshot);
            if tx.send(snapshot.clone()).is_err() {
                return;
            }
            changed = false;
            bridge.accumulator = 0.0;
        } else if !bridge.paused {
            bridge.accumulator += dt * bridge.base_days_per_second * bridge.speed;
            let mut days = 0;
            while bridge.accumulator >= 1.0 && days < 8 {
                let shown = displayed_day.load(std::sync::atomic::Ordering::Relaxed);
                let lead = if bridge.speed > 1.0 { 1 } else { 0 };
                if bridge.state.turn > shown.saturating_add(lead) {
                    break;
                }
                bridge.accumulator -= 1.0;
                let ok = bridge.advance_day_checked();
                days += 1;
                snapshot = SimSnapshot::capture(&bridge.state, bridge.example_name(), Some(&snapshot));
                snapshot.attach_detail(&bridge.state, inspected);
                snapshot.attach_foreign(&bridge.state, watching_foreign);
                snapshot.attach_stock(&bridge.state, watching_stock);
                snapshot.attach_finance(&bridge.state, watching_finance);
                snapshot.attach_tech_details(&bridge.state, watched_tech);
                snapshot.attach_firm(&bridge.state, watched_firm);
                bridge.stamp(&mut snapshot, applied);
                save_completed_read(&completed, &bridge.state, &snapshot);
                if tx.send(snapshot.clone()).is_err() {
                    return;
                }
                changed = false;
                if !ok {
                    break;
                }
                let mut interrupted = false;
                loop {
                    match rx.try_recv() {
                        Ok(WorkerMsg::Shutdown) => {
                            stop = true;
                            interrupted = true;
                            break;
                        }
                        Ok(WorkerMsg::Command(c)) => {
                            pending.push(c);
                            interrupted = true;
                        }
                        Err(_) => break,
                    }
                }
                if interrupted || bridge.paused {
                    break;
                }
            }
            if bridge.accumulator > 8.0 {
                bridge.accumulator = 0.0;
            }
        }
        if changed {
            snapshot.attach_detail(&bridge.state, inspected);
            snapshot.attach_foreign(&bridge.state, watching_foreign);
            snapshot.attach_stock(&bridge.state, watching_stock);
            snapshot.attach_finance(&bridge.state, watching_finance);
            snapshot.attach_tech_details(&bridge.state, watched_tech);
            snapshot.attach_firm(&bridge.state, watched_firm);
            bridge.stamp(&mut snapshot, applied);
            save_completed_read(&completed, &bridge.state, &snapshot);
            if tx.send(snapshot.clone()).is_err() {
                return;
            }
        }
        if stop {
            break;
        }
    }
}

/// # Poll Sim
///
/// Copies the newest snapshot from the simulation thread into
/// [SimSnapshot] when one arrived. Never waits on the simulation.
pub fn poll_sim(mut sim: ResMut<ThreadedSim>, mut snapshot: ResMut<SimSnapshot>) {
    if let Some(newest) = sim.poll() {
        *snapshot = newest;
    }
}

/// # Poll Requested Detail
///
/// Delivers a detail request made earlier in this frame before Expanded
/// Good Details refreshes, without waiting for another frame.
pub fn poll_requested_detail(mut sim: ResMut<ThreadedSim>, mut snapshot: ResMut<SimSnapshot>) {
    if sim.pending_detail.as_ref().is_some_and(|request| !request.delivered) {
        if let Some(newest) = sim.poll() {
            *snapshot = newest;
        }
    }
}

#[cfg(test)]
mod threaded_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(sim: &mut ThreadedSim, mut done: impl FnMut(&SimSnapshot) -> bool) -> SimSnapshot {
        let start = Instant::now();
        let mut last = None;
        while start.elapsed() < Duration::from_secs(60) {
            if let Some(s) = sim.poll() {
                if done(&s) {
                    return s;
                }
                last = Some(s);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for the simulation thread; last {last:?}");
    }

    #[test]
    fn threaded_sim_round_trip_without_blocking() {
        let mut sim = ThreadedSim::new(0, true);
        let first = wait_for(&mut sim, |s| s.commands_applied == 0);
        assert_eq!(first.day, 0);
        assert!(first.paused);
        let t = Instant::now();
        sim.send(SimCommand::StepOnce);
        sim.send(SimCommand::StepOnce);
        assert!(t.elapsed() < Duration::from_millis(50), "send must not block");
        let s = wait_for(&mut sim, |s| s.day >= 2 && s.commands_applied >= 2);
        assert_eq!(s.day, 2);
        assert!(s.paused);
        sim.send(SimCommand::SwitchExample(2));
        let s = wait_for(&mut sim, |s| s.example == 2 && s.commands_applied >= 3);
        assert_eq!(s.day, 0);
        assert_eq!(sim.example, 2);
        assert!(sim.is_running());
    }

    #[test]
    fn dead_simulation_worker_always_pauses_and_reports_the_day() {
        let mut sim = ThreadedSim::new(0, true);
        wait_for(&mut sim, |_| true);
        sim.tx.send(WorkerMsg::Shutdown).unwrap();
        sim.handle.take().unwrap().join().unwrap();
        sim.poll();
        for previous in [None, Some("Day 0 error: earlier failure".to_string())] {
            sim.last_error = previous;
            sim.paused = false;
            sim.poll();
            assert!(sim.paused);
            let error = sim.last_error.clone().unwrap();
            assert!(error.starts_with("Day ") && error.ends_with("error: Simulation worker stopped unexpectedly"), "{error}");
        }
    }

    #[test]
    fn threaded_sim_clock_runs_and_pauses() {
        let mut sim = ThreadedSim::new(0, false);
        let s = wait_for(&mut sim, |s| s.day >= 2);
        assert!(s.day >= 2);
        sim.send(SimCommand::SetPaused(true));
        let s = wait_for(&mut sim, |s| s.paused && s.commands_applied >= 1);
        std::thread::sleep(Duration::from_millis(300));
        let later = sim.poll().map(|s| s.day).unwrap_or(s.day);
        assert!(later <= s.day + 1, "paused clock keeps running: {} -> {later}", s.day);
        assert!(sim.paused);
    }

    #[test]
    fn threaded_sim_drop_stops_thread() {
        let sim = ThreadedSim::new(0, false);
        let t = Instant::now();
        drop(sim);
        assert!(t.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn rolling_average_smooths_daily_volume() {
        let mut state = crate::scenario::load_example(0).unwrap();
        let mut prev: Option<SimSnapshot> = None;
        let mut spot_jumps = 0.0;
        let mut rolling_jumps = 0.0;
        let mut checked = 0;
        for day in 0..30 {
            state.advance_turn();
            let snap = SimSnapshot::capture(&state, "Market Town", prev.as_ref());
            for q in &snap.top_goods {
                let h = &snap.history[&q.good];
                assert!(h.volumes.len() <= ROLLING_WINDOW_DAYS);
                let expect = h.volumes.iter().sum::<f64>() / h.volumes.len() as f64;
                assert!((q.rolling_volume - expect).abs() < 1e-9);
                assert!((0.0..=100.0 + 1e-9).contains(&q.market_share));
                if day > 12 {
                    if let Some(p) = prev.as_ref().and_then(|p| p.top_goods.iter().find(|p| p.good == q.good)) {
                        spot_jumps += (q.volume - p.volume).abs();
                        rolling_jumps += (q.rolling_volume - p.rolling_volume).abs();
                        checked += 1;
                    }
                }
            }
            for pair in snap.top_goods.windows(2) {
                assert!(pair[0].rolling_volume >= pair[1].rolling_volume);
            }
            prev = Some(snap);
        }
        assert!(checked > 0);
        assert!(rolling_jumps < spot_jumps, "rolling {rolling_jumps} should move less than spot {spot_jumps}");
    }

    #[test]
    fn replaced_world_starts_fresh_history() {
        let mut bridge = SimBridge::new(0, true);
        for _ in 0..5 {
            bridge.send(SimCommand::StepOnce);
            bridge.apply();
        }
        let a = SimSnapshot::capture(&bridge.state, bridge.example_name(), None);
        assert!(a.history.values().all(|h| h.prices.len() == 1));
    }
}


#[cfg(test)]
mod participant_tests {
    use super::*;

    #[test]
    fn snapshot_lists_active_goods_with_real_participants_and_multiday_trend() {
        let mut state = crate::scenario::load_example(0).unwrap();
        let mut prev: Option<SimSnapshot> = None;
        for _ in 0..30 {
            state.advance_turn();
            prev = Some(SimSnapshot::capture(&state, "Market Town", prev.as_ref()));
        }
        let snap = prev.unwrap();
        assert!(snap.top_goods.len() > 8, "more than the old 8-good cap: {}", snap.top_goods.len());
        // No cap on the listed market goods: the chart caps its flocks instead.
        assert!(snap.top_goods.iter().all(|q| snap.history[&q.good].listed));
        let listed = snap.top_goods.len();
        println!("market goods listed at day 30: {listed}");
        let currency = state.market.principal();
        for q in &snap.top_goods {
            assert_ne!(Some(q.good), currency);
            assert_ne!(q.name, "time");
            assert!(!state.factuals.is_money(q.good));
            let p = participants(&state, q.good);
            assert_eq!(q.pops, p.pops);
            assert_eq!(q.firms, p.firms);
            assert_eq!(q.government, p.government);
            assert_eq!(q.institutions, p.institutions);
            assert_eq!(q.foreign, p.foreign);
            let h = &snap.history[&q.good];
            assert!((q.rolling_production - mean(&h.productions)).abs() < 1e-9);
        }
        assert!(snap.top_goods.iter().any(|q| q.buyers() > 0 && q.sellers() > 0));
        // Multi-day trend compares rolling prices a window apart.
        for q in &snap.top_goods {
            let h = &snap.history[&q.good];
            assert!(h.rolling_prices.len() <= ROLLING_WINDOW_DAYS + 1);
            assert!(q.trend_pct.is_finite());
        }
    }
}

#[cfg(test)]
mod pause_speed_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn toggle_pause_flips_the_clock_both_ways() {
        let mut bridge = SimBridge::new(0, false);
        bridge.send(SimCommand::TogglePause);
        bridge.apply();
        assert!(bridge.paused, "toggle pauses a running clock");
        assert_eq!(bridge.tick(10.0), 0);
        bridge.send(SimCommand::TogglePause);
        bridge.apply();
        assert!(!bridge.paused, "toggle resumes a paused clock");
        assert!(bridge.tick(1.0) > 0);
        // Two toggles in one batch cancel out; order is preserved.
        bridge.send(SimCommand::TogglePause);
        bridge.send(SimCommand::SetPaused(true));
        bridge.send(SimCommand::TogglePause);
        bridge.apply();
        assert!(!bridge.paused);
    }

    #[test]
    fn slow_speeds_pace_the_clock() {
        for (speed, expect_days) in [(0.25f32, 0u32), (0.5, 1), (1.0, 2)] {
            let mut bridge = SimBridge::new(0, false);
            bridge.send(SimCommand::SetSpeed(speed));
            bridge.apply();
            assert_eq!(bridge.speed, speed);
            // Base is 2 days per second, so one second runs 2 * speed days.
            let days = bridge.tick(1.0);
            assert_eq!(days, expect_days, "speed {speed}");
        }
        let mut bridge = SimBridge::new(0, false);
        bridge.send(SimCommand::SetSpeed(0.25));
        bridge.apply();
        assert_eq!(bridge.tick(2.0), 1, "0.25x runs one day every two seconds");
    }

    #[test]
    fn threaded_toggle_pause_and_slow_speeds() {
        let mut sim = ThreadedSim::new(0, false);
        assert!(!sim.paused);
        sim.send(SimCommand::TogglePause);
        assert!(sim.paused, "mirror flips at once");
        sim.send(SimCommand::TogglePause);
        assert!(!sim.paused, "mirror flips back at once");
        sim.send(SimCommand::TogglePause);
        assert!(sim.paused);
        sim.send(SimCommand::SetSpeed(0.5));
        assert_eq!(sim.speed, 0.5);
        sim.send(SimCommand::SetSpeed(0.25));
        assert_eq!(sim.speed, 0.25);
        let start = Instant::now();
        let mut seen = None;
        while start.elapsed() < Duration::from_secs(60) {
            if let Some(s) = sim.poll() {
                if s.commands_applied >= 5 {
                    seen = Some(s);
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let s = seen.expect("thread applied the commands");
        assert!(s.paused);
        assert_eq!(s.speed, 0.25);
        assert!(sim.paused, "reconciled mirror stays paused");
        assert_eq!(sim.speed, 0.25);
    }
}

#[cfg(test)]
mod auction_split_tests {
    use super::*;

    #[test]
    fn auction_goods_are_separated_from_market_goods() {
        let mut state = crate::scenario::load_example(0).unwrap();
        let mut prev: Option<SimSnapshot> = None;
        let mut saw_auction = false;
        for _ in 0..30 {
            state.advance_turn();
            let snap = SimSnapshot::capture(&state, "Market Town", prev.as_ref());
            for q in &snap.top_goods {
                assert!(!state.factuals.is_auctioned(q.good), "auction good {} ({}) leaked into top_goods", q.good, q.name);
            }
            for q in &snap.auction_goods {
                assert!(state.factuals.is_auctioned(q.good), "{} ({}) is not an auction good", q.good, q.name);
                assert!(!snap.top_goods.iter().any(|m| m.good == q.good));
                let h = &snap.history[&q.good];
                assert!((q.rolling_volume - mean(&h.volumes)).abs() < 1e-9);
                assert!((q.rolling_production - mean(&h.productions)).abs() < 1e-9);
            }
            saw_auction |= !snap.auction_goods.is_empty();
            prev = Some(snap);
        }
        let snap = prev.unwrap();
        assert!(!snap.top_goods.is_empty());
        assert!(saw_auction, "expected at least one auction good to be ranked over 30 days");
        let names: Vec<&str> = snap.auction_goods.iter().map(|q| q.name.as_str()).collect();
        println!("auction goods at day 30: {names:?}; market goods: {}", snap.top_goods.len());
    }
}

#[cfg(test)]
mod good_detail_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(sim: &mut ThreadedSim, mut done: impl FnMut(&SimSnapshot) -> bool) -> SimSnapshot {
        let start = Instant::now();
        let mut last = None;
        while start.elapsed() < Duration::from_secs(60) {
            if let Some(s) = sim.poll() {
                if done(&s) {
                    return s;
                }
                last = Some(s);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for the simulation thread; last {last:?}");
    }

    #[test]
    fn good_detail_populates_history_actors_and_processes_even_while_paused() {
        let mut sim = ThreadedSim::new(0, true);
        let mut s = wait_for(&mut sim, |s| s.commands_applied == 0);
        assert!(s.good_detail.is_none(), "no detail until a good is inspected");
        for _ in 0..30 {
            sim.send(SimCommand::StepOnce);
        }
        s = wait_for(&mut sim, |s| s.day >= 30 && s.commands_applied >= 30);
        assert!(s.paused);
        let q = s.top_goods.first().expect("a traded market good by day 30").clone();
        let applied = s.commands_applied;
        sim.send(SimCommand::InspectGood(Some(q.good)));
        s = wait_for(&mut sim, |s| s.commands_applied > applied && s.good_detail.as_ref().is_some_and(|d| d.good == q.good));
        assert_eq!(s.day, 30, "inspecting does not advance the paused clock");
        let d = s.good_detail.clone().unwrap();
        assert_eq!(d.name, q.name);
        assert!(!d.is_auctioned);
        // The good enters the market's goods on the first day it is listed,
        // so its history starts there and runs to today.
        assert!(d.history.len() >= 25 && d.history.len() <= 31, "history len {}", d.history.len());
        assert_eq!(d.history.last().unwrap().day, 30);
        assert!(d.history.windows(2).all(|w| w[1].day == w[0].day + 1), "one sample per day");
        assert!((d.history.last().unwrap().price - q.price).abs() < 1e-9);
        assert!((d.price - q.price).abs() < 1e-9);
        assert!((d.rolling_price - q.rolling_price).abs() < 1e-9);
        assert_eq!(d.actors.len(), 5);
        assert_eq!(d.actors[0].buyers, q.pops.buyers);
        assert_eq!(d.actors[1].sellers, q.firms.sellers);
        let held: f64 = d.actors.iter().map(|a| a.inventory).sum();
        assert!((held - d.total_inventory).abs() < 1e-9);
        assert!(!d.produced_by.is_empty() || !d.consumed_by.is_empty(), "a traded good appears in some recipe");
        for link in d.produced_by.iter().chain(d.consumed_by.iter()) {
            assert!(link.amount > 0.0);
            assert!(link.recipe.contains("->"));
        }
        assert!(d.top_holders.len() <= TOP_ACTOR_ROWS);
        assert!(d.top_holders.windows(2).all(|w| w[0].amount >= w[1].amount));
        println!(
            "{}: history {} days, price {:.3}, held {:.1}, holders {:?}, producers {:?}, produced_by {:?}, consumed_by {}",
            d.name,
            d.history.len(),
            d.price,
            d.total_inventory,
            d.top_holders.iter().map(|a| (a.actor.clone(), a.name.clone(), a.amount)).collect::<Vec<_>>(),
            d.top_producers.iter().map(|a| (a.name.clone(), a.amount)).collect::<Vec<_>>(),
            d.produced_by.iter().map(|l| (l.name.clone(), l.recipe.clone(), l.active_firms, l.active_pops)).collect::<Vec<_>>(),
            d.consumed_by.len(),
        );
        for a in &d.actors {
            println!("  {} buyers {} sellers {} held {:.1} offered {:?} bought {:?} sold {:?} made {:?}", a.kind, a.buyers, a.sellers, a.inventory, a.offered, a.bought, a.sold, a.produced);
        }

        // Switching the inspected good while paused.
        let other = s.top_goods.get(1).expect("second good").good;
        let applied = s.commands_applied;
        sim.send(SimCommand::InspectGood(Some(other)));
        s = wait_for(&mut sim, |s| s.commands_applied > applied && s.good_detail.as_ref().is_some_and(|d| d.good == other));
        assert_eq!(s.inspected_good, Some(other));

        // Stepping on keeps history growing one day at a time.
        sim.send(SimCommand::StepOnce);
        s = wait_for(&mut sim, |s| s.day >= 31);
        let d = s.good_detail.clone().unwrap();
        assert_eq!(d.good, other);
        assert_eq!(d.history.last().unwrap().day, 31);
        assert!(d.history.windows(2).all(|w| w[1].day == w[0].day + 1));

        let applied = s.commands_applied;
        sim.send(SimCommand::InspectGood(None));
        s = wait_for(&mut sim, |s| s.commands_applied > applied && s.good_detail.is_none());
        assert!(s.good_detail.is_none());
    }

    #[test]
    fn detail_reads_completed_state_without_waiting_for_worker() {
        let mut sim = ThreadedSim::new(0, true);
        wait_for(&mut sim, |s| s.commands_applied == 0);
        for _ in 0..3 {
            sim.send(SimCommand::StepOnce);
        }
        let initial = wait_for(&mut sim, |s| s.commands_applied == 3);
        let good = initial.top_goods.first().map(|q| q.good).unwrap_or(initial.auction_goods[0].good);

        // Hold back worker publications, as if the worker were still busy.
        let (_hold_tx, hold_rx) = std::sync::mpsc::channel();
        let original = std::mem::replace(sim.rx.get_mut().unwrap(), hold_rx);
        sim.send(SimCommand::InspectGood(Some(good)));
        let fast = sim.poll().expect("detail is available from the completed state");
        assert_eq!(fast.commands_applied, 3);
        assert!(fast.paused);
        assert_eq!(fast.day, initial.day);
        assert_eq!(fast.inspected_good, Some(good));
        let detail = fast.good_detail.clone().expect("requested detail");
        assert_eq!(detail.good, good);

        // Closing cancels any outstanding fast read.
        sim.send(SimCommand::InspectGood(None));
        assert!(sim.pending_detail.is_none());
        sim.send(SimCommand::InspectGood(Some(good)));
        assert_eq!(sim.poll().unwrap().good_detail, Some(detail.clone()));

        *sim.rx.get_mut().unwrap() = original;
        let command = sim.commands_sent;
        let normal = wait_for(&mut sim, |s| s.commands_applied == command);
        assert_eq!(normal.good_detail, Some(detail));
        assert!(sim.pending_detail.is_none());

        // A request after resetting must not reuse the previous world.
        let (_hold_tx, hold_rx) = std::sync::mpsc::channel();
        let original = std::mem::replace(sim.rx.get_mut().unwrap(), hold_rx);
        sim.send(SimCommand::Reset);
        sim.send(SimCommand::InspectGood(Some(good)));
        assert!(sim.poll().is_none());
        *sim.rx.get_mut().unwrap() = original;
        let command = sim.commands_sent;
        let reset = wait_for(&mut sim, |s| s.commands_applied == command && s.day == 0);
        assert_eq!(reset.good_detail.as_ref().map(|d| d.good), Some(good));
    }

    #[test]
    fn detail_history_is_capped_and_resets_with_the_world() {
        let mut state = crate::scenario::load_example(0).unwrap();
        let mut prev: Option<SimSnapshot> = None;
        for _ in 0..(DETAIL_HISTORY_DAYS + 5) {
            state.advance_turn();
            prev = Some(SimSnapshot::capture(&state, "Market Town", prev.as_ref()));
        }
        let snap = prev.unwrap();
        assert!(snap.detail_history.values().all(|h| h.len() <= DETAIL_HISTORY_DAYS));
        let longest = snap.detail_history.values().map(|h| h.len()).max().unwrap_or(0);
        assert_eq!(longest, DETAIL_HISTORY_DAYS);
        let fresh = SimSnapshot::capture(&state, "Market Town", None);
        assert!(fresh.detail_history.values().all(|h| h.len() == 1));
    }
}

/// # Actor Overview Snapshot
///
/// Aggregate metrics across every actor category, shown in the left detail
/// box as the all-actor-categories overview.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActorOverviewSnapshot {
    pub firms: usize,
    pub firm_wealth: f64,
    pub firm_avg_wealth: f64,
    /// Sum of today's firm profit: sold value less inputs, rot,
    /// depreciation, owner wage, and research.
    pub firm_profit: f64,
    /// Mean over firms of today's profit divided by the firm's wealth
    /// (capital), as a fraction. Firms with no wealth are left out.
    pub firm_avg_roi: f64,
    /// Firms whose smoothed profit a day (`profit_avg`) is positive.
    pub profitable_firms: usize,
    pub pops: usize,
    pub households: f64,
    pub pop_wealth: f64,
    pub pop_avg_wealth: f64,
    /// Household-weighted mean standard of living recorded by pops
    /// (`Pop::recorded_living`: desire tiers satisfied plus bonuses).
    pub pop_sol: f64,
    pub employed: usize,
    pub subsistence: usize,
    pub craft: usize,
    pub independent_pops: usize,
    pub institutions: usize,
    pub institution_wealth: f64,
    /// Believer households counted today across institutions.
    pub institution_followers: f64,
    /// Tithe collected today across institutions.
    pub institution_tithe: f64,
    pub governments: usize,
    pub government_wealth: f64,
    pub government_treasury: f64,
    pub government_revenue: f64,
    pub government_expenses: f64,
    pub government_tax: f64,
    pub government_wages: f64,
    pub government_debt: f64,
}

/// # Capture Actor Overview
///
/// Reads real firm budgets, pop desire satisfaction, institution days,
/// and nation days.
pub fn capture_actor_overview(state: &PlayState, actors: &[ActorNodeSnapshot]) -> ActorOverviewSnapshot {
    let mut o = ActorOverviewSnapshot::default();
    let wealth_of = |key: ActorKey| actors.iter().find(|n| n.key == key).map(|n| n.wealth).unwrap_or(0.0);
    let mut roi_sum = 0.0;
    let mut roi_n = 0usize;
    for f in state.actors.firms.values().filter(|f| !f.dead) {
        o.firms += 1;
        let w = wealth_of(ActorKey::Firm(f.id));
        o.firm_wealth += w;
        let b = &f.budget;
        let profit = b.sold_value - b.input_cost - b.rot_cost - b.depreciation - b.wage - b.research;
        o.firm_profit += profit;
        if w > 1e-9 {
            roi_sum += profit / w;
            roi_n += 1;
        }
        if f.profit_avg.is_some_and(|p| p > 0.0) {
            o.profitable_firms += 1;
        }
    }
    o.firm_avg_wealth = if o.firms > 0 { o.firm_wealth / o.firms as f64 } else { 0.0 };
    o.firm_avg_roi = if roi_n > 0 { roi_sum / roi_n as f64 } else { 0.0 };

    let mut sol_weight = 0.0;
    for p in state.actors.pops.values() {
        o.pops += 1;
        let hh = p.demographics.household.count.max(0.0);
        o.households += hh;
        o.pop_wealth += wealth_of(ActorKey::Pop(p.id));
        // Desire satisfaction is decayed before the day ends, so read the
        // standard of living the pop recorded during sentiments.
        if let Some(sol) = p.recorded_living().filter(|s| s.is_finite()) {
            let w = if hh > 0.0 { hh } else { 1.0 };
            o.pop_sol += sol * w;
            sol_weight += w;
        }
    }
    o.pop_avg_wealth = if o.pops > 0 { o.pop_wealth / o.pops as f64 } else { 0.0 };
    o.pop_sol = if sol_weight > 0.0 { o.pop_sol / sol_weight } else { 0.0 };
    for n in actors.iter().filter(|n| n.kind == ActorSummaryKind::Pop) {
        match n.work_mode {
            WorkMode::Employed => o.employed += 1,
            WorkMode::Subsistence => o.subsistence += 1,
            WorkMode::Craft => o.craft += 1,
            WorkMode::Independent => o.independent_pops += 1,
        }
    }

    for inst in state.actors.institutions.values() {
        o.institutions += 1;
        o.institution_wealth += wealth_of(ActorKey::Institution(inst.id));
        o.institution_followers += inst.last_day.believer_households.max(0.0);
        o.institution_tithe += inst.last_day.tithe;
    }

    let coin = state.market.principal();
    for n in state.actors.nations.values() {
        o.governments += 1;
        o.government_wealth += wealth_of(ActorKey::Government(n.id));
        o.government_treasury += coin.and_then(|c| n.property.get(&c).copied()).unwrap_or(0.0);
        o.government_revenue += n.last_day.income();
        o.government_expenses += n.last_day.expenses();
        o.government_tax += n.last_day.tax_collected;
        o.government_wages += n.last_day.wages_paid;
        o.government_debt += n.debt.max(0.0) + n.foreign_debt.max(0.0);
    }
    o
}

#[cfg(test)]
mod actor_smoothing_tests {
    use super::*;

    #[test]
    fn rolling_wealth_averages_the_last_ten_days_and_overview_reads_real_metrics() {
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        let mut prev: Option<SimSnapshot> = None;
        let mut daily: std::collections::BTreeMap<ActorKey, Vec<f64>> = std::collections::BTreeMap::new();
        for _ in 0..40 {
            state.advance_turn();
            let snap = SimSnapshot::capture(&state, "firm_tester", prev.as_ref());
            for n in &snap.actors {
                daily.entry(n.key).or_default().push(n.wealth);
            }
            for n in &snap.actors {
                let series = &daily[&n.key];
                let start = series.len().saturating_sub(ROLLING_WINDOW_DAYS);
                let window = &series[start..];
                let mean = window.iter().sum::<f64>() / window.len() as f64;
                assert!((n.rolling_wealth - mean).abs() < 1e-6 * (1.0 + mean.abs()), "{:?} rolling {} vs mean {}", n.key, n.rolling_wealth, mean);
                let hist = &snap.actor_history[&n.key];
                assert!(hist.len() <= ROLLING_WINDOW_DAYS);
            }
            prev = Some(snap);
        }
        let snap = prev.unwrap();
        // Smoothing actually differs from spot wealth for some actor.
        assert!(snap.actors.iter().any(|n| (n.rolling_wealth - n.wealth).abs() > 1e-9), "rolling average smooths daily wealth");

        let o = &snap.actor_overview;
        assert_eq!(o.firms, snap.actors.iter().filter(|n| n.kind == ActorSummaryKind::Firm).count());
        assert!(o.firms > 0 && o.pops > 0 && o.governments > 0 && o.institutions > 0);
        assert!(o.firm_avg_roi.is_finite());
        assert!(o.pop_sol.is_finite(), "SoL {}", o.pop_sol);
        assert!(o.pop_sol > 0.0, "pops have a recorded standard of living");
        assert_eq!(o.employed + o.subsistence + o.craft + o.independent_pops, o.pops);
        let followers: f64 = state.actors.institutions.values().map(|i| i.last_day.believer_households).sum();
        assert!((o.institution_followers - followers).abs() < 1e-9);
        let revenue: f64 = state.actors.nations.values().map(|n| n.last_day.income()).sum();
        let expenses: f64 = state.actors.nations.values().map(|n| n.last_day.expenses()).sum();
        assert!((o.government_revenue - revenue).abs() < 1e-9);
        assert!((o.government_expenses - expenses).abs() < 1e-9);
        let profit: f64 = state
            .actors
            .firms
            .values()
            .filter(|f| !f.dead)
            .map(|f| {
                let b = &f.budget;
                b.sold_value - b.input_cost - b.rot_cost - b.depreciation - b.wage - b.research
            })
            .sum();
        assert!((o.firm_profit - profit).abs() < 1e-6);
    }

    #[test]
    fn employer_smoothing_ignores_one_day_flip_flops() {
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        let mut prev: Option<SimSnapshot> = None;
        let mut flips = 0;
        let mut raw_flips = 0;
        for _ in 0..80 {
            state.advance_turn();
            let snap = SimSnapshot::capture(&state, "firm_tester", prev.as_ref());
            if let Some(p) = &prev {
                for n in snap.actors.iter().filter(|n| n.kind == ActorSummaryKind::Pop) {
                    let raw_now = snap.actor_history.get(&n.key).and_then(|h| h.last()).map(|s| s.parent);
                    let raw_prev = p.actor_history.get(&n.key).and_then(|h| h.last()).map(|s| s.parent);
                    if raw_now != raw_prev {
                        raw_flips += 1;
                    }
                    if let Some(old) = p.actors.iter().find(|m| m.key == n.key)
                        && old.parent != n.parent
                    {
                        flips += 1;
                    }
                }
            }
            prev = Some(snap);
        }
        assert!(flips <= raw_flips, "smoothed employer changes {flips} <= raw changes {raw_flips}");
    }
}
