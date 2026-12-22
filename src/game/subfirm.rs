//! Subfirm creation, spin-offs, direct founding, and capital-injection rescue buyouts.
//!
//! All operations strictly conserve coin and goods, maintain deterministic
//! ascending-id iteration order, and mint subsidiary shares directly to the
//! owning firm via live share units.

use std::collections::{HashMap, HashSet};

use crate::game::config::SubfirmConfig;
use crate::game::econ_module::{complexity, is_exempt, is_support_process, marginal_cost, oversight_complexity};
use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, FirmPRow, ProductionLine};
use crate::game::good::TIME;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::ownership_graph::{compute_effective_control, OwnershipGraph};
use crate::game::personality::{Personality, OWNER_SHARE};
use crate::game::pop::line_value;
use crate::game::process::{InputType, Process};
use crate::game::share::{blended, issue_for_capital, mint_for_firm_owner, share_id, value_share};

/// Allocates the next unused firm id (skipping ids in `firms`, `market.firms`,
/// or still referenced by `market.ownership`).
fn next_firm_id(market: &Market, firms: &HashMap<usize, Firm>) -> usize {
    let mut id = firms
        .keys()
        .copied()
        .chain(market.firms.iter().copied())
        .max()
        .unwrap_or(0)
        + 1;
    while firms.contains_key(&id)
        || market.firms.contains(&id)
        || market.issued_ownership(OwnershipSubject::Firm(id)) > 0.0
    {
        id += 1;
    }
    id
}

/// Evaluates whether spinning off a non-primary production line from `parent`
/// reduces total complexity (new parent own complexity + incremental oversight)
/// below current total complexity by at least `cfg.spinoff_margin`.
///
/// Returns `Some((line_index, savings_ratio))` for the best qualifying non-primary line.
pub fn best_spinoff_candidate(
    parent: &Firm,
    factuals: &Factuals,
    graph: &OwnershipGraph,
    own_complexities: &HashMap<usize, f64>,
    cfg: &SubfirmConfig,
) -> Option<(usize, f64)> {
    let lines: Vec<&ProductionLine> = parent.production_lines().collect();
    if lines.len() < 2 || parent.settling || parent.spinoff_cooldown > 0 {
        return None;
    }
    let current_own = own_complexities
        .get(&parent.id)
        .copied()
        .unwrap_or_else(|| complexity(parent, factuals, None).total);
    let current_ov = oversight_complexity(parent.id, graph, own_complexities, cfg);
    let current_total = current_own + current_ov;
    if current_total < cfg.spinoff_min_complexity {
        return None;
    }

    // Identify the primary (largest-scale) production line; never spin off the primary line.
    let mut primary_idx = 0usize;
    let mut primary_scale = -1.0_f64;
    for (idx, line) in lines.iter().enumerate() {
        let scale = line.target.unwrap_or(line.attempted).max(0.0);
        if scale > primary_scale {
            primary_scale = scale;
            primary_idx = idx;
        }
    }

    let has_overseen = graph
        .children_of(parent.id)
        .iter()
        .any(|&(_, stake, _)| stake + 1e-12 >= cfg.oversight_min_stake);
    let ctrl = compute_effective_control(1.0, &parent.personality);
    let ctrl_term = if ctrl > 0.0 {
        ctrl.powf(cfg.oversight_control_exp.max(0.0))
    } else {
        0.0
    };

    let mut best: Option<(usize, f64)> = None;
    for (idx, line) in lines.iter().enumerate() {
        if idx == primary_idx {
            continue;
        }
        let Some(proc) = factuals.get_process(line.process) else {
            continue;
        };
        if is_support_process(proc, factuals) {
            continue;
        }
        // Build lightweight clones to compute exact post-spinoff complexities.
        let mut parent_after = parent.clone();
        let moved = parent_after.remove_production_line(idx);
        let new_parent_own = complexity(&parent_after, factuals, None).total;

        let mut child_probe = Firm::new(usize::MAX, String::new());
        child_probe.add_production_line(moved);
        let child_own = complexity(&child_probe, factuals, None).total;

        let base_add = if has_overseen { 0.0 } else { cfg.oversight_base_cost };
        let inc_ov = base_add + cfg.oversight_per_child + cfg.oversight_scale_k * child_own * ctrl_term;
        let after_total = new_parent_own + current_ov + inc_ov;
        let savings = (current_total - after_total) / current_total.max(1e-9);
        if savings >= cfg.spinoff_margin {
            if best.is_none_or(|(_, best_s)| savings > best_s) {
                best = Some((idx, savings));
            }
        }
    }
    best
}

/// Executes a spin-off of production line `line_idx` from `parent_id` into a
/// newly created subsidiary owned 100% by `parent_id`.
///
/// Moves the production module, its per-process state, proportional coin, and
/// proportional required input inventory. Strictly conserves coin and goods.
pub fn execute_spinoff(
    parent_id: usize,
    line_idx: usize,
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    firms: &mut HashMap<usize, Firm>,
) -> Option<usize> {
    let coin = market.principal()?;
    let hold_days = factuals.config.firm.found_hold_days;
    let cooldown = factuals.config.firm.subfirm.spinoff_cooldown_days;
    let child_id = next_firm_id(market, firms);

    let mut parent = firms.remove(&parent_id)?;
    if parent.is_dead() || line_idx >= parent.production_line_count() || parent.production_line_count() < 2 {
        firms.insert(parent_id, parent);
        return None;
    }

    // Proportional share based on line scale.
    let total_scale: f64 = parent
        .production_lines()
        .map(|l| l.target.unwrap_or(l.attempted).max(1.0))
        .sum();
    let line_scale = parent
        .production_line_at(line_idx)
        .target
        .unwrap_or_else(|| parent.production_line_at(line_idx).attempted)
        .max(1.0);
    let share_frac = (line_scale / total_scale.max(1.0)).clamp(0.10, 0.50);

    let line = parent.remove_production_line(line_idx);
    let proc_id = line.process;
    let child_name = factuals
        .get_process(proc_id)
        .and_then(|p| p.outputs.first())
        .and_then(|o| factuals.get_good(o.good))
        .map(|g| format!("{} subfirm", g.name))
        .unwrap_or_else(|| format!("subfirm {child_id}"));

    let mut child = Firm::new(child_id, child_name);
    child.personality = Personality::drawn(turn.rotate_left(32) ^ child_id as u64)
        .inherit(&parent.personality, OWNER_SHARE);

    // Move per-process state.
    if let Some(book) = parent.line_books.remove(&proc_id) {
        child.line_books.insert(proc_id, book);
    }
    if let Some(age) = parent.line_age.remove(&proc_id) {
        child.line_age.insert(proc_id, age);
    }
    if let Some(idle) = parent.line_idle_days.remove(&proc_id) {
        child.line_idle_days.insert(proc_id, idle);
    }
    if let Some(loss) = parent.line_loss_days.remove(&proc_id) {
        child.line_loss_days.insert(proc_id, loss);
    }
    // Index-keyed batch maps on parent are reset because later line indices shifted.
    parent.batch_runs.clear();
    parent.batch_tally.clear();
    parent.catch_up.clear();
    parent.catch_up_order.clear();
    parent.chronic.clear();

    // Transfer proportional coin.
    let transfer_coin = (parent.holding(coin) * share_frac).max(0.0);
    let moved_coin = if transfer_coin > 0.0 {
        parent.release_good(coin, transfer_coin)
    } else {
        0.0
    };
    if moved_coin > 0.0 {
        child.receive_good(coin, moved_coin);
    }
    child.starting_capital = Some(moved_coin);
    child.held_days = hold_days;

    // Transfer proportional required input stock for this process.
    if let Some(proc) = factuals.get_process(proc_id).cloned() {
        let mut seen = HashSet::new();
        for inp in &proc.inputs {
            if inp.good == TIME || inp.good == coin || !seen.insert(inp.good) {
                continue;
            }
            if let Some(gap) = parent.input_gap.get(&inp.good).copied() {
                child.input_gap.insert(inp.good, gap);
            }
            let held = parent.holding(inp.good);
            let qty = (held * share_frac).floor();
            if qty >= 1.0 {
                let taken = parent.release_good(inp.good, qty);
                if taken > 0.0 {
                    child.receive_good(inp.good, taken);
                }
            }
        }
    }

    child.add_production_line(line);
    mint_for_firm_owner(factuals, &mut child, &mut parent);

    parent.spinoff_streak = 0;
    parent.spinoff_cooldown = cooldown;

    market.firms.insert(child_id);
    firms.insert(parent_id, parent);
    firms.insert(child_id, child);
    Some(child_id)
}

/// Daily review of spin-offs across all live non-exempt firms.
/// Returns the ids of newly spun-off subsidiaries.
pub fn run_spinoffs(
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<usize> {
    let cfg = factuals.config.firm.subfirm.clone();
    let mut ids: Vec<usize> = market.firms.iter().copied().collect();
    ids.sort_unstable();

    let mut own_complexities: HashMap<usize, f64> = HashMap::new();
    for &id in &ids {
        if let Some(f) = firms.get(&id).filter(|f| !is_exempt(f, market)) {
            own_complexities.insert(id, complexity(f, factuals, None).total);
        }
    }

    let mut to_spinoff: Vec<(usize, usize)> = Vec::new();
    for id in ids {
        let Some(firm) = firms.get_mut(&id).filter(|f| !is_exempt(f, market)) else {
            continue;
        };
        if firm.spinoff_cooldown > 0 {
            firm.spinoff_cooldown = firm.spinoff_cooldown.saturating_sub(1);
            firm.spinoff_streak = 0;
            continue;
        }
        if let Some((line_idx, _)) =
            best_spinoff_candidate(firm, factuals, &market.ownership_graph, &own_complexities, &cfg)
        {
            firm.spinoff_streak = firm.spinoff_streak.saturating_add(1);
            if firm.spinoff_streak >= cfg.spinoff_confirm_days.max(1) {
                to_spinoff.push((id, line_idx));
            }
        } else {
            firm.spinoff_streak = 0;
        }
    }

    let mut created = Vec::new();
    for (parent_id, line_idx) in to_spinoff {
        if let Some(child_id) = execute_spinoff(parent_id, line_idx, turn, factuals, market, firms) {
            created.push(child_id);
        }
    }
    created
}

/// Estimates daily running cost of one process at `runs` iterations at market prices.
fn process_day_cost(process: &Process, runs: f64, market: &Market) -> f64 {
    process
        .inputs
        .iter()
        .filter(|i| !i.is_optional() && matches!(i.input_type, InputType::Destroyed | InputType::Consumed))
        .map(|i| i.amount * runs * market.price(i.good).max(0.0))
        .sum()
}

/// Direct subfirm founding with quick stand-up capital and boosted initial target.
///
/// A cash-rich parent firm founds a new subsidiary for `process_id` when:
/// - the parent has enough spare coin above its reserve to fund the quick stand-up capital,
/// - adding the line internally would cost more in managerial complexity than
///   overseeing it as a subsidiary.
///
/// Strictly conserves coin. Returns the newly created subsidiary firm id.
pub fn direct_found_subfirm(
    parent_id: usize,
    process_id: usize,
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    firms: &mut HashMap<usize, Firm>,
) -> Option<usize> {
    let coin = market.principal()?;
    let cfg = factuals.config.firm.subfirm.clone();
    let found_target = factuals.config.firm.found_target;
    let viable_days = factuals.config.firm.found_viable_days;
    let hold_days = factuals.config.firm.found_hold_days;
    let process = factuals.get_process(process_id)?.clone();
    if is_support_process(&process, factuals) {
        return None;
    }

    let parent = firms.get(&parent_id)?;
    if is_exempt(parent, market) || parent.settling {
        return None;
    }

    let boosted_target = (found_target * cfg.direct_found_target_mult).max(found_target);
    let base_day_cost = process_day_cost(&process, boosted_target, market).max(1.0);
    let standup_capital = (base_day_cost * viable_days * cfg.direct_found_standup_mult).max(1.0);

    let parent_keep = parent.reserve_target
        + parent.line_fund
        + parent.plan.fund
        + parent.econ_reserve_need(market, factuals);
    let spare = (parent.holding(coin) - parent_keep).max(0.0);
    if spare + 1e-9 < standup_capital {
        return None;
    }

    // Compare internal marginal complexity vs subsidiary oversight complexity.
    let internal_after = complexity(parent, factuals, Some((&process, boosted_target))).total;
    let internal_before = complexity(parent, factuals, None).total;
    let internal_delta = (internal_after - internal_before).max(0.0);

    let mut child_probe = Firm::new(usize::MAX, String::new());
    child_probe.add_production_line(ProductionLine {
        process: process_id,
        target: Some(boosted_target),
        inputs: crate::game::firm::optional_goods(&process),
        attempted: 0.0,
        completed: 0.0,
    });
    let child_own = complexity(&child_probe, factuals, None).total;
    let has_overseen = market
        .ownership_graph
        .children_of(parent_id)
        .iter()
        .any(|&(_, stake, _)| stake + 1e-12 >= cfg.oversight_min_stake);
    let ctrl = compute_effective_control(1.0, &parent.personality);
    let ctrl_term = if ctrl > 0.0 {
        ctrl.powf(cfg.oversight_control_exp.max(0.0))
    } else {
        0.0
    };
    let sub_delta = (if has_overseen { 0.0 } else { cfg.oversight_base_cost })
        + cfg.oversight_per_child
        + cfg.oversight_scale_k * child_own * ctrl_term;

    // Also allow if parent has high internal marginal cost (or vertical cost-cutting motive).
    let internal_cost = marginal_cost(parent, &process, boosted_target, factuals, market);
    if internal_delta <= sub_delta && internal_cost <= 0.0 {
        return None;
    }

    let child_id = next_firm_id(market, firms);
    let mut parent = firms.remove(&parent_id)?;
    let paid = parent.release_good(coin, standup_capital);
    if paid <= 0.0 {
        firms.insert(parent_id, parent);
        return None;
    }

    let child_name = process
        .outputs
        .first()
        .and_then(|o| factuals.get_good(o.good))
        .map(|g| format!("{} arm", g.name))
        .unwrap_or_else(|| format!("subfirm {child_id}"));
    let mut child = Firm::new(child_id, child_name);
    child.property.insert(coin, FirmPRow::new().with_quantity(paid));
    child.starting_capital = Some(paid);
    child.held_days = hold_days;
    child.personality = Personality::drawn(turn.rotate_left(32) ^ child_id as u64)
        .inherit(&parent.personality, OWNER_SHARE);
    child.add_production_line(ProductionLine {
        process: process_id,
        target: Some(boosted_target),
        inputs: crate::game::firm::optional_goods(&process),
        attempted: 0.0,
        completed: 0.0,
    });
    // Quick stand-up: not placed in settling so the subsidiary ramps rapidly.
    mint_for_firm_owner(factuals, &mut child, &mut parent);

    market.firms.insert(child_id);
    firms.insert(parent_id, parent);
    firms.insert(child_id, child);
    Some(child_id)
}

/// Daily pass letting cash-rich firms directly found subsidiaries for profitable
/// unmet-demand goods or vertically integrated inputs when cheaper than monolith expansion.
pub fn run_direct_subfirm_founding(
    turn: u64,
    factuals: &mut Factuals,
    market: &mut Market,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<usize> {
    let Some(_coin) = market.principal() else {
        return Vec::new();
    };
    let min_ful = factuals.config.firm.management.expand_min_fulfillment;
    let min_margin = factuals.config.firm.found_min_margin;
    let mut parent_ids: Vec<usize> = market.firms.iter().copied().collect();
    parent_ids.sort_unstable();

    // Collect viable candidate processes sorted by id for determinism.
    let mut proc_ids: Vec<usize> = factuals.processes.keys().copied().collect();
    proc_ids.sort_unstable();

    let mut created = Vec::new();
    for pid in parent_ids {
        let Some(parent) = firms.get(&pid) else {
            continue;
        };
        if is_exempt(parent, market)
            || parent.settling
            || parent.management.fulfillment < min_ful
            || !parent.has_production_lines()
        {
            continue;
        }
        // Only firms with meaningful scale consider direct subsidiary founding.
        if complexity(parent, factuals, None).total < factuals.config.firm.subfirm.spinoff_min_complexity * 0.5 {
            continue;
        }
        // Prefer a process that supplies one of the parent's struggling inputs or has strong unmet demand.
        let mut best_proc: Option<(usize, f64)> = None;
        for &proc_id in &proc_ids {
            let Some(proc) = factuals.get_process(proc_id) else {
                continue;
            };
            if is_support_process(proc, factuals) || proc.is_labor() {
                continue;
            }
            if !factuals.tech_tree.is_process_open(proc, &[&market.tech, &parent.tech]) {
                continue;
            }
            let val = line_value(proc, Some(market), factuals);
            let margin = val.output - val.cost;
            if margin <= min_margin {
                continue;
            }
            let Some(out) = proc.outputs.first() else {
                continue;
            };
            let gap = market.demand_gap(out.good, factuals.config.firm.select_want_weight);
            let input_short = parent.input_shortfall(out.good);
            let score = (gap + input_short * 2.0) * margin;
            if score > 0.0 && best_proc.is_none_or(|(_, s)| score > s) {
                best_proc = Some((proc_id, score));
            }
        }
        if let Some((proc_id, _)) = best_proc {
            if let Some(child_id) = direct_found_subfirm(pid, proc_id, turn, factuals, market, firms) {
                created.push(child_id);
            }
        }
    }
    created
}

/// Whether `firm` is distressed and willing to accept a quick capital-injection rescue buyout.
pub fn is_distressed(firm: &Firm, market: &Market, cfg: &SubfirmConfig) -> bool {
    if is_exempt(firm, market) || firm.is_dead() {
        return false;
    }
    if firm.starve_days >= 1 {
        return true;
    }
    let Some(coin) = market.principal() else {
        return false;
    };
    let cash = firm.holding(coin);
    let day_cost = firm.day_cost().unwrap_or(0.0);
    day_cost > 1e-9
        && cash < day_cost * cfg.rescue_min_runway_days
        && firm.average_margin().is_some_and(|m| m < 0.0)
}

/// Daily pass for quick capital-injection rescue buyouts.
///
/// Distressed firms accept capital injections from cash-rich firms in exchange
/// for newly issued shares priced near `blended` share value (with a 20% distress
/// discount when starving, floored at 1.0). Coin moves `investor -> target` and
/// stays inside `target` to keep it alive.
///
/// Returns `Vec<(investor_id, target_id, shares_issued, coin_injected)>`.
pub fn run_rescue_buyouts(
    factuals: &mut Factuals,
    market: &Market,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<(usize, usize, f64, f64)> {
    let Some(coin) = market.principal() else {
        return Vec::new();
    };
    let cfg = factuals.config.firm.subfirm.clone();
    let mut ids: Vec<usize> = market.firms.iter().copied().collect();
    ids.sort_unstable();

    let distressed: Vec<usize> = ids
        .iter()
        .copied()
        .filter(|id| firms.get(id).is_some_and(|f| is_distressed(f, market, &cfg)))
        .collect();
    if distressed.is_empty() {
        return Vec::new();
    }

    let mut results = Vec::new();
    let mut rescued: HashSet<usize> = HashSet::new();

    for investor_id in ids {
        if rescued.len() == distressed.len() {
            break;
        }
        let Some(inv) = firms.get(&investor_id) else {
            continue;
        };
        if is_exempt(inv, market) || inv.is_dead() || is_distressed(inv, market, &cfg) {
            continue;
        }
        if inv.personality.aggression < -0.2 {
            continue;
        }
        let keep = inv.reserve_target + inv.line_fund + inv.plan.fund + inv.econ_reserve_need(market, factuals);
        let spare = (inv.holding(coin) - keep).max(0.0);
        let max_spend = spare * cfg.rescue_max_cash_share;
        if max_spend < 1.0 {
            continue;
        }

        // Pick the first unrescued distressed target that this investor doesn't already supermajority-own.
        let target_id = distressed.iter().copied().find(|&tid| {
            tid != investor_id
                && !rescued.contains(&tid)
                && market.ownership_graph.stake(crate::game::actor::Actor::Firm(investor_id), tid) < 0.67
        });
        let Some(target_id) = target_id else {
            continue;
        };

        let (share_price, needed) = {
            let target = &firms[&target_id];
            let sg = share_id(target_id);
            let bv = blended(&value_share(target, market, sg));
            let base_p = bv.max(market.price(sg)).max(1.0);
            let discount = if target.starve_days >= 1 { 0.80 } else { 0.90 };
            let p = (base_p * discount).max(1.0);
            let day_cost = target.day_cost().unwrap_or(10.0).max(1.0);
            let need = (day_cost * (cfg.rescue_min_runway_days + 3.0) - target.holding(coin)).max(p);
            (p, need)
        };

        let capital = needed.min(max_spend);
        if capital < share_price {
            continue;
        }

        let mut investor = firms.remove(&investor_id).unwrap();
        let mut target = firms.remove(&target_id).unwrap();
        let (issued, paid) = issue_for_capital(factuals, &mut target, &mut investor, coin, capital, share_price);
        if issued >= 1.0 && paid > 0.0 {
            target.starve_days = 0;
            rescued.insert(target_id);
            results.push((investor_id, target_id, issued, paid));
        }
        firms.insert(investor_id, investor);
        firms.insert(target_id, target);
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::good::{Good, SHARES_PER_FIRM};
    use crate::game::process::{ProcessInput, ProcessOutput};

    fn world_with_two_unrelated_processes() -> (Factuals, Market) {
        let mut factuals = Factuals::new();
        let make_good = |id: usize, name: &str| Good {
            id,
            name: name.into(),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 1.0,
            volume: 1.0,
            tags: Default::default(),
            categories: Default::default(),
            storage: Default::default(),
        };
        factuals.goods.insert(1, make_good(1, "coin"));
        factuals.goods.insert(2, make_good(2, "wood"));
        factuals.goods.insert(3, make_good(3, "planks"));
        factuals.goods.insert(4, make_good(4, "ore"));
        factuals.goods.insert(5, make_good(5, "iron"));

        let mut p10 = Process::new(10, "sawmill", 0);
        p10.inputs.push(ProcessInput::new(2, 1.0, false, InputType::Destroyed, false));
        p10.outputs.push(ProcessOutput { good: 3, amount: 1.0, fixed: false });
        p10.categories.push("lumber".into());
        factuals.processes.insert(10, p10);

        let mut p20 = Process::new(20, "smelter", 0);
        p20.inputs.push(ProcessInput::new(4, 1.0, false, InputType::Destroyed, false));
        p20.outputs.push(ProcessOutput { good: 5, amount: 1.0, fixed: false });
        p20.categories.push("metal".into());
        factuals.processes.insert(20, p20);

        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(1, 1.0);
        market.set_amv(2, 1.0);
        market.set_amv(3, 5.0);
        market.set_amv(4, 1.0);
        market.set_amv(5, 5.0);
        (factuals, market)
    }

    #[test]
    fn cautious_spinoff_moves_module_state_coin_and_goods_after_confirm_days() {
        let (mut factuals, mut market) = world_with_two_unrelated_processes();
        factuals.config.firm.subfirm.spinoff_confirm_days = 3;
        factuals.config.firm.subfirm.spinoff_min_complexity = 20.0;
        factuals.config.firm.subfirm.oversight_base_cost = 5.0;

        let mut parent = Firm::new(1, "Conglomerate".into());
        parent.personality.centralization = -1.0; // holding-style parent -> low oversight
        parent.property.insert(1, FirmPRow::new().with_quantity(1000.0));
        parent.property.insert(4, FirmPRow::new().with_quantity(100.0));
        parent.add_production_line(ProductionLine {
            process: 10,
            target: Some(400.0),
            inputs: vec![],
            attempted: 400.0,
            completed: 400.0,
        });
        parent.add_production_line(ProductionLine {
            process: 20,
            target: Some(200.0),
            inputs: vec![],
            attempted: 200.0,
            completed: 200.0,
        });
        parent.line_age.insert(20, 15);
        market.firms.insert(1);
        let mut firms: HashMap<usize, Firm> = [(1, parent)].into_iter().collect();

        // Day 1 & 2: streak builds, no spin-off yet.
        assert!(run_spinoffs(1, &mut factuals, &mut market, &mut firms).is_empty());
        assert_eq!(firms[&1].spinoff_streak, 1);
        assert!(run_spinoffs(2, &mut factuals, &mut market, &mut firms).is_empty());
        assert_eq!(firms[&1].spinoff_streak, 2);

        // Day 3: spin-off executes!
        let created = run_spinoffs(3, &mut factuals, &mut market, &mut firms);
        assert_eq!(created.len(), 1);
        let child_id = created[0];
        assert_eq!(firms[&1].production_line_count(), 1);
        assert_eq!(firms[&child_id].production_line_count(), 1);
        assert_eq!(firms[&child_id].line_age.get(&20), Some(&15));
        assert_eq!(firms[&1].holding(share_id(child_id)), SHARES_PER_FIRM);
        assert_eq!(firms[&child_id].shares_outstanding, SHARES_PER_FIRM);
        assert!(firms[&1].spinoff_cooldown > 0);
        // Coin & ore strictly conserved.
        let total_coin = firms[&1].holding(1) + firms[&child_id].holding(1);
        let total_ore = firms[&1].holding(4) + firms[&child_id].holding(4);
        assert!((total_coin - 1000.0).abs() < 1e-9);
        assert!((total_ore - 100.0).abs() < 1e-9);
    }

    #[test]
    fn direct_subfirm_founding_provides_quick_standup_and_conserves_coin() {
        let (mut factuals, mut market) = world_with_two_unrelated_processes();
        factuals.config.firm.subfirm.oversight_base_cost = 4.0;
        factuals.config.firm.found_target = 25.0;
        let mut parent = Firm::new(1, "RichParent".into());
        parent.personality.centralization = -0.5;
        parent.property.insert(1, FirmPRow::new().with_quantity(5000.0));
        parent.add_production_line(ProductionLine {
            process: 10,
            target: Some(300.0),
            inputs: vec![],
            attempted: 300.0,
            completed: 300.0,
        });
        market.firms.insert(1);
        let mut firms: HashMap<usize, Firm> = [(1, parent)].into_iter().collect();

        let child_id = direct_found_subfirm(1, 20, 5, &mut factuals, &mut market, &mut firms)
            .expect("should directly found subsidiary");
        assert!(!firms[&child_id].settling, "quick stand-up skips settling");
        let boosted = factuals.config.firm.found_target * factuals.config.firm.subfirm.direct_found_target_mult;
        assert_eq!(firms[&child_id].production_line_at(0).target, Some(boosted));
        assert_eq!(firms[&1].holding(share_id(child_id)), SHARES_PER_FIRM);
        assert!(((firms[&1].holding(1) + firms[&child_id].holding(1)) - 5000.0).abs() < 1e-9);
    }

    #[test]
    fn rescue_buyout_injects_capital_into_starving_target_and_issues_shares() {
        let (mut factuals, mut market) = world_with_two_unrelated_processes();
        let mut investor = Firm::new(1, "Rescuer".into());
        investor.personality.aggression = 0.5;
        investor.property.insert(1, FirmPRow::new().with_quantity(2000.0));

        let mut target = Firm::new(2, "Struggling".into());
        target.starve_days = 2;
        target.shares_outstanding = 1.0;
        target.property.insert(1, FirmPRow::new().with_quantity(2.0));
        target.property.insert(share_id(2), FirmPRow::new().with_quantity(9.0));

        market.firms.insert(1);
        market.firms.insert(2);
        let mut firms: HashMap<usize, Firm> = [(1, investor), (2, target)].into_iter().collect();
        let before_coin = firms[&1].holding(1) + firms[&2].holding(1);

        let done = run_rescue_buyouts(&mut factuals, &market, &mut firms);
        assert_eq!(done.len(), 1);
        let (inv_id, tid, issued, paid) = done[0];
        assert_eq!((inv_id, tid), (1, 2));
        assert!(issued >= 1.0);
        assert!(paid > 0.0);
        assert_eq!(firms[&2].starve_days, 0);
        assert_eq!(firms[&1].holding(share_id(2)), issued);
        assert!(((firms[&1].holding(1) + firms[&2].holding(1)) - before_coin).abs() < 1e-9);
    }
}
