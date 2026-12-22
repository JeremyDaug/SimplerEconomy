//! Managerial complexity: the clerical work and paper a firm needs to keep
//! its business in hand.
//!
//! A small owner-managed firm runs itself. A firm with several lines, or lines
//! that have nothing to do with each other, or a very large line, needs
//! clerks and paper too. This module scores that load, turns it into a daily
//! need for clerical work (good 110) and paper (good 113), and keeps the
//! firm's overhead books. The daily purchase is in [`super::management_phase`].
//!
//! # Complexity score
//!
//! [`complexity`] is `units ^ breadth_exponent + scale_weight x sqrt(total
//! planned runs)`, where `units` adds up the firm's modules:
//!
//! - Each production line, domestic merchant and (local) border merchant weighs
//!   `module_weight` (1.0).
//! - A production line that ties to none of the firm's other lines (see
//!   [`crate::playstate::line_relation`]: it neither feeds nor is fed by them,
//!   and shares no input, tag or output category) adds `unrelated_weight`
//!   (0.5). A firm with one line has none to be unrelated to.
//! - A [`super::Bank`] adds nothing: it buys and is throttled by its own
//!   overhead, see [`super::Bank::overhead_need`], so a bank is never charged
//!   twice. A firm that runs a bank beside other modules is scored on its
//!   other modules only.
//!
//! The exponent (1.3) makes each extra module cost more than the last, so
//! breadth is super-linear. One small line scores about 1.0, two related
//! lines about 2.5, and five related lines about 8.1.
//!
//! # Overhead
//!
//! Complexity at or under `free_threshold` (1.5) is free:
//! the owner does the work. Above it, `excess = complexity - free_threshold`
//! needs `clerical = clerical_per_excess x excess` units of clerical work a day
//! (0.25 each) and `paper = paper_per_clerical x clerical` (0.25 x clerical).
//! Those are bought on the open market with the firm's own coin, see
//! [`super::management_phase::run_management_phase`].
//!
//! Clerical work rots overnight but comes in whole units, so a part-used unit
//! carries over as [`ManagementState::clerical_credit`], and paper the same way
//! in [`ManagementState::paper_credit`], as a bank's does.
//!
//! # Fulfillment
//!
//! `fulfillment = 0.7 x clerical met + 0.3 x paper met`, held to
//! `min_fulfillment` (0.6) at the least and 1.0 at the most. It is 1.0 with no
//! overhead. [`crate::game::firm::Firm::produce`] scales every line's planned
//! runs by it, and a firm under `expand_min_fulfillment` (0.85) adds no new
//! line. It is a slowdown, never a shutdown.
//!
//! A world without `clerical_work` or `paper` has no overhead in that good, as
//! with a bank, so a minimal test world is unaffected.
//!
//! # Exemptions
//!
//! No overhead for the foreign trader, for a firm the state owns (the internal
//! bureaucracy firm and public-provision firms, which the nation already
//! funds), or for a firm that is dead. See [`is_exempt`].

use crate::game::actor::Actor;
use crate::game::config::ManagementConfig;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::process::Process;
use crate::playstate::line_relation;

use super::bank::overhead_goods;
use super::EconomicModule;

/// A firm's overhead books.
///
/// Rewritten each day by [`super::management_phase::run_management_phase`].
/// `Default` is a firm with no overhead working at full fulfillment.
#[derive(Debug, Clone, PartialEq)]
pub struct ManagementState {
    /// The complexity score the firm had at the last settlement.
    pub complexity: f64,
    /// Clerical work (units) the firm needed at the last settlement.
    pub clerical_need: f64,
    /// Paper (units) the firm needed at the last settlement.
    pub paper_need: f64,
    /// Bought clerical work not yet used. Under 1 after a day's use.
    pub clerical_credit: f64,
    /// Bought paper not yet used.
    pub paper_credit: f64,
    /// Share of its capacity the firm works at, from `min_fulfillment` to 1.
    pub fulfillment: f64,
    /// Coin paid today for overhead goods.
    pub paid_today: f64,
    /// Coin paid for overhead goods over the firm's life.
    pub spent_total: f64,
    /// Clerical work used over the firm's life.
    pub clerical_used: f64,
    /// Paper used over the firm's life.
    pub paper_used: f64,
    /// Days the firm met less than its whole need.
    pub short_days: u32,
}

impl Default for ManagementState {
    fn default() -> Self {
        Self {
            complexity: 0.0,
            clerical_need: 0.0,
            paper_need: 0.0,
            clerical_credit: 0.0,
            paper_credit: 0.0,
            fulfillment: 1.0,
            paid_today: 0.0,
            spent_total: 0.0,
            clerical_used: 0.0,
            paper_used: 0.0,
            short_days: 0,
        }
    }
}

/// The parts of a complexity score, see [`complexity`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Complexity {
    /// Summed module weights, before the exponent.
    pub units: f64,
    /// Production lines with no tie to the firm's other lines.
    pub unrelated: usize,
    /// `units ^ breadth_exponent`.
    pub breadth: f64,
    /// `scale_weight x sqrt(total planned runs)`.
    pub scale: f64,
    /// `breadth + scale`. 0 for a firm with nothing to manage.
    pub total: f64,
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

/// # Complexity
///
/// The managerial complexity of `firm`, see the module docs.
///
/// `extra` adds one more production line, a process and its planned runs,
/// to see what taking it on would do. Only the firm's non-bank modules are
/// scored, and the foreign trader scores 0. A firm with no module to score
/// is 0.
pub fn complexity(firm: &Firm, factuals: &Factuals, extra: Option<(&Process, f64)>) -> Complexity {
    if firm.is_foreign_trader() {
        return Complexity::default();
    }
    let cfg = &factuals.config.firm.management;
    let mut lines: Vec<(&Process, f64)> = firm
        .production_lines()
        .filter_map(|line| {
            factuals.get_process(line.process).map(|process| (process, line.target.unwrap_or(line.attempted).max(0.0)))
        })
        .collect();
    if let Some((process, runs)) = extra {
        lines.push((process, runs.max(0.0)));
    }
    let merchants = firm
        .econ_modules
        .iter()
        .filter(|module| matches!(module, EconomicModule::DomesticMerchant(_) | EconomicModule::BorderMerchant(_)))
        .count();
    let mut units = (lines.len() + merchants) as f64 * cfg.module_weight;
    let mut unrelated = 0;
    if lines.len() >= 2 {
        for (at, (process, _)) in lines.iter().enumerate() {
            let others: Vec<&Process> =
                lines.iter().enumerate().filter(|(k, _)| *k != at).map(|(_, (other, _))| *other).collect();
            if line_relation(process, &others, factuals).is_none() {
                unrelated += 1;
            }
        }
        units += unrelated as f64 * cfg.unrelated_weight;
    }
    if units <= 0.0 {
        return Complexity::default();
    }
    let runs: f64 = lines.iter().map(|(_, runs)| runs).sum();
    let breadth = units.powf(cfg.breadth_exponent.max(1.0));
    let scale = cfg.scale_weight * runs.sqrt();
    Complexity { units, unrelated, breadth, scale, total: breadth + scale }
}

/// # Overhead Need
///
/// The `(clerical_work, paper)` units a day that a firm of `complexity`
/// needs: `clerical_per_excess` per point over `free_threshold`, and
/// `paper_per_clerical` paper per clerical unit. `(0, 0)` at or under the
/// threshold.
pub fn overhead_need(cfg: &ManagementConfig, complexity: f64) -> (f64, f64) {
    let excess = (complexity - cfg.free_threshold).max(0.0);
    let clerical = excess * cfg.clerical_per_excess;
    (clerical, clerical * cfg.paper_per_clerical)
}

/// # Daily Cost
///
/// Coin a day, at `market` prices, of the clerical work and paper a firm of
/// `complexity` needs. A good the world does not define costs nothing.
pub fn daily_cost(factuals: &Factuals, market: &Market, complexity: f64) -> f64 {
    let (clerical, paper) = overhead_need(&factuals.config.firm.management, complexity);
    let (clerical_good, paper_good) = overhead_goods(factuals);
    clerical_good.map_or(0.0, |good| clerical * market.price(good).max(0.0))
        + paper_good.map_or(0.0, |good| paper * market.price(good).max(0.0))
}

/// # Marginal Cost
///
/// What adding `process` as a line at `runs` planned runs would add to the
/// firm's daily overhead, in coin at `market` prices: `delta clerical x
/// clerical price + delta paper x paper price`. An unrelated line raises the
/// score more than a related one, so it costs more. 0 for an exempt firm.
pub fn marginal_cost(firm: &Firm, process: &Process, runs: f64, factuals: &Factuals, market: &Market) -> f64 {
    if is_exempt(firm, market) {
        return 0.0;
    }
    let before = complexity(firm, factuals, None).total;
    let after = complexity(firm, factuals, Some((process, runs))).total;
    (daily_cost(factuals, market, after) - daily_cost(factuals, market, before)).max(0.0)
}
