//! Managerial complexity: the managerial work a firm needs to keep its
//! business in hand.
//!
//! A small owner-managed firm runs itself. A firm with several modules, modules
//! that have nothing to do with each other, or very large modules, needs
//! management too. This module scores that load, turns it into a daily need
//! for managerial work (good 115, `managerial_work`), and keeps the firm's
//! overhead books. The daily purchase is in [`super::management_phase`].
//!
//! # Complexity score
//!
//! [`complexity`] scores the firm's active modules, see [`Complexity`]:
//!
//! - **Support lines count 0.** A production line whose process puts out
//!   `managerial_work` or `clerical_work` (matched by the output good, so any
//!   managerial or clerical process fits) is support for the firm's
//!   management. It adds nothing and is left out of the coordination set.
//! - **Per-module scale.** Each other active module has an activity scale:
//!   a production line's planned runs (its target, or what it attempted today
//!   when it has no target, at least 1 for a line that has not run yet); a
//!   domestic merchant's lifetime units bought and sold, spread over its age;
//!   a border merchant's lifetime imports and exports; a bank's deposits plus
//!   loan principal. An active merchant or bank with no trade yet counts
//!   `module_scale_floor` (1). The contribution is concave:
//!   `s_i = scale_i ^ scale_exponent` (0.75), and `base_scale = sum(s_i)`.
//! - **Primary and share-weighted compounding.** The primary module is the one
//!   with the largest `s_i` (ties go to the lowest module index). Every other
//!   module `i` has `share_i = s_i / base_scale` and a weight `w_i` for how it
//!   relates to the modules already included (the primary and the modules
//!   weighed before it, in module order):
//!   - **Vertical** (`w_vertical`, 0.20): a line whose output is a required
//!     input of another included line, or the reverse; a merchant trading a
//!     good the firm makes or spends.
//!   - **Related** (`w_related`, 0.45): two lines in the same industry
//!     (categories, output good categories, or a shared spent input other than
//!     time and labor), or a domestic and a border merchant.
//!   - **Unrelated** (`w_unrelated`, 1.00): otherwise, and always for a bank
//!     beside non-bank modules.
//!
//!   `coord_mult = product over non-primary i of (1 + w_i x share_i)`, and
//!   `raw complexity = base_scale x coord_mult`.
//!
//! A lopsided pair such as 950 + 50 costs much less to coordinate than an even
//! 500 + 500, because the small module is a small share. Splitting one scale
//! over more equal modules raises the score: `1 x 1000 < 2 x 500 < ...`.
//!
//! # Overhead
//!
//! A firm needs `complexity x managerial_work_per_complexity` units of
//! managerial work a day (0.25 each): its gross demand. Its pop owners cover
//! part of it themselves, see **Owner buffer** below, and only the rest is
//! bought on the market. It is bought on the open market with the firm's own coin, see
//! [`super::management_phase::run_management_phase`]. Paper is not demanded
//! here: it is an optional booster of the processes that make managerial and
//! clerical work.
//!
//! Managerial work rots overnight but comes in whole units, so a part-used unit
//! carries over as [`ManagementState::work_credit`], as a bank's clerical
//! credit does.
//!
//! # Fulfillment
//!
//! `fulfillment` is the share of the need met, held to `min_fulfillment`
//! (0.6) at the least and 1.0 at the most, and 1.0 with no overhead.
//! [`crate::game::firm::Firm::produce`] scales every line's planned runs by
//! it, and a firm under `expand_min_fulfillment` (0.85) adds no new line. It
//! is a slowdown, never a shutdown.
//!
//! A world without `managerial_work` has no overhead, so a minimal test world
//! is unaffected.
//!
//! # Exemptions
//!
//! No overhead for the foreign trader, for a firm the state owns (the internal
//! bureaucracy firm and public-provision firms, which the nation already
//! funds), or for a firm that is dead. See [`is_exempt`].

use std::collections::{BTreeMap};
use crate::game::util::{HashMap, HashSet};

use crate::game::pop::Pop;

use crate::game::actor::Actor;
use crate::game::config::{ManagementConfig, SubfirmConfig};
use crate::game::ownership_graph::OwnershipGraph;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::TIME;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::process::{InputType, Process};

use super::EconomicModule;

/// A firm's overhead books.
///
/// Rewritten each day by [`super::management_phase::run_management_phase`].
/// `Default` is a firm with no overhead working at full fulfillment.
#[derive(Debug, Clone, PartialEq)]
pub struct ManagementState {
    /// The complexity score the firm had at the last settlement (own + oversight).
    pub complexity: f64,
    /// Parent oversight complexity from overseen subsidiaries at the last settlement.
    pub oversight_complexity: f64,
    /// Managerial work (units) the firm had to buy on the market at the last
    /// settlement: gross demand less [`Self::owner_buffer`], at least 0.
    pub work_need: f64,
    /// Managerial labor (units of the owners' `time`) the firm's pop owners
    /// gave today, see [`run_owner_management_labor`].
    pub owner_buffer: f64,
    /// Bought managerial work not yet used. Under 1 after a day's use.
    pub work_credit: f64,
    /// Share of its capacity the firm works at, from `min_fulfillment` to 1.
    pub fulfillment: f64,
    /// Coin paid today for managerial work.
    pub paid_today: f64,
    /// Coin paid for managerial work over the firm's life.
    pub spent_total: f64,
    /// Managerial work used over the firm's life.
    pub work_used: f64,
    /// Days the firm met less than its whole need.
    pub short_days: u32,
}

impl Default for ManagementState {
    fn default() -> Self {
        Self {
            complexity: 0.0,
            oversight_complexity: 0.0,
            work_need: 0.0,
            owner_buffer: 0.0,
            work_credit: 0.0,
            fulfillment: 1.0,
            paid_today: 0.0,
            spent_total: 0.0,
            work_used: 0.0,
            short_days: 0,
        }
    }
}

/// The parts of a complexity score, see [`complexity`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Complexity {
    /// `sum(s_i)` over the scored modules.
    pub base_scale: f64,
    /// Product of `1 + w_i x share_i` over the non-primary modules.
    pub coord_mult: f64,
    /// Modules scored (support lines and inactive modules left out).
    pub modules: usize,
    /// `base_scale x coord_mult`. 0 for a firm with nothing to manage.
    pub total: f64,
}

/// How a module relates to the firm's other modules, from closest to loosest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Relation {
    /// Feeds or is fed by another module, or trades what the firm makes or uses.
    Vertical,
    /// Same industry, a shared spent input, or a merchant of the other kind.
    Related,
    /// A distinct domain, or a bank beside non-bank modules.
    Unrelated,
}

/// What kind of module a scored module is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Line,
    Domestic,
    Border,
    Bank,
}

/// One scored module.
struct Scored {
    kind: Kind,
    process: Option<usize>,
    s: f64,
}

/// # Is Exempt
///
/// Whether `firm` owes no management overhead whatever its modules.
///
/// The foreign trader, a dead firm, and a firm a nation holds a share of
/// (the bureaucracy firm and public-provision firms, whose losses the
/// treasury covers and whose clerks the nation already buys) are exempt.
pub fn is_exempt(firm: &Firm, market: &Market) -> bool {
    firm.is_dead()
        || firm.is_foreign_trader()
        || market.ownership.iter().any(|right| {
            right.subject == OwnershipSubject::Firm(firm.id) && matches!(right.holder, Actor::Nation(_))
        })
}

/// The id of the good named `name`, if the world defines it.
fn good_named(factuals: &Factuals, name: &str) -> Option<usize> {
    factuals.goods.iter().filter(|(_, g)| g.name == name).map(|(id, _)| *id).min()
}

/// # Managerial Work Good
///
/// The id of `managerial_work`, [`None`] where the world does not define it.
pub fn managerial_work_good(factuals: &Factuals) -> Option<usize> {
    good_named(factuals, "managerial_work")
}

/// Whether `process` is a support process: it puts out `managerial_work` or
/// `clerical_work`, matched by output good.
pub fn is_support_process(process: &Process, factuals: &Factuals) -> bool {
    let support: Vec<usize> =
        ["managerial_work", "clerical_work"].iter().filter_map(|name| good_named(factuals, name)).collect();
    process.outputs.iter().any(|output| support.contains(&output.good))
}

/// Goods a process spends: required destroyed or consumed inputs, not time.
fn spent(process: &Process) -> HashSet<usize> {
    process
        .inputs
        .iter()
        .filter(|input| {
            input.good != TIME
                && !input.is_optional()
                && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
        })
        .map(|input| input.good)
        .collect()
}

/// Goods a process takes as required inputs, not time.
fn required(process: &Process) -> HashSet<usize> {
    process.inputs.iter().filter(|input| input.good != TIME && !input.is_optional()).map(|input| input.good).collect()
}

fn outputs(process: &Process) -> HashSet<usize> {
    process.outputs.iter().map(|output| output.good).filter(|&good| good != TIME).collect()
}

fn is_labor_good(factuals: &Factuals, good: usize) -> bool {
    factuals.get_good(good).is_some_and(|g| g.name == "labor" || g.name.ends_with("_labor"))
}

/// How two production lines relate.
fn line_relation_pair(a: &Process, b: &Process, factuals: &Factuals) -> Relation {
    let (oa, ob) = (outputs(a), outputs(b));
    if !oa.is_disjoint(&required(b)) || !ob.is_disjoint(&required(a)) {
        return Relation::Vertical;
    }
    let shared_category = a.categories.iter().any(|c| b.categories.contains(c));
    let shared_output_category = oa.iter().any(|good| {
        let cats = factuals.get_good(*good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
        ob.iter().any(|other| {
            let other_cats = factuals.get_good(*other).map(|g| g.categories.as_slice()).unwrap_or(&[]);
            cats.iter().any(|c| other_cats.contains(c))
        })
    });
    let shared_input = spent(a).intersection(&spent(b)).any(|&good| !is_labor_good(factuals, good));
    if shared_category || shared_output_category || shared_input {
        Relation::Related
    } else {
        Relation::Unrelated
    }
}

/// Goods the firm's production lines make, and goods they spend.
fn firm_goods(firm: &Firm, factuals: &Factuals, extra: Option<&Process>) -> (HashSet<usize>, HashSet<usize>) {
    let mut made = HashSet::default();
    let mut used = HashSet::default();
    let processes = firm.production_lines().filter_map(|line| factuals.get_process(line.process)).chain(extra);
    for process in processes {
        made.extend(outputs(process));
        used.extend(spent(process));
    }
    (made, used)
}

/// Goods a domestic merchant deals in: what it holds and what it has priced.
fn merchant_goods(module: &super::DomesticMerchant) -> HashSet<usize> {
    module.lots.keys().chain(module.references.keys()).copied().collect()
}

/// How scored module `a` relates to scored module `b`.
fn relation(a: &Scored, b: &Scored, firm: &Firm, factuals: &Factuals, extra: Option<&Process>) -> Relation {
    let process_of = |s: &Scored| -> Option<&Process> {
        match s.process {
            Some(usize::MAX) => extra,
            Some(id) => factuals.get_process(id),
            None => None,
        }
    };
    match (a.kind, b.kind) {
        (Kind::Bank, Kind::Bank) => Relation::Related,
        (Kind::Bank, _) | (_, Kind::Bank) => Relation::Unrelated,
        (Kind::Line, Kind::Line) => match (process_of(a), process_of(b)) {
            (Some(pa), Some(pb)) => line_relation_pair(pa, pb, factuals),
            _ => Relation::Unrelated,
        },
        (Kind::Domestic, Kind::Border) | (Kind::Border, Kind::Domestic) => Relation::Related,
        (Kind::Domestic, Kind::Domestic) | (Kind::Border, Kind::Border) => Relation::Related,
        (merchant, Kind::Line) | (Kind::Line, merchant) => {
            let (made, used) = firm_goods(firm, factuals, extra);
            if merchant == Kind::Border {
                // A border merchant keeps no record of the goods it trades, so it
                // is vertical to the firm's production when the firm makes or
                // spends anything, and related otherwise.
                return if made.is_empty() && used.is_empty() { Relation::Related } else { Relation::Vertical };
            }
            // The domestic merchants' goods: what they hold and have priced.
            let traded: HashSet<usize> = firm
                .econ_modules
                .iter()
                .filter_map(|m| match m {
                    EconomicModule::DomesticMerchant(d) => Some(merchant_goods(d)),
                    _ => None,
                })
                .flatten()
                .collect();
            if traded.is_empty() || !traded.is_disjoint(&made) || !traded.is_disjoint(&used) {
                Relation::Vertical
            } else {
                Relation::Related
            }
        }
    }
}

/// # Complexity
///
/// The managerial complexity of `firm`, see the module docs.
///
/// `extra` adds one more production line, a process and its planned runs,
/// to see what taking it on would do. The foreign trader scores 0, and a firm
/// with no module to score is 0.
pub fn complexity(firm: &Firm, factuals: &Factuals, extra: Option<(&Process, f64)>) -> Complexity {
    if firm.is_foreign_trader() {
        return Complexity::default();
    }
    let cfg = &factuals.config.firm.management;
    let exponent = cfg.scale_exponent.clamp(1e-6, 1.0);
    let firm_days = firm.age.max(1) as f64;
    let mut scored: Vec<Scored> = Vec::new();
    let push = |scored: &mut Vec<Scored>, kind: Kind, process: Option<usize>, scale: f64| {
        let scale = if scale.is_finite() { scale.max(0.0) } else { 0.0 };
        scored.push(Scored { kind, process, s: scale.max(0.0).powf(exponent) });
    };
    for module in &firm.econ_modules {
        if !module.is_active() {
            continue;
        }
        match module {
            EconomicModule::Production(line) => {
                let Some(process) = factuals.get_process(line.process) else { continue };
                if is_support_process(process, factuals) {
                    continue;
                }
                let scale = match line.target {
                    Some(target) => target.max(0.0),
                    None if line.attempted > 0.0 => line.attempted,
                    None => 1.0,
                };
                push(&mut scored, Kind::Line, Some(line.process), scale);
            }
            EconomicModule::DomesticMerchant(m) => {
                let days = m.age_days.max(1) as f64;
                let per_day = (m.bought_units + m.sold_units).max(0.0) / days;
                push(&mut scored, Kind::Domestic, None, per_day.max(cfg.module_scale_floor));
            }
            EconomicModule::BorderMerchant(m) => {
                // Lifetime units over the firm's age: an average day's trade.
                let per_day = (m.imported + m.exported).max(0.0) / firm_days;
                push(&mut scored, Kind::Border, None, per_day.max(cfg.module_scale_floor));
            }
            EconomicModule::Bank(b) => {
                // Accounts count as the bank's own overhead counts them:
                // depositors plus loans.
                let accounts = (b.deposits.len() + b.loans.len()) as f64;
                let book = (b.total_deposits() + b.total_loans()).max(0.0);
                let scale = cfg.bank_scale_per_account * accounts + cfg.bank_scale_per_coin * book;
                push(&mut scored, Kind::Bank, None, scale.max(cfg.module_scale_floor));
            }
            EconomicModule::CheckingBank(cb) => {
                let accounts = (cb.deposits.len() + cb.loans.len()) as f64;
                let book = (cb.total_deposits() + cb.total_loans()).max(0.0);
                let scale = cfg.bank_scale_per_account * accounts + cfg.bank_scale_per_coin * book;
                push(&mut scored, Kind::Bank, None, scale.max(cfg.module_scale_floor));
            }
            EconomicModule::ShareRegistry(_) => {
                // The Share Registry buys its own clerical upkeep directly.
            }
        }
    }
    if let Some((process, runs)) = extra {
        if !is_support_process(process, factuals) {
            push(&mut scored, Kind::Line, Some(usize::MAX), runs);
        }
    }
    // A module with no scale at all (a line paused at 0) is not managed.
    scored.retain(|s| s.s > 0.0);
    if scored.is_empty() {
        return Complexity::default();
    }
    let base_scale: f64 = scored.iter().map(|s| s.s).sum();
    // Primary: the largest s_i, ties to the lowest index.
    let mut primary = 0;
    for (at, s) in scored.iter().enumerate() {
        if s.s > scored[primary].s {
            primary = at;
        }
    }
    let mut included: Vec<usize> = vec![primary];
    let mut coord_mult = 1.0;
    let extra_process = extra.map(|(p, _)| p);
    for at in 0..scored.len() {
        if at == primary {
            continue;
        }
        let mut best = Relation::Unrelated;
        for &other in &included {
            let r = relation(&scored[at], &scored[other], firm, factuals, extra_process);
            best = best.min(r);
        }
        let w = match best {
            Relation::Vertical => cfg.w_vertical,
            Relation::Related => cfg.w_related,
            Relation::Unrelated => cfg.w_unrelated,
        };
        let share = if base_scale > 0.0 { scored[at].s / base_scale } else { 0.0 };
        coord_mult *= 1.0 + w.max(0.0) * share;
        included.push(at);
    }
    Complexity { base_scale, coord_mult, modules: scored.len(), total: base_scale * coord_mult }
}

/// # Oversight Complexity
///
/// Parent oversight complexity from subsidiaries held at or above
/// `cfg.oversight_min_stake`:
///
/// `base_cost + sum_children(per_child + scale_k * child_own_complexity * effective_control^exp)`
///
/// Returns `0.0` when the firm has no overseen subsidiaries (keeping tiny
/// passive portfolio stakes below `oversight_min_stake` free of `base_cost`).
/// Uses each child's **own** complexity (excluding the child's own oversight)
/// so there is no double-counting or recursion on ownership cycles.
pub fn oversight_complexity(
    parent_id: usize,
    graph: &OwnershipGraph,
    own_complexities: &HashMap<usize, f64>,
    cfg: &SubfirmConfig,
) -> f64 {
    let mut overseen = 0usize;
    let mut per_child_sum = 0.0;
    for (child_id, stake, ctrl) in graph.children_of(parent_id) {
        if graph.group_firms.contains(&child_id) || stake + 1e-12 < cfg.oversight_min_stake {
            continue;
        }
        overseen += 1;
        let child_own = own_complexities.get(&child_id).copied().unwrap_or(0.0).max(0.0);
        let ctrl_term = if ctrl > 0.0 {
            ctrl.powf(cfg.oversight_control_exp.max(0.0))
        } else {
            0.0
        };
        per_child_sum += cfg.oversight_per_child + cfg.oversight_scale_k * child_own * ctrl_term;
    }
    if overseen == 0 {
        0.0
    } else {
        (cfg.oversight_base_cost + per_child_sum).max(0.0)
    }
}

/// # Overhead Need
///
/// The gross managerial work (units) a day that a firm of `complexity`
/// needs: `complexity x managerial_work_per_complexity`, before its owners'
/// buffer.
pub fn overhead_need(cfg: &ManagementConfig, complexity: f64) -> f64 {
    complexity.max(0.0) * cfg.managerial_work_per_complexity
}

/// # Net Demand
///
/// The managerial work a firm of `complexity` must buy on the market:
/// `(gross demand - owner_buffer).max(0)`.
pub fn net_demand(cfg: &ManagementConfig, complexity: f64, owner_buffer: f64) -> f64 {
    (overhead_need(cfg, complexity) - owner_buffer.max(0.0)).max(0.0)
}

/// # Owner Firms
///
/// The live firms each pop owns, by pop id, in firm order.
///
/// A pop owns a firm when it holds units of the firm's share good, or, when
/// no pop or firm holds any of those units, when it has an ownership row for
/// the firm (the same rule as [`crate::game::share::holders`]). Dead firms and
/// firms that are exempt from management, see [`is_exempt`], are left out.
pub fn owner_firms(market: &Market, firms: &[Firm], pops: &[Pop]) -> BTreeMap<usize, Vec<usize>> {
    let live: Vec<&Firm> = firms.iter().filter(|firm| !is_exempt(firm, market)).collect();
    let mut owned: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for firm in &live {
        let share = crate::game::good::SHARE_BASE + firm.id;
        let mut pop_holders: Vec<usize> =
            pops.iter().filter(|pop| pop.holding(share) > 1e-9).map(|pop| pop.id).collect();
        let any_units = !pop_holders.is_empty()
            || firms.iter().any(|other| other.id != firm.id && !other.is_dead() && other.holding(share) > 1e-9);
        if !any_units {
            pop_holders = market.owners_of(OwnershipSubject::Firm(firm.id));
        }
        pop_holders.sort_unstable();
        pop_holders.dedup();
        for pop in pop_holders {
            owned.entry(pop).or_default().push(firm.id);
        }
    }
    owned
}

/// # Run Owner Management Labor
///
/// Pop owners spend their own `time` (good 0) managing the live firms they
/// own. It is labor like any other: it competes with the pop's regular work
/// for the same daily `time`, and there is no cap on how much of it a pop
/// gives. No coin moves, and nothing is conjured. One unit of the owner's
/// `time` covers one unit of `managerial_work`, as in process 133
/// `make managerial_work`.
///
/// Runs once a day at the start of [`Market::market_day`], after pops have
/// their morning `time` and before the market trades any of it or pops run
/// their jobs. A unit test that calls [`super::run_management_phase`] directly
/// calls this first if it wants owner labor.
///
/// # Leisure
///
/// Managing competes with leisure as well as with other work. An owner keeps
/// back the share of its time that leisure out-pays, the same rule as
/// `Pop::hold_back_leisure`: with `p` the market price of
/// `managerial_work` and `leisure` the pop's `records.leisure_rate`, it
/// offers `p / (p + leisure)` of its time. A pop with no leisure rate offers
/// all of it, and a price of 0 or less offers none. Only the time actually
/// given is taken from the pop. A world without `managerial_work` has no
/// owner labor.
///
/// # Allocation
///
/// Each pop that owns at least one live firm can give up to that leisure
/// share of the `time` it holds. Owners are served in pop id order. For one owner, the time is
/// spread over the firms it owns by water-filling, in rounds:
///
/// 1. Each owned firm has room for its gross need
///    (`complexity x managerial_work_per_complexity`) less what its other
///    owners already gave. That is the only cap on a firm's
///    [`ManagementState::owner_buffer`]; several co-owners together can cover
///    the whole gross need.
/// 2. The owner's remaining time is split evenly over the owned firms that
///    still have room. Each gets that share, or its room if that is less.
/// 3. What a firm could not take stays with the owner and is split again over
///    the firms still open, until the time runs out or every owned firm is
///    full.
///
/// So a tiny firm never holds back time its owner's bigger firm could use,
/// and no time is spent past what the firms need. The rest stays on the pop
/// for its own work.
///
/// Each firm's [`ManagementState::owner_buffer`] is set to the time its owners
/// gave today (0 when reset here), which [`super::run_management_phase`] nets
/// off the gross demand. A pop with no time, and a firm owned only by other
/// firms, give 0.
pub fn run_owner_management_labor(market: &Market, factuals: &Factuals, pops: &mut [Pop], firms: &mut [Firm]) {
    let cfg = &factuals.config.firm.management;
    for firm in firms.iter_mut() {
        firm.management.owner_buffer = 0.0;
    }
    let Some(work_good) = managerial_work_good(factuals) else { return };
    let price = market.price(work_good).max(0.0);
    let owned = owner_firms(market, firms, pops);
    // Own complexity of each live non-exempt firm, by id (excludes oversight).
    let mut own_complexities: HashMap<usize, f64> = HashMap::default();
    for firm in firms.iter().filter(|firm| !is_exempt(firm, market)) {
        own_complexities.insert(firm.id, complexity(firm, factuals, None).total);
    }
    let sub_cfg = &factuals.config.firm.subfirm;
    // Gross need of each firm, by id (own + parent oversight).
    let mut need: HashMap<usize, f64> = HashMap::default();
    for (&fid, &own) in &own_complexities {
        let ov = oversight_complexity(fid, &market.ownership_graph, &own_complexities, sub_cfg);
        need.insert(fid, overhead_need(cfg, own + ov));
    }
    // Where each firm sits, by id.
    let at_of: HashMap<usize, usize> = firms.iter().enumerate().map(|(at, firm)| (firm.id, at)).collect();
    let mut pop_ids: Vec<usize> = owned.keys().copied().collect();
    pop_ids.sort_unstable();
    for pop_id in pop_ids {
        let Some(pop_at) = pops.iter().position(|pop| pop.id == pop_id) else { continue };
        let leisure = pops[pop_at].records.leisure_rate.max(0.0);
        let leisure_share = if leisure <= 0.0 {
            1.0
        } else if price <= 0.0 {
            0.0
        } else {
            price / (price + leisure)
        };
        let mut left = pops[pop_at].property.get(&TIME).map_or(0.0, |row| row.quantity).max(0.0) * leisure_share;
        if left <= 0.0 {
            continue;
        }
        // Owned firms that still have room, and that room.
        let mut open: Vec<(usize, f64)> = owned[&pop_id]
            .iter()
            .filter_map(|id| at_of.get(id).map(|&at| (at, id)))
            .map(|(at, id)| (at, (need.get(id).copied().unwrap_or(0.0) - firms[at].management.owner_buffer).max(0.0)))
            .filter(|&(_, room)| room > 1e-12)
            .collect();
        let mut given_total = 0.0;
        while left > 1e-12 && !open.is_empty() {
            let share = left / open.len() as f64;
            let mut next = Vec::with_capacity(open.len());
            for (at, room) in open {
                let give = share.min(room);
                firms[at].management.owner_buffer += give;
                given_total += give;
                left -= give;
                if room - give > 1e-12 {
                    next.push((at, room - give));
                }
            }
            open = next;
        }
        if given_total > 0.0 {
            if let Some(row) = pops[pop_at].property.get_mut(&TIME) {
                let take = given_total.min(row.quantity);
                row.spend_aged_first(take);
                row.quantity -= take;
            }
        }
    }
}

/// # Daily Cost
///
/// Coin a day, at `market` prices, of the managerial work a firm of
/// `complexity` must buy, net of `owner_buffer`. 0 where the world does not
/// define the good.
pub fn daily_cost(factuals: &Factuals, market: &Market, complexity: f64, owner_buffer: f64) -> f64 {
    let need = net_demand(&factuals.config.firm.management, complexity, owner_buffer);
    managerial_work_good(factuals).map_or(0.0, |good| need * market.price(good).max(0.0))
}

/// # Marginal Cost
///
/// What adding `process` as a line at `runs` planned runs would add to the
/// firm's daily overhead, in coin at `market` prices, net of the owner buffer
/// the firm last settled with ([`ManagementState::owner_buffer`]). An
/// unrelated line raises the score more than a related one, so it costs more.
/// 0 for an exempt firm.
pub fn marginal_cost(firm: &Firm, process: &Process, runs: f64, factuals: &Factuals, market: &Market) -> f64 {
    if is_exempt(firm, market) {
        return 0.0;
    }
    let buffer = firm.management.owner_buffer;
    let before = complexity(firm, factuals, None).total;
    let after = complexity(firm, factuals, Some((process, runs))).total;
    (daily_cost(factuals, market, after, buffer) - daily_cost(factuals, market, before, buffer)).max(0.0)
}
