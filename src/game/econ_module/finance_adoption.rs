//! Shared weighted-chance adoption, dropping, and founding terms for finance modules.

use crate::game::config::FinanceConfig;
use crate::game::econ_module::{Bank, EconomicModule};
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::factuals::Factuals;

/// Decision kind mixed into the adoption roll.
pub const FINANCE_DECISION_ADOPT: u64 = 1;
/// Decision kind mixed into the drop roll.
pub const FINANCE_DECISION_DROP: u64 = 2;
/// Decision kind mixed into the candidate pick.
pub const FINANCE_DECISION_PICK: u64 = 3;

/// Normalized adoption factors, each in 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdoptionFactors {
    pub demand: f64,
    pub profit: f64,
    pub personality: f64,
    pub fit: f64,
}

/// # Clamp Unit
///
/// Clamps a factor to 0..=1. A non-finite value becomes 0.
fn unit(value: f64) -> f64 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}

/// # Adoption Score
///
/// Weighted sum of demand, profit, personality, and fit, using the
/// [finance] weights. Returns the score.
pub fn adoption_score(factors: AdoptionFactors, cfg: &FinanceConfig) -> f64 {
    cfg.adoption_demand_weight * unit(factors.demand)
        + cfg.adoption_profit_weight * unit(factors.profit)
        + cfg.adoption_personality_weight * unit(factors.personality)
        + cfg.adoption_fit_weight * unit(factors.fit)
}

/// # Adoption Chance
///
/// Chance an AI firm adds one finance module: the base chance times the sum
/// of candidate scores, times the module decay raised to the number of
/// finance modules already held, capped at the maximum chance.
/// Returns 0 when there is no candidate.
pub fn adoption_chance(scores: &[f64], held: usize, cfg: &FinanceConfig) -> f64 {
    if scores.is_empty() {
        return 0.0;
    }
    let sum: f64 = scores.iter().map(|s| s.max(0.0)).sum();
    let decay = cfg.adoption_module_decay.clamp(0.0, 1.0).powi(held as i32);
    (cfg.adoption_base_chance * sum * decay).clamp(0.0, cfg.adoption_max_chance.max(0.0))
}

/// # Drop Chance
///
/// Chance an AI firm winds down a finance module: the drop base chance times
/// upkeep burden plus idle factor, capped at the drop maximum.
pub fn drop_chance(upkeep_burden: f64, idle_factor: f64, cfg: &FinanceConfig) -> f64 {
    let burden = unit(upkeep_burden) + unit(idle_factor);
    (cfg.drop_base_chance * burden).clamp(0.0, cfg.drop_max_chance.max(0.0))
}

/// # Pick Candidate
///
/// Picks one candidate in proportion to its score. [roll] is in 0..1.
/// Ties and zero scores fall through to the last positive candidate, or
/// the first candidate when every score is 0. Returns the index.
pub fn pick_candidate(scores: &[f64], roll: f64) -> Option<usize> {
    if scores.is_empty() {
        return None;
    }
    let sum: f64 = scores.iter().map(|s| s.max(0.0)).sum();
    if sum <= 0.0 {
        return Some(0);
    }
    let mut cursor = unit(roll) * sum;
    for (i, score) in scores.iter().enumerate() {
        cursor -= score.max(0.0);
        if cursor <= 0.0 {
            return Some(i);
        }
    }
    Some(scores.len() - 1)
}

/// # Decision Roll
///
/// Deterministic roll in 0..1 from the market seed, turn, firm id, and
/// decision kind. Does not draw from the shared auction RNG.
pub fn decision_roll(seed: u64, turn: u64, firm: usize, kind: u64) -> f64 {
    let mut x = seed
        ^ turn.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (firm as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
        ^ kind.wrapping_mul(0x94D0_49BB_1331_11EB);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / ((1u64 << 53) as f64)
}

/// # Finance Module Count
///
/// Number of finance modules on [firm]. Today that is its savings bank.
pub fn finance_module_count(firm: &Firm) -> usize {
    usize::from(firm.bank().is_some())
}

/// # Related Fit
///
/// Fit of a firm for a finance module: 1 if it already runs a bank or a
/// merchant, otherwise 0.
pub fn related_fit(firm: &Firm) -> f64 {
    if firm.bank().is_some() || firm.is_domestic_merchant() || firm.is_border_merchant() {
        1.0
    } else {
        0.0
    }
}

/// # Startup Capital
///
/// Startup capital for a new finance firm: configured days of expected
/// labor plus the module's initial risk reserve. Both inputs are coin.
pub fn finance_startup_capital(daily_labor_coin: f64, risk_reserve: f64, cfg: &FinanceConfig) -> f64 {
    let labor = if daily_labor_coin.is_finite() { daily_labor_coin.max(0.0) } else { 0.0 };
    let reserve = if risk_reserve.is_finite() { risk_reserve.max(0.0) } else { 0.0 };
    cfg.startup_labor_days.max(0.0) * labor + reserve
}

/// # Can Pay Setup
///
/// Whether [firm] can pay setup clerical work plus the configured days of
/// upkeep. A world without clerical work places no labor requirement, and
/// the coin check still uses the days of upkeep at the clerical price when
/// that good exists.
fn can_pay_setup(firm: &Firm, market: &Market, factuals: &Factuals) -> bool {
    let Some(coin) = market.principal() else { return false };
    let cfg = &factuals.config.finance;
    let price = super::bank::clerical_good(factuals).map(|g| market.price(g).max(0.0)).unwrap_or(0.0);
    let daily = Bank::overhead_for(0.0, 0.0) * price;
    let setup = if super::bank::clerical_good(factuals).is_some() { cfg.setup_clerical.max(0.0) * price } else { 0.0 };
    let need = setup + cfg.startup_labor_days.max(0.0) * daily;
    firm.holding(coin) + 1e-9 >= need
}

/// # Savings Bank Factors
///
/// Demand, profit, personality, and fit for adding a savings bank.
fn savings_factors(firm: &Firm, market: &Market, factuals: &Factuals, firms: &[Firm]) -> AdoptionFactors {
    let coin = market.principal();
    let mut spare = 0.0;
    let mut capacity = 0.0;
    if let Some(coin) = coin {
        for other in firms {
            if other.is_dead() {
                continue;
            }
            if let Some(bank) = other.bank() {
                capacity += bank.deposit_room(other.holding(coin), 0.0).max(0.0);
            } else {
                spare += other.holding(coin).max(0.0);
            }
        }
    }
    let demand = if spare + capacity > 0.0 { spare / (spare + capacity) } else { 0.0 };
    let price = super::bank::clerical_good(factuals).map(|g| market.price(g).max(0.0)).unwrap_or(0.0);
    let cost = Bank::overhead_for(0.0, 0.0) * price;
    let spread = (crate::game::econ_module::BANK_INITIAL_LOAN_RATE - crate::game::econ_module::BANK_INITIAL_DEPOSIT_RATE).max(0.0);
    let income = spare * spread;
    let profit = if income > 0.0 { (1.0 - cost / income).max(0.0) } else { 0.0 };
    let personality = ((firm.personality.cooperation + 1.0) / 2.0).clamp(0.0, 1.0);
    AdoptionFactors { demand, profit, personality, fit: related_fit(firm) }
}

/// # Run Finance Adoption
///
/// Every configured number of days, staggered by firm id, lets eligible AI
/// firms add or wind down a finance module. The only finance module that
/// exists yet is the savings bank. Controlled firms are skipped.
///
/// Returns how many modules were added or removed.
pub fn run_finance_adoption(market: &Market, factuals: &Factuals, firms: &mut [Firm], turn: u64) -> usize {
    let cfg = &factuals.config.finance;
    let period = cfg.evaluation_days.max(1) as u64;
    let snapshot: Vec<Firm> = firms.to_vec();
    let mut changed = 0;
    let mut order: Vec<usize> = (0..firms.len()).collect();
    order.sort_by_key(|&i| firms[i].id);
    for i in order {
        let firm_id = firms[i].id;
        if firms[i].is_dead() || firms[i].is_controlled() {
            continue;
        }
        if (turn + firm_id as u64) % period != 0 {
            continue;
        }
        // Drop first, so a firm does not add and drop on the same evaluation.
        if let Some(bank) = firms[i].bank() {
            if firms[i].age >= cfg.drop_min_age_days && !bank.has_unsettled_obligations() {
                let burden = if bank.stats.overhead_spent > bank.ema_profit.max(0.0) { 1.0 } else { 0.0 };
                let idle = (bank.idle_days as f64 / cfg.drop_min_age_days.max(1) as f64).clamp(0.0, 1.0);
                let chance = drop_chance(burden, idle, cfg);
                let roll = decision_roll(market.day_seed, turn, firm_id, FINANCE_DECISION_DROP);
                if roll < chance {
                    firms[i].econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(_)));
                    changed += 1;
                    continue;
                }
            }
        }
        if firms[i].bank().is_some() || firms[i].age < cfg.adoption_min_age_days {
            continue;
        }
        let holders = [&market.tech, &firms[i].tech];
        if !factuals.tech_tree.is_feature_open("econ_module:bank", &holders) {
            continue;
        }
        if !can_pay_setup(&firms[i], market, factuals) {
            continue;
        }
        let factors = savings_factors(&firms[i], market, factuals, &snapshot);
        let score = adoption_score(factors, cfg);
        let held = finance_module_count(&firms[i]);
        let chance = adoption_chance(&[score], held, cfg);
        let roll = decision_roll(market.day_seed, turn, firm_id, FINANCE_DECISION_ADOPT);
        if roll >= chance {
            continue;
        }
        let pick = pick_candidate(&[score], decision_roll(market.day_seed, turn, firm_id, FINANCE_DECISION_PICK));
        if pick != Some(0) {
            continue;
        }
        let mut bank = Bank::new();
        bank.deposit_rate = crate::game::econ_module::BANK_INITIAL_DEPOSIT_RATE;
        bank.loan_rate = crate::game::econ_module::BANK_INITIAL_LOAN_RATE;
        bank.reserve_ratio = crate::game::econ_module::BANK_DEFAULT_RESERVE_RATIO;
        if let Some(good) = super::bank::clerical_good(factuals) {
            let take = cfg.setup_clerical.max(0.0);
            let _ = firms[i].release_good(good, take);
        }
        firms[i].econ_modules.push(EconomicModule::Bank(bank));
        changed += 1;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::config::FinanceConfig;

    #[test]
    fn chance_and_pick_follow_weights() {
        let cfg = FinanceConfig::default();
        assert_eq!(adoption_chance(&[], 0, &cfg), 0.0);
        let chance = adoption_chance(&[1.0, 1.0], 0, &cfg);
        assert!((chance - 0.16).abs() < 1e-12);
        let decayed = adoption_chance(&[1.0, 1.0], 1, &cfg);
        assert!((decayed - 0.12).abs() < 1e-12);
        assert_eq!(pick_candidate(&[1.0, 3.0], 0.1), Some(0));
        assert_eq!(pick_candidate(&[1.0, 3.0], 0.9), Some(1));
        let a = decision_roll(7, 10, 3, FINANCE_DECISION_ADOPT);
        let b = decision_roll(7, 10, 3, FINANCE_DECISION_ADOPT);
        assert_eq!(a, b);
        assert!((0.0..1.0).contains(&a));
    }
}
