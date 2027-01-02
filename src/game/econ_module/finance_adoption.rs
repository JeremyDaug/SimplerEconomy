//! Shared weighted-chance adoption, dropping, and founding terms for finance modules.

use crate::game::config::FinanceConfig;
use crate::game::econ_module::{Bank, CheckingBank, EconomicModule, CHECKING_BANK_FEATURE};
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::factuals::Factuals;

/// Decision kind mixed into the adoption roll.
pub const FINANCE_DECISION_ADOPT: u64 = 1;
/// Decision kind mixed into the drop roll.
pub const FINANCE_DECISION_DROP: u64 = 2;
/// Decision kind mixed into the candidate pick.
pub const FINANCE_DECISION_PICK: u64 = 3;
/// Decision kind for AI checking-bank fiduciary toggle adoption.
pub const FINANCE_DECISION_FIDUCIARY: u64 = 4;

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

/// # Fiduciary Adoption Chance
///
/// Weighted probability an AI checking bank enables fiduciary credit on an
/// evaluation day, scaled by demand, profit, aggression, and capital fit.
pub fn fiduciary_adoption_chance(factors: AdoptionFactors, cfg: &FinanceConfig) -> f64 {
    let score = adoption_score(factors, cfg);
    if score <= 0.0 {
        return 0.0;
    }
    (cfg.fiduciary_adoption_base_chance * score).clamp(0.0, cfg.fiduciary_adoption_max_chance)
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
    usize::from(firm.bank().is_some()) + usize::from(firm.checking_bank().is_some())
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

/// # Median
///
/// Median of [values]. Returns 0 when empty.
fn median(mut values: Vec<f64>) -> f64 {
    values.retain(|v| v.is_finite());
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    }
}

/// # Daily Upkeep
///
/// Coin cost of one day of a new bank's base clerical overhead.
fn daily_upkeep(market: &Market, factuals: &Factuals) -> f64 {
    let price = super::bank::clerical_good(factuals).map(|g| market.price(g).max(0.0)).unwrap_or(0.0);
    Bank::overhead_for(0.0, 0.0) * price
}

/// # Savings Bank Factors
///
/// Demand, profit, personality, and fit for adding a savings bank.
/// Demand is coin still held outside banks, compared with the deposit
/// capacity existing banks already have. More banks raise that capacity,
/// and a saturation term lowers demand further as the bank count grows.
fn savings_factors(firm: &Firm, market: &Market, factuals: &Factuals, firms: &[Firm]) -> AdoptionFactors {
    let coin = market.principal();
    let mut unmet = 0.0;
    let mut capacity = 0.0;
    let mut banks = 0usize;
    if let Some(coin) = coin {
        for other in firms {
            if other.is_dead() {
                continue;
            }
            if let Some(bank) = other.bank() {
                banks += 1;
                let cash = other.holding(coin);
                capacity += bank.deposit_capacity(cash, 0.0).max(0.0);
                capacity += bank.total_deposits().max(0.0);
            } else {
                unmet += other.holding(coin).max(0.0);
            }
        }
    }
    let coverage = if unmet + capacity > 0.0 { unmet / (unmet + capacity) } else { 0.0 };
    let scale = factuals.config.finance.adoption_saturation_banks.max(0.0);
    let saturation = if scale + banks as f64 > 0.0 { scale / (scale + banks as f64) } else { 1.0 };
    let demand = coverage * saturation;
    let cost = daily_upkeep(market, factuals);
    let spread = (crate::game::econ_module::BANK_INITIAL_LOAN_RATE - crate::game::econ_module::BANK_INITIAL_DEPOSIT_RATE).max(0.0);
    let income = unmet * spread * saturation;
    let profit = if income > 0.0 { (1.0 - cost / income).max(0.0) } else { 0.0 };
    let personality = ((firm.personality.cooperation + 1.0) / 2.0).clamp(0.0, 1.0);
    AdoptionFactors { demand, profit, personality, fit: related_fit(firm) }
}

/// # Checking Bank Factors
///
/// Demand, profit, personality, and fit for adding a checking bank.
fn checking_factors(firm: &Firm, market: &Market, factuals: &Factuals, firms: &[Firm]) -> AdoptionFactors {
    let coin = market.principal();
    let mut unmet = 0.0;
    let mut capacity = 0.0;
    let mut banks = 0usize;
    if let Some(coin) = coin {
        for other in firms {
            if other.is_dead() {
                continue;
            }
            if let Some(cb) = other.checking_bank() {
                banks += 1;
                capacity += cb.total_deposits().max(0.0) + other.holding(coin).max(0.0);
            } else {
                unmet += other.holding(coin).max(0.0);
            }
        }
    }
    let coverage = if unmet + capacity > 0.0 { unmet / (unmet + capacity) } else { 0.0 };
    let scale = factuals.config.finance.adoption_saturation_banks.max(0.0);
    let saturation = if scale + banks as f64 > 0.0 { scale / (scale + banks as f64) } else { 1.0 };
    let demand = coverage * saturation;
    let cost = daily_upkeep(market, factuals);
    let spread = crate::game::econ_module::BANK_INITIAL_LOAN_RATE * 0.5;
    let income = unmet * spread * saturation;
    let profit = if income > 0.0 { (1.0 - cost / income).max(0.0) } else { 0.0 };
    let personality = ((firm.personality.cooperation + 1.0) / 2.0).clamp(0.0, 1.0);
    AdoptionFactors { demand, profit, personality, fit: related_fit(firm) }
}

/// # Large Enough
///
/// Whether [firm] is at least the configured multiple of the median live
/// firm's coin, and holds spare capital for the configured days of upkeep.
fn large_enough(firm: &Firm, market: &Market, factuals: &Factuals, firms: &[Firm]) -> bool {
    let Some(coin) = market.principal() else { return false };
    let cfg = &factuals.config.finance;
    let cash = firm.holding(coin).max(0.0);
    let median_cash = median(firms.iter().filter(|f| !f.is_dead()).map(|f| f.holding(coin).max(0.0)).collect());
    if median_cash > 0.0 && cash + 1e-9 < cfg.adoption_min_wealth_ratio.max(0.0) * median_cash {
        return false;
    }
    let need = daily_upkeep(market, factuals) * cfg.adoption_capital_days.max(0.0);
    cash + 1e-9 >= need
}

/// # Run Finance Adoption
///
/// Every configured number of days, staggered by firm id, lets eligible AI
/// firms add or wind down a finance module. The only finance module that
/// exists yet is the savings bank. Controlled firms are skipped.
///
/// Returns how many modules were added or removed.
pub fn run_finance_adoption(market: &Market, factuals: &Factuals, actors: &mut crate::game::actors::Actors, turn: u64) -> usize {
    let cfg = &factuals.config.finance;
    let period = cfg.evaluation_days.max(1) as u64;
    let snapshot: Vec<Firm> = actors.firms.values().cloned().collect();
    let mut changed = 0;
    let mut order: Vec<usize> = actors.firms.keys().copied().collect();
    order.sort_unstable();
    for firm_id in order {
        let Some(firm) = actors.firms.get(&firm_id) else { continue };
        if firm.is_dead() || firm.is_controlled() {
            continue;
        }
        if (turn + firm_id as u64) % period != 0 {
            continue;
        }
        // Track tiny books every evaluation, including before the drop age.
        let upkeep = daily_upkeep(market, factuals);
        let tiny_limit = cfg.drop_tiny_upkeep_ratio.max(0.0) * upkeep;
        if let Some(bank) = actors.firms.get_mut(&firm_id).and_then(|f| f.bank_mut()) {
            let book = bank.total_deposits().max(0.0) + bank.total_loans().max(0.0);
            if book <= tiny_limit + 1e-9 {
                bank.tiny_days = bank.tiny_days.saturating_add(period as u32);
            } else {
                bank.tiny_days = 0;
            }
        }
        // Drop first, so a firm does not add and drop on the same evaluation.
        let drop_now = actors.firms.get(&firm_id).is_some_and(|f| {
            let Some(bank) = f.bank() else { return false };
            let empty = !bank.has_unsettled_obligations();
            let tiny = bank.loans.is_empty() && bank.tiny_days >= cfg.drop_tiny_days;
            f.age >= cfg.drop_min_age_days && (empty || tiny)
        });
        if drop_now {
            let (burden, idle, tiny_ready) = {
                let bank = actors.firms.get(&firm_id).and_then(|f| f.bank()).unwrap();
                let burden = if bank.stats.overhead_spent > bank.ema_profit.max(0.0) { 1.0 } else { 0.0 };
                let idle = (bank.tiny_days.max(bank.idle_days) as f64 / cfg.drop_tiny_days.max(1) as f64).clamp(0.0, 1.0);
                let tiny_ready = bank.tiny_days >= cfg.drop_tiny_days && bank.loans.is_empty();
                (burden, idle, tiny_ready)
            };
            let mut chance = drop_chance(burden, idle, cfg);
            if tiny_ready {
                chance = chance.max(cfg.drop_base_chance);
            }
            let roll = decision_roll(market.day_seed, turn, firm_id, FINANCE_DECISION_DROP);
            if roll < chance {
                if let Some(bank) = actors.firms.get_mut(&firm_id).and_then(|f| f.bank_mut()) {
                    if bank.has_unsettled_obligations() || bank.get_fiduciary_outstanding() > 0.0 || bank.closing {
                        bank.closing = true;
                        bank.drop_requested = true;
                        bank.enabled = false;
                        changed += 1;
                        continue;
                    }
                }
                if settle_and_drop(actors, market, firm_id) {
                    changed += 1;
                    continue;
                }
            }
        }
        // AI checking bank fiduciary toggle evaluation (weighted choice, not a threshold).
        let can_try_fiduciary = actors.firms.get(&firm_id).is_some_and(|f| {
            let Some(cb) = f.checking_bank() else { return false };
            cb.is_open_for_accounts()
                && !cb.fiduciary_enabled
                && super::checking_bank::is_fiduciary_unlocked(factuals, market, f)
        });
        if can_try_fiduciary {
            let factors = {
                let f = actors.firms.get(&firm_id).unwrap();
                let cb = f.checking_bank().unwrap();
                let coin = market.principal().unwrap_or(0);
                let cash = f.holding(coin).max(0.0);
                let eq = cb.equity(cash).max(0.0);
                let mut borrow_demand = 0.0;
                let mut lending_cap = 0.0;
                for other in &snapshot {
                    if other.is_dead() {
                        continue;
                    }
                    if let Some(ocb) = other.checking_bank() {
                        lending_cap += ocb.lendable_cash(other.holding(coin)) + ocb.total_loans();
                    } else if other.bank().is_none() {
                        let dc = other.day_cost().unwrap_or(0.0);
                        let target = other.reserve_target.max(dc * 2.0);
                        borrow_demand += (target - other.holding(coin) - other.checking_balance()).max(0.0);
                    }
                }
                let demand = (borrow_demand / (borrow_demand + lending_cap + 1.0)).clamp(0.0, 1.0);
                let profit = if cb.loan_rate > 1e-9 {
                    (1.0 - cb.deposit_rate / cb.loan_rate).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let personality = ((f.personality.aggression + 1.0) * 0.5).clamp(0.0, 1.0);
                let fit = (eq / (eq + super::BANK_VIABLE_CAPITAL.max(1.0))).clamp(0.0, 1.0);
                AdoptionFactors { demand, profit, personality, fit }
            };
            let chance = fiduciary_adoption_chance(factors, cfg);
            let roll = decision_roll(market.day_seed, turn, firm_id, FINANCE_DECISION_FIDUCIARY);
            if roll < chance {
                if let Some(f) = actors.firms.get_mut(&firm_id) {
                    let agg = f.personality.aggression;
                    let coin = market.principal().unwrap_or(0);
                    let cash = f.holding(coin);
                    if let Some(cb) = f.checking_bank_mut() {
                        if cb.set_fiduciary_enabled(true) {
                            cb.target_reserve_ratio = cb.desired_reserve_target(agg, cash, cfg);
                            changed += 1;
                        }
                    }
                }
            }
        }

                // Checking bank drop evaluation (routes unsettled books through Closing).
        let drop_checking = actors.firms.get(&firm_id).is_some_and(|f| {
            let Some(cb) = f.checking_bank() else { return false };
            if cb.is_closed() {
                return false;
            }
            let empty = !cb.has_unsettled_obligations() && !cb.has_outstanding_fiduciary();
            let tiny = cb.loans.is_empty() && cb.tiny_days >= cfg.drop_tiny_days;
            f.age >= cfg.drop_min_age_days && (empty || tiny)
        });
        if drop_checking {
            let (burden, idle, tiny_ready) = {
                let cb = actors.firms.get(&firm_id).and_then(|f| f.checking_bank()).unwrap();
                let burden = if cb.stats.clerical_spend > cb.ema_profit.max(0.0) { 1.0 } else { 0.0 };
                let idle = (cb.tiny_days.max(cb.idle_days) as f64 / cfg.drop_tiny_days.max(1) as f64).clamp(0.0, 1.0);
                let tiny_ready = cb.tiny_days >= cfg.drop_tiny_days && cb.loans.is_empty();
                (burden, idle, tiny_ready)
            };
            let mut chance = drop_chance(burden, idle, cfg);
            if tiny_ready {
                chance = chance.max(cfg.drop_base_chance);
            }
            let roll = decision_roll(market.day_seed, turn, firm_id, FINANCE_DECISION_DROP ^ 0x55);
            if roll < chance {
                if let Some(f) = actors.firms.get_mut(&firm_id) {
                    if let Some(cb) = f.checking_bank_mut() {
                        if cb.has_unsettled_obligations() || cb.has_outstanding_fiduciary() || cb.closing {
                            cb.closing = true;
                            cb.drop_requested = true;
                            cb.enabled = false;
                        } else {
                            let cash_shield = market.principal().map(|coin| {
                                (coin, f.checking_bank().map(|cb| cb.former_reserve_need(f.holding(coin))).unwrap_or(0.0))
                            });
                            f.econ_modules.retain(|m| !matches!(m, EconomicModule::CheckingBank(_)));
                            if let Some((coin, shield)) = cash_shield {
                                let stored = f.property.get(&coin).map(|r| r.reserve).unwrap_or(0.0);
                                super::finish_removed_checking_bank(f, coin, shield);
                                let others = f.econ_reserve_need(market, factuals);
                                if let Some(row) = f.property.get_mut(&coin) {
                                    row.reserve = row.reserve.max(stored.min(others));
                                }
                            }
                        }
                        changed += 1;
                        continue;
                    }
                }
            }
        }

        let firm = actors.firms.get(&firm_id).unwrap();
        if firm.age < cfg.adoption_min_age_days {
            continue;
        }
        if !can_pay_setup(firm, market, factuals) || !large_enough(firm, market, factuals, &snapshot) {
            continue;
        }
        let holders = [&market.tech, &firm.tech];
        let mut candidates: Vec<(u8, f64)> = Vec::new();
        if firm.bank().is_none() && factuals.tech_tree.is_feature_open("econ_module:bank", &holders) {
            candidates.push((0, adoption_score(savings_factors(firm, market, factuals, &snapshot), cfg)));
        }
        if firm.checking_bank().is_none() && factuals.tech_tree.is_feature_open(CHECKING_BANK_FEATURE, &holders) {
            candidates.push((1, adoption_score(checking_factors(firm, market, factuals, &snapshot), cfg)));
        }
        if candidates.is_empty() {
            continue;
        }
        let scores: Vec<f64> = candidates.iter().map(|(_, s)| *s).collect();
        let held = finance_module_count(firm);
        let chance = adoption_chance(&scores, held, cfg);
        let roll = decision_roll(market.day_seed, turn, firm_id, FINANCE_DECISION_ADOPT);
        if roll >= chance {
            continue;
        }
        let Some(pick_idx) = pick_candidate(&scores, decision_roll(market.day_seed, turn, firm_id, FINANCE_DECISION_PICK)) else {
            continue;
        };
        let chosen = candidates[pick_idx].0;
        if let Some(good) = super::bank::clerical_good(factuals) {
            let take = cfg.setup_clerical.max(0.0);
            if let Some(f) = actors.firms.get_mut(&firm_id) {
                let _ = f.release_good(good, take);
            }
        }
        if let Some(f) = actors.firms.get_mut(&firm_id) {
            let module = if chosen == 0 {
                let mut bank = Bank::new();
                bank.deposit_rate = crate::game::econ_module::BANK_INITIAL_DEPOSIT_RATE;
                bank.loan_rate = crate::game::econ_module::BANK_INITIAL_LOAN_RATE;
                bank.reserve_ratio = crate::game::econ_module::BANK_DEFAULT_RESERVE_RATIO;
                EconomicModule::Bank(bank)
            } else {
                EconomicModule::CheckingBank(CheckingBank::new())
            };
            let _ = crate::game::econ_module::try_add_module(f, module);
        }
        changed += 1;
    }
    changed
}


/// # Settle And Drop
///
/// Returns deposits to their owners from the host firm's coin, then removes
/// the bank module. Does nothing and returns false when the bank still has
/// loans, when the host cannot cover the deposits, or when a depositor is
/// missing.
fn settle_and_drop(actors: &mut crate::game::actors::Actors, market: &Market, firm_id: usize) -> bool {
    let Some(coin) = market.principal() else { return false };
    let Some(bank) = actors.firms.get(&firm_id).and_then(|f| f.bank()) else { return false };
    if !bank.loans.is_empty() || bank.get_fiduciary_outstanding() > 0.0 {
        return false;
    }
    let deposits: Vec<(crate::game::actor::Actor, f64)> = bank.deposits.iter().map(|(a, v)| (*a, v.max(0.0))).collect();
    let owed: f64 = deposits.iter().map(|(_, v)| *v).sum();
    let cash = actors.firms.get(&firm_id).map(|f| f.holding(coin)).unwrap_or(0.0);
    if cash + 1e-9 < owed {
        return false;
    }
    for (actor, amount) in &deposits {
        if *amount <= 0.0 {
            continue;
        }
        let ok = match actor {
            crate::game::actor::Actor::Firm(id) => actors.firms.contains_key(id),
            crate::game::actor::Actor::Pop(id) => actors.pops.contains_key(id),
            crate::game::actor::Actor::Institution(id) => actors.institutions.contains_key(id),
            crate::game::actor::Actor::Nation(id) => actors.nations.contains_key(id),
        };
        if !ok {
            return false;
        }
    }
    if let Some(host) = actors.firms.get_mut(&firm_id) {
        let _ = host.release_good(coin, owed);
        let shield = host.bank().map(|b| b.reserve_need(host.holding(coin))).unwrap_or(0.0);
        host.econ_modules.retain(|m| !matches!(m, EconomicModule::Bank(_)));
        super::finish_removed_bank(host, coin, shield);
    }
    for (actor, amount) in deposits {
        if amount <= 0.0 {
            continue;
        }
        match actor {
            crate::game::actor::Actor::Firm(id) => {
                if let Some(f) = actors.firms.get_mut(&id) { f.receive_good(coin, amount); }
            }
            crate::game::actor::Actor::Pop(id) => {
                if let Some(pop) = actors.pops.get_mut(&id) { pop.receive_payment(coin, amount); }
            }
            crate::game::actor::Actor::Institution(id) => {
                if let Some(inst) = actors.institutions.get_mut(&id) { inst.receive(coin, amount); }
            }
            crate::game::actor::Actor::Nation(id) => {
                if let Some(nation) = actors.nations.get_mut(&id) { nation.receive(coin, amount); }
            }
        }
    }
    true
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
        assert!((chance - 0.024).abs() < 1e-12);
        let decayed = adoption_chance(&[1.0, 1.0], 1, &cfg);
        assert!((decayed - 0.018).abs() < 1e-12);
        assert_eq!(pick_candidate(&[1.0, 3.0], 0.1), Some(0));
        assert_eq!(pick_candidate(&[1.0, 3.0], 0.9), Some(1));
        let a = decision_roll(7, 10, 3, FINANCE_DECISION_ADOPT);
        let b = decision_roll(7, 10, 3, FINANCE_DECISION_ADOPT);
        assert_eq!(a, b);
        assert!((0.0..1.0).contains(&a));
    }
}
