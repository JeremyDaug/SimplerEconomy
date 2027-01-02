//! Subfirm creation, spin-offs, direct founding, and capital-injection rescue buyouts.
//!
//! All operations strictly conserve coin and goods, maintain deterministic
//! ascending-id iteration order, and mint subsidiary shares directly to the
//! owning firm via live share units.

use std::collections::{BTreeMap};
use crate::game::util::{HashMap, HashSet};

use crate::game::config::SubfirmConfig;
use crate::game::econ_module::{complexity, is_exempt, is_support_process, oversight_complexity};
use crate::game::factuals::Factuals;
use crate::game::firm::{Firm, FirmPRow, ProductionLine};
use crate::game::good::TIME;
use crate::game::market::{Market, OwnershipSubject};
use crate::game::ownership_graph::{compute_effective_control, OwnershipGraph};
use crate::game::personality::{Personality, OWNER_SHARE};
use crate::game::pop::line_value;
use crate::game::process::{InputType, Process};
use crate::game::share::{blended, issue_for_capital, mint_for_firm_owner, share_id, value_share};

/// Daily counters for subfirm, buyout, bailout, collapse, and off-market supply activity.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SubfirmDayStats {
    pub spinoffs: usize,
    pub direct_foundings: usize,
    pub rescue_rescued: usize,
    pub rescue_merged: usize,
    pub rescue_liquidated: usize,
    pub rescue_coin: f64,
    pub bailouts: usize,
    pub bailout_coin: f64,
    pub parent_collapse_absorptions: usize,
    pub parent_collapse_coin: f64,
    pub parent_collapse_cascades: usize,
    pub internal_transfers: usize,
    pub first_dibs_trades: usize,
    pub internal_trade_units: f64,
    pub internal_trade_coin: f64,
}

/// Snapshot of a live firm's share valuation and production input/output goods
/// used to score acquisition candidates without cross-firm contention.
#[derive(Debug, Clone, Default)]
pub struct FirmTargetProfile {
    pub firm_id: usize,
    pub share_good: usize,
    pub blended_value: f64,
    pub market_price: f64,
    pub inputs: HashSet<usize>,
    pub outputs: HashSet<usize>,
}

/// Collects a firm's non-time, non-currency required input goods and output goods
/// across all its production lines.
pub fn firm_io_goods(
    firm: &Firm,
    factuals: &Factuals,
    currencies: &[usize],
) -> (HashSet<usize>, HashSet<usize>) {
    let mut inputs = HashSet::default();
    let mut outputs = HashSet::default();
    for line in firm.production_lines() {
        let Some(proc) = factuals.get_process(line.process) else {
            continue;
        };
        for inp in &proc.inputs {
            if inp.good != TIME && !inp.is_optional() && !currencies.contains(&inp.good) {
                inputs.insert(inp.good);
            }
        }
        for out in &proc.outputs {
            if out.good != TIME && !currencies.contains(&out.good) {
                outputs.insert(out.good);
            }
        }
    }
    (inputs, outputs)
}

/// Counts vertical supply links between `buyer` and `target`:
/// - upstream: goods `target` produces that `buyer` uses as required inputs,
/// - downstream: goods `buyer` produces that `target` uses as required inputs.
pub fn vertical_fit(buyer: &Firm, target: &Firm, factuals: &Factuals, currencies: &[usize]) -> usize {
    let (b_in, b_out) = firm_io_goods(buyer, factuals, currencies);
    let (t_in, t_out) = firm_io_goods(target, factuals, currencies);
    let upstream = t_out.iter().filter(|g| b_in.contains(g)).count();
    let downstream = t_in.iter().filter(|g| b_out.contains(g)).count();
    upstream + downstream
}

/// Counts vertical supply links between \`process\` and a firm's input/output goods:
/// - upstream: \`process\` outputs a good the firm uses as a required input,
/// - downstream: \`process\` consumes a good the firm produces.
pub fn process_vertical_links(
    process: &Process,
    firm_inputs: &HashSet<usize>,
    firm_outputs: &HashSet<usize>,
    currencies: &[usize],
) -> usize {
    let upstream = process
        .outputs
        .iter()
        .filter(|o| o.good != TIME && !currencies.contains(&o.good) && firm_inputs.contains(&o.good))
        .count();
    let downstream = process
        .inputs
        .iter()
        .filter(|i| {
            i.good != TIME && !i.is_optional() && !currencies.contains(&i.good) && firm_outputs.contains(&i.good)
        })
        .count();
    upstream + downstream
}

/// Input/output goods of \`firm\`'s production lines, ignoring the line at \`skip\`.
fn firm_io_goods_except(
    firm: &Firm,
    skip: Option<usize>,
    factuals: &Factuals,
    currencies: &[usize],
) -> (HashSet<usize>, HashSet<usize>) {
    if skip.is_none() {
        return firm_io_goods(firm, factuals, currencies);
    }
    let mut probe = firm.clone();
    probe.remove_production_line(skip.unwrap());
    firm_io_goods(&probe, factuals, currencies)
}

/// Oversight-complexity credit a parent gets for a new subsidiary running
/// \`process\`: \`vertical_integration_credit * desired_integration(parent) * links\`,
/// where \`links\` counts vertical supply links between \`process\` and the parent's
/// lines other than \`skip\` (the line being spun off, if any).
pub fn vertical_integration_credit(
    parent: &Firm,
    process: &Process,
    skip: Option<usize>,
    factuals: &Factuals,
    currencies: &[usize],
    cfg: &SubfirmConfig,
) -> f64 {
    let appetite = crate::game::ownership_graph::desired_integration(&parent.personality);
    if appetite <= 0.0 || cfg.vertical_integration_credit <= 0.0 {
        return 0.0;
    }
    let (inputs, outputs) = firm_io_goods_except(parent, skip, factuals, currencies);
    let links = process_vertical_links(process, &inputs, &outputs, currencies);
    cfg.vertical_integration_credit * appetite * links as f64
}

/// Builds deterministic acquisition target profiles for all live non-exempt firms on `market`.
pub fn build_target_profiles(
    factuals: &Factuals,
    market: &Market,
    firms: &HashMap<usize, Firm>,
) -> BTreeMap<usize, FirmTargetProfile> {
    let mut profiles = BTreeMap::new();
    for &id in &market.firms {
        let Some(firm) = firms.get(&id) else {
            continue;
        };
        if firm.is_dead() || is_exempt(firm, market) || firm.is_membership_restricted() {
            continue;
        }
        let sg = share_id(id);
        let bv = blended(&value_share(firm, market, sg));
        let mp = market.price(sg).max(0.0);
        let (inputs, outputs) = firm_io_goods(firm, factuals, &market.currencies);
        profiles.insert(
            id,
            FirmTargetProfile {
                firm_id: id,
                share_good: sg,
                blended_value: bv,
                market_price: mp,
                inputs,
                outputs,
            },
        );
    }
    profiles
}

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
    currencies: &[usize],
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

    // Integrated parents (desired integration high enough to reach the internal-transfer
    // tier at full ownership) prefer spinning off a vertically linked line.
    let appetite = crate::game::ownership_graph::desired_integration(&parent.personality);
    let prefers_vertical = appetite + 1e-12 >= cfg.internal_transfer_min_control;
    let mut best: Option<(usize, f64, usize)> = None;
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
        // Centralized parents value a vertically linked arm (off-market internal supply),
        // credited against its oversight cost.
        let credit = vertical_integration_credit(parent, proc, Some(idx), factuals, currencies, cfg);
        let after_total = new_parent_own + current_ov + (inc_ov - credit).max(0.0);
        let savings = (current_total - after_total) / current_total.max(1e-9);
        if savings >= cfg.spinoff_margin {
            let (inputs, outputs) = firm_io_goods_except(parent, Some(idx), factuals, currencies);
            let links = if prefers_vertical {
                process_vertical_links(proc, &inputs, &outputs, currencies)
            } else {
                0
            };
            let better = best.is_none_or(|(_, best_s, best_links)| {
                links > best_links || (links == best_links && savings > best_s)
            });
            if better {
                best = Some((idx, savings, links));
            }
        }
    }
    best.map(|(idx, savings, _)| (idx, savings))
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
        let mut seen = HashSet::default();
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

    let mut own_complexities: HashMap<usize, f64> = HashMap::default();
    for &id in &ids {
        if let Some(f) = firms.get(&id).filter(|f| !is_exempt(f, market)) {
            own_complexities.insert(id, complexity(f, factuals, None).total);
        }
    }

    let mut to_spinoff: Vec<(usize, usize)> = Vec::new();
    for id in ids {
        let Some(firm) = firms.get_mut(&id).filter(|f| !f.controlled && !is_exempt(f, market) && !f.is_group_firm()) else {
            continue;
        };
        if firm.spinoff_cooldown > 0 {
            firm.spinoff_cooldown = firm.spinoff_cooldown.saturating_sub(1);
            firm.spinoff_streak = 0;
            continue;
        }
        if let Some((line_idx, _)) =
            best_spinoff_candidate(firm, factuals, &market.ownership_graph, &own_complexities, &cfg, &market.currencies)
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
    if is_exempt(parent, market) || parent.settling || parent.direct_found_cooldown > 0 {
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

    // Centralized parents value a vertically linked arm (off-market internal supply),
    // credited against its oversight cost.
    let credit = vertical_integration_credit(parent, &process, None, factuals, &market.currencies, &cfg);
    let sub_delta = (sub_delta - credit).max(0.0);

    // Require subsidiary oversight to strictly beat internal marginal complexity by direct_found_margin.
    if internal_delta <= sub_delta * (1.0 + cfg.direct_found_margin) {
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
    parent.direct_found_cooldown = cfg.direct_found_cooldown_days;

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

    let min_complexity = factuals.config.firm.subfirm.direct_found_min_complexity;
    // Tick down direct-founding cooldowns once per day.
    for &pid in &parent_ids {
        if let Some(parent) = firms.get_mut(&pid) {
            if parent.direct_found_cooldown > 0 {
                parent.direct_found_cooldown = parent.direct_found_cooldown.saturating_sub(1);
            }
        }
    }

    let mut created = Vec::new();
    for pid in parent_ids {
        let Some(parent) = firms.get(&pid) else {
            continue;
        };
        if parent.controlled
            || is_exempt(parent, market)
            || parent.is_group_firm()
            || parent.settling
            || parent.direct_found_cooldown > 0
            || parent.management.fulfillment < min_ful
            || !parent.has_production_lines()
        {
            continue;
        }
        // Only genuinely complex parents offload new lines into a subsidiary.
        if complexity(parent, factuals, None).total < min_complexity {
            continue;
        }
        // Prefer a process that supplies one of the parent's struggling inputs or has strong unmet demand.
        // Centralized parents also weigh vertical supply fit, so integrated arms line up
        // with the parent's own inputs/outputs.
        let appetite = crate::game::ownership_graph::desired_integration(&parent.personality);
        let vertical_weight = factuals.config.firm.subfirm.direct_found_vertical_weight * appetite;
        let (parent_inputs, parent_outputs) = firm_io_goods(parent, factuals, &market.currencies);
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
            let vertical = process_vertical_links(proc, &parent_inputs, &parent_outputs, &market.currencies) as f64;
            let score = (gap + input_short * 2.0 + vertical_weight * vertical) * margin;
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

/// Post-buyout disposition chosen by a controlling acquirer for a distressed target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RescueDisposition {
    /// Target is viable; kept alive as a subsidiary.
    Rescued,
    /// Target is non-viable but vertically integral; lines, books, coin, and goods
    /// are absorbed into the buyer and the empty shell is marked dead.
    Merged,
    /// Target is non-viable and unrelated/unsalvageable; marked dead for liquidation.
    Liquidated,
}

/// Record of one rescue buyout or controlling-parent distressed disposition.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RescueOutcome {
    pub investor_id: usize,
    pub target_id: usize,
    pub shares_issued: f64,
    pub coin_injected: f64,
    pub disposition: RescueDisposition,
}

/// Whether a distressed target firm is structurally non-viable rather than
/// experiencing a brief liquidity crunch.
pub fn is_non_viable(target: &Firm, factuals: &Factuals, market: &Market) -> bool {
    if !target.has_production_lines() {
        return false;
    }
    if target.starve_days >= 2 {
        return true;
    }
    let losing = target.average_margin().is_some_and(|m| m < 0.0);
    if !losing {
        return false;
    }
    if target.starve_days >= 1 {
        return true;
    }
    // Losing firm whose production lines are all unprofitable at current market prices.
    target.production_lines().all(|line| {
        factuals
            .get_process(line.process)
            .is_none_or(|proc| {
                let lv = line_value(proc, Some(market), factuals);
                lv.output <= lv.cost
            })
    })
}

/// Whether `target_id` has any active deposits or unpaid loans at any live bank.
fn has_open_bank_obligations(target_id: usize, firms: &HashMap<usize, Firm>) -> bool {
    let target_actor = crate::game::actor::Actor::Firm(target_id);
    firms.values().any(|f| {
        !f.is_dead()
            && f.bank().is_some_and(|b| {
                b.deposits.get(&target_actor).copied().unwrap_or(0.0) > 1e-9
                    || b.loans.iter().any(|l| l.borrower == target_actor && l.principal > 1e-9)
            })
    })
}

/// Absorbs `target` into `buyer`: moves non-duplicate production lines, per-process
/// books, pending tax, and all coin and non-self goods from `target` into `buyer`,
/// then marks `target` dead so `liquidate_dead_firms` retires its shares cleanly.
///
/// Strictly conserves coin and all goods.
pub fn merge_firm_into_buyer(buyer: &mut Firm, target: &mut Firm) {
    let existing_procs: HashSet<usize> = buyer.production_lines().map(|l| l.process).collect();
    let lines: Vec<ProductionLine> = target.production_lines().cloned().collect();
    target.set_production_lines(Vec::new());

    for line in lines {
        let proc_id = line.process;
        if !existing_procs.contains(&proc_id) {
            buyer.add_production_line(line);
            if let Some(book) = target.line_books.remove(&proc_id) {
                buyer.line_books.insert(proc_id, book);
            }
            if let Some(age) = target.line_age.remove(&proc_id) {
                buyer.line_age.insert(proc_id, age);
            }
            if let Some(idle) = target.line_idle_days.remove(&proc_id) {
                buyer.line_idle_days.insert(proc_id, idle);
            }
            if let Some(loss) = target.line_loss_days.remove(&proc_id) {
                buyer.line_loss_days.insert(proc_id, loss);
            }
        } else if let Some(existing) = buyer.production_lines_mut().find(|l| l.process == proc_id) {
            match (existing.target, line.target) {
                (Some(a), Some(b)) => existing.target = Some(a + b),
                (None, _) | (_, None) => existing.target = None,
            }
        }
    }

    // Transfer all coin and non-self goods (including any 3rd-party shares) to buyer.
    let self_share = share_id(target.id);
    let mut goods: Vec<usize> = target.property.keys().copied().collect();
    goods.sort_unstable();
    for good in goods {
        if good == self_share {
            continue;
        }
        let qty = target.holding(good);
        if qty > 0.0 {
            let moved = target.release_good(good, qty);
            if moved > 0.0 {
                buyer.receive_good(good, moved);
            }
        }
    }

    if target.pending_tax > 0.0 {
        buyer.pending_tax += target.pending_tax;
        target.pending_tax = 0.0;
    }
    crate::game::econ_module::merge_bank_books(target, buyer);
    target.dead = true;
}

/// Daily pass for throttled capital-injection rescue buyouts with post-buyout
/// merge-or-liquidate disposition for non-viable targets.
///
/// - Enforces per-buyer and per-target cooldowns (`rescue_cooldown_days`).
/// - Scores distressed targets by vertical supply fit and valuation discount
///   rather than picking the lowest id.
/// - When a controlling buyer (`stake >= 0.50`) acquires or already controls a
///   non-viable distressed target:
///   - **Merge/absorb** if vertically integral (`vertical_fit > 0`) and bank-clear.
///   - **Liquidate** if unrelated or unsalvageable, winding down instead of
///     propping up a zombie shell.
///
/// Strictly conserves coin and goods.
pub fn run_rescue_buyouts(
    factuals: &mut Factuals,
    market: &Market,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<RescueOutcome> {
    let Some(coin) = market.principal() else {
        return Vec::new();
    };
    let cfg = factuals.config.firm.subfirm.clone();
    let mut ids: Vec<usize> = market.firms.iter().copied().collect();
    ids.sort_unstable();

    // Tick down rescue cooldowns once per day.
    for &id in &ids {
        if let Some(f) = firms.get_mut(&id) {
            if f.rescue_cooldown > 0 {
                f.rescue_cooldown = f.rescue_cooldown.saturating_sub(1);
            }
        }
    }

    let distressed: Vec<usize> = ids
        .iter()
        .copied()
        .filter(|id| {
            firms.get(id).is_some_and(|f| {
                f.rescue_cooldown == 0 && !f.is_bank() && !f.is_membership_restricted() && is_distressed(f, market, &cfg)
            })
        })
        .collect();
    if distressed.is_empty() {
        return Vec::new();
    }

    let tie_key = |buyer_id: usize, target_id: usize| -> u64 {
        let mut z = (buyer_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (target_id as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 30)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };

    let mut results = Vec::new();
    let mut handled: HashSet<usize> = HashSet::default();

    for investor_id in ids {
        if handled.len() == distressed.len() {
            break;
        }
        let Some(inv) = firms.get(&investor_id) else {
            continue;
        };
        if inv.controlled
            || is_exempt(inv, market)
            || inv.is_dead()
            || inv.is_group_firm()
            || inv.rescue_cooldown > 0
            || is_distressed(inv, market, &cfg)
        {
            continue;
        }
        if inv.personality.aggression < -0.2 {
            continue;
        }

        // First: if this firm already holds controlling stake (>= 0.50) in a non-viable
        // distressed subsidiary, dispose of it directly (merge or liquidate) without
        // throwing additional rescue cash at a zombie shell.
        let controlled_non_viable = distressed.iter().copied().find(|&tid| {
            tid != investor_id
                && !handled.contains(&tid)
                && market.ownership_graph.stake(crate::game::actor::Actor::Firm(investor_id), tid) >= 0.50
                && firms.get(&tid).is_some_and(|t| is_non_viable(t, factuals, market))
        });
        if let Some(target_id) = controlled_non_viable {
            let bank_busy = has_open_bank_obligations(target_id, firms);
            let mut investor = firms.remove(&investor_id).unwrap();
            let mut target = firms.remove(&target_id).unwrap();
            let vfit = vertical_fit(&investor, &target, factuals, &market.currencies);
            let disposition = if vfit > 0 && !bank_busy {
                merge_firm_into_buyer(&mut investor, &mut target);
                RescueDisposition::Merged
            } else {
                target.dead = true;
                RescueDisposition::Liquidated
            };
            investor.rescue_cooldown = cfg.rescue_cooldown_days;
            target.rescue_cooldown = cfg.rescue_cooldown_days;
            handled.insert(target_id);
            results.push(RescueOutcome {
                investor_id,
                target_id,
                shares_issued: 0.0,
                coin_injected: 0.0,
                disposition,
            });
            firms.insert(investor_id, investor);
            firms.insert(target_id, target);
            crate::game::membership::cap_restricted_shares_after_merge(investor_id, firms);
            continue;
        }

        let keep = inv.reserve_target + inv.line_fund + inv.plan.fund + inv.econ_reserve_need(market, factuals);
        let spare = (inv.holding(coin) - keep).max(0.0);
        let max_spend = spare * cfg.rescue_max_cash_share;
        if max_spend < 1.0 {
            continue;
        }

        // Score eligible distressed targets by vertical supply fit + valuation discount.
        let mut best_target: Option<(usize, f64, u64)> = None;
        for &tid in &distressed {
            if tid == investor_id || handled.contains(&tid) {
                continue;
            }
            if market.ownership_graph.stake(crate::game::actor::Actor::Firm(investor_id), tid) >= 0.67 {
                continue;
            }
            let target = &firms[&tid];
            let vfit = vertical_fit(inv, target, factuals, &market.currencies);
            let non_viable = is_non_viable(target, factuals, market);
            // Skip spending fresh cash on non-viable unrelated targets unless they have
            // meaningful asset value (cash + stock) worth stripping.
            if non_viable && vfit == 0 {
                let sg = share_id(tid);
                let bv = blended(&value_share(target, market, sg));
                if bv <= 1.0 {
                    continue;
                }
            }
            let sg = share_id(tid);
            let bv = blended(&value_share(target, market, sg));
            let mp = market.price(sg).max(1.0);
            let val_discount = ((bv - mp) / mp).clamp(-1.0, 3.0);
            let score = vfit as f64 * 1.5 + val_discount - if non_viable { 0.5 } else { 0.0 };
            let tk = tie_key(investor_id, tid);
            let better = match best_target {
                None => true,
                Some((_, bs, btk)) => score > bs + 1e-9 || ((score - bs).abs() <= 1e-9 && tk > btk),
            };
            if better {
                best_target = Some((tid, score, tk));
            }
        }
        let Some((target_id, _, _)) = best_target else {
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

        let bank_busy = has_open_bank_obligations(target_id, firms);
        let mut investor = firms.remove(&investor_id).unwrap();
        let mut target = firms.remove(&target_id).unwrap();
        let non_viable = is_non_viable(&target, factuals, market);
        let (issued, paid) = issue_for_capital(factuals, &mut target, &mut investor, coin, capital, share_price);
        if issued >= 1.0 && paid > 0.0 {
            let sg = share_id(target_id);
            let new_stake = if target.shares_outstanding > 1e-9 {
                investor.holding(sg) / target.shares_outstanding
            } else {
                0.0
            };
            let disposition = if non_viable && new_stake + 1e-9 >= 0.50 {
                let vfit = vertical_fit(&investor, &target, factuals, &market.currencies);
                if vfit > 0 && !bank_busy {
                    merge_firm_into_buyer(&mut investor, &mut target);
                    RescueDisposition::Merged
                } else {
                    target.dead = true;
                    RescueDisposition::Liquidated
                }
            } else {
                target.starve_days = 0;
                RescueDisposition::Rescued
            };
            investor.rescue_cooldown = cfg.rescue_cooldown_days;
            target.rescue_cooldown = cfg.rescue_cooldown_days;
            handled.insert(target_id);
            results.push(RescueOutcome {
                investor_id,
                target_id,
                shares_issued: issued,
                coin_injected: paid,
                disposition,
            });
        }
        firms.insert(investor_id, investor);
        firms.insert(target_id, target);
            crate::game::membership::cap_restricted_shares_after_merge(investor_id, firms);
    }

    results
}


/// Integrated parent bailouts: when a child firm is starving or short of
/// runway and a live parent has `effective_control >= cfg.bailout_control_threshold`,
/// the parent transfers spare coin (above its reserve, capped by
/// `bailout_max_cash_share` scaled by aggression) to keep the child alive.
///
/// Strictly conserves coin. Returns `Vec<(parent_id, child_id, amount)>`.
pub fn run_integrated_bailouts(
    factuals: &Factuals,
    market: &Market,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<(usize, usize, f64)> {
    let Some(coin) = market.principal() else {
        return Vec::new();
    };
    let cfg = &factuals.config.firm.subfirm;
    let mut child_ids: Vec<usize> = market.firms.iter().copied().collect();
    child_ids.sort_unstable();

    let mut transfers = Vec::new();
    for child_id in child_ids {
        let needed = {
            let Some(child) = firms.get(&child_id) else {
                continue;
            };
            if is_exempt(child, market) || child.is_dead() || child.is_group_firm() {
                continue;
            }
            let day_cost = child.day_cost().unwrap_or(0.0);
            let cash = child.holding(coin);
            let short = child.starve_days >= 1 || (day_cost > 1e-9 && cash < day_cost * 2.0);
            if !short {
                continue;
            }
            (day_cost.max(1.0) * 3.0 - cash).max(day_cost.max(1.0))
        };

        // Rank live parents by effective_control descending, tie-break lowest parent id.
        let mut parents: Vec<(usize, f64)> = market
            .ownership_graph
            .parents_of(child_id)
            .into_iter()
            .filter(|&(_, _, ctrl)| ctrl + 1e-12 >= cfg.bailout_control_threshold)
            .map(|(pid, _, ctrl)| (pid, ctrl))
            .collect();
        parents.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });

        let mut remaining = needed;
        for (parent_id, _ctrl) in parents {
            if remaining <= 1e-9 || parent_id == child_id {
                break;
            }
            let can_give = {
                let Some(parent) = firms.get(&parent_id) else {
                    continue;
                };
                if is_exempt(parent, market) || parent.is_dead() || parent.is_group_firm() {
                    continue;
                }
                let keep = parent.reserve_target
                    + parent.line_fund
                    + parent.plan.fund
                    + parent.econ_reserve_need(market, factuals);
                let spare = (parent.holding(coin) - keep).max(0.0);
                let agg_factor = 0.5 + 0.5 * ((parent.personality.aggression.clamp(-1.0, 1.0) + 1.0) * 0.5);
                (spare * cfg.bailout_max_cash_share * agg_factor).min(spare)
            };
            let give = remaining.min(can_give);
            if give <= 1e-9 {
                continue;
            }
            let mut parent = firms.remove(&parent_id).unwrap();
            let mut child = firms.remove(&child_id).unwrap();
            let moved = parent.release_good(coin, give);
            if moved > 0.0 {
                child.receive_good(coin, moved);
                child.starve_days = 0;
                remaining = (remaining - moved).max(0.0);
                transfers.push((parent_id, child_id, moved));
            }
            firms.insert(parent_id, parent);
            firms.insert(child_id, child);
        }
    }
    transfers
}

/// Computes a dying parent firm's total uncovered losses (unpaid bank deposits
/// if the parent is a bank, unpaid bank loans owed to live banks, pending tax,
/// and closing operating shortfall beyond the parent's own coin).
pub fn parent_uncovered_loss(
    parent_id: usize,
    coin: usize,
    firms: &HashMap<usize, Firm>,
) -> f64 {
    let Some(parent) = firms.get(&parent_id) else {
        return 0.0;
    };
    let parent_actor = crate::game::actor::Actor::Firm(parent_id);
    let mut liabilities = 0.0;

    // 1. Depositor obligations if parent is a bank.
    if let Some(bank) = parent.bank() {
        liabilities += bank.total_deposits().max(0.0);
    }

    // 2. Loans owed by parent to live banks (net of parent's deposits at those banks).
    let mut bank_ids: Vec<usize> = firms
        .iter()
        .filter(|(bid, f)| **bid != parent_id && !f.is_dead() && f.is_bank())
        .map(|(&bid, _)| bid)
        .collect();
    bank_ids.sort_unstable();
    let mut recoverable_deposits = 0.0;
    for bid in bank_ids {
        if let Some(bank) = firms.get(&bid).and_then(|f| f.bank()) {
            recoverable_deposits += bank.deposits.get(&parent_actor).copied().unwrap_or(0.0).max(0.0);
            for loan in &bank.loans {
                if loan.borrower == parent_actor {
                    liabilities += loan.principal.max(0.0);
                }
            }
        }
    }

    // 3. Closing operating shortfall and pending tax.
    let b = &parent.budget;
    let op_shortfall = (b.input_cost + b.rot_cost + b.depreciation + b.wage - b.sold_value - b.dividend_income).max(0.0);
    liabilities += op_shortfall + parent.pending_tax.max(0.0);

    let parent_cash = parent.holding(coin).max(0.0) + recoverable_deposits;
    (liabilities - parent_cash).max(0.0)
}

/// Transfers a dying parent's uncovered losses onto its highly integrated live
/// children (`effective_control >= cfg.liability_control_threshold`), in
/// proportion to `effective_control * stake`.
///
/// Low-control children keep strict limited liability (untouched).
/// Coin moves strictly `child -> parent` (before parent settles creditors/estate),
/// conserving coin. If an integrated child cannot bear its full share and is
/// drained of coin, it is marked `dead = true` so it collapses with its parent.
///
/// Returns `Vec<(child_id, coin_pulled, child_collapsed)>`.
pub fn absorb_parent_collapse_losses(
    parent_id: usize,
    coin: usize,
    factuals: &Factuals,
    firms: &mut HashMap<usize, Firm>,
) -> Vec<(usize, f64, bool)> {
    let cfg = &factuals.config.firm.subfirm;
    let uncovered = parent_uncovered_loss(parent_id, coin, firms);
    if uncovered <= 1e-9 {
        return Vec::new();
    }
    let Some(parent_personality) = firms.get(&parent_id).filter(|f| !f.is_group_firm()).map(|f| f.personality) else {
        return Vec::new();
    };

    // Find live children where parent holds shares and effective_control >= threshold.
    let mut live_ids: Vec<usize> = firms
        .iter()
        .filter(|(id, f)| **id != parent_id && !f.is_dead() && !f.is_foreign_trader() && !f.is_group_firm())
        .map(|(&id, _)| id)
        .collect();
    live_ids.sort_unstable();

    let mut weighted_children: Vec<(usize, f64)> = Vec::new();
    for cid in live_ids {
        let sg = share_id(cid);
        let parent_shares = firms.get(&parent_id).map(|p| p.holding(sg)).unwrap_or(0.0);
        if parent_shares <= 1e-9 {
            continue;
        }
        let total_out = firms[&cid].shares_outstanding.max(parent_shares).max(1.0);
        let stake = (parent_shares / total_out).clamp(0.0, 1.0);
        let ctrl = compute_effective_control(stake, &parent_personality);
        if ctrl + 1e-12 >= cfg.liability_control_threshold {
            let w = ctrl * stake;
            if w > 1e-12 {
                weighted_children.push((cid, w));
            }
        }
    }

    let total_w: f64 = weighted_children.iter().map(|(_, w)| *w).sum();
    if total_w <= 1e-12 {
        return Vec::new();
    }

    let mut outcomes = Vec::new();
    for (cid, w) in weighted_children {
        let obligation = uncovered * (w / total_w);
        if obligation <= 1e-9 {
            continue;
        }
        let mut child = firms.remove(&cid).unwrap();
        let pulled = child.release_good(coin, obligation);
        let short = pulled + 1e-6 < obligation;
        let drained = child.holding(coin) <= 1e-6;
        let collapsed = short && drained;
        if collapsed {
            child.dead = true;
        }
        firms.insert(cid, child);
        if pulled > 0.0 {
            if let Some(parent) = firms.get_mut(&parent_id) {
                parent.receive_good(coin, pulled);
            }
        }
        outcomes.push((cid, pulled, collapsed));
    }
    outcomes
}

/// Orders a set of dying firm ids so that parents are liquidated BEFORE their
/// dying children (topological sort by share holdings, tie-breaking by lowest id).
///
/// This guarantees that when a parent and child die on the same day, the parent's
/// shares of the child pass up to the parent's live holders first, and then the
/// child's liquidation pays those live holders instead of losing goods to a dead firm.
pub fn liquidation_order(dead_ids: &[usize], firms: &HashMap<usize, Firm>) -> Vec<usize> {
    let dead_set: HashSet<usize> = dead_ids.iter().copied().collect();
    let mut in_degree: HashMap<usize, usize> = dead_ids.iter().map(|&id| (id, 0)).collect();
    let mut edges: HashMap<usize, Vec<usize>> = HashMap::default();

    for &parent_id in dead_ids {
        let Some(parent) = firms.get(&parent_id) else {
            continue;
        };
        for &child_id in dead_ids {
            if child_id == parent_id {
                continue;
            }
            if parent.holding(share_id(child_id)) > 1e-9 {
                edges.entry(parent_id).or_default().push(child_id);
                *in_degree.entry(child_id).or_insert(0) += 1;
            }
        }
    }

    let mut ready: std::collections::BTreeSet<usize> = in_degree
        .iter()
        .filter(|&(_, &deg)| deg == 0)
        .map(|(&id, _)| id)
        .collect();
    let mut order = Vec::with_capacity(dead_ids.len());

    while let Some(u) = ready.pop_first() {
        order.push(u);
        if let Some(children) = edges.get(&u) {
            for &v in children {
                if let Some(deg) = in_degree.get_mut(&v) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        ready.insert(v);
                    }
                }
            }
        }
    }

    // Any remaining nodes belong to a dead ownership cycle: append in ascending id order.
    if order.len() < dead_set.len() {
        let seen: HashSet<usize> = order.iter().copied().collect();
        let mut rest: Vec<usize> = dead_ids.iter().copied().filter(|id| !seen.contains(id)).collect();
        rest.sort_unstable();
        order.extend(rest);
    }
    order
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
        let out = done[0];
        assert_eq!((out.investor_id, out.target_id), (1, 2));
        assert_eq!(out.disposition, RescueDisposition::Rescued);
        assert!(out.shares_issued >= 1.0);
        assert!(out.coin_injected > 0.0);
        assert_eq!(firms[&2].starve_days, 0);
        assert_eq!(firms[&1].holding(share_id(2)), out.shares_issued);
        assert!(firms[&1].rescue_cooldown > 0);
        assert!(firms[&2].rescue_cooldown > 0);
        assert!(((firms[&1].holding(1) + firms[&2].holding(1)) - before_coin).abs() < 1e-9);
    }

    fn vertical_world() -> (Factuals, Market) {
        let (mut factuals, market) = world_with_two_unrelated_processes();
        // Process 30: planks (3) -> iron (5). Sawmill (10) outputs planks, so it is
        // vertically upstream of a carpentry line; smelter (20) is unrelated to it.
        let mut p30 = Process::new(30, "carpentry", 0);
        p30.inputs.push(ProcessInput::new(3, 1.0, false, InputType::Destroyed, false));
        p30.outputs.push(ProcessOutput { good: 5, amount: 1.0, fixed: false });
        factuals.processes.insert(30, p30);
        (factuals, market)
    }

    fn line(process: usize, target: f64) -> ProductionLine {
        ProductionLine { process, target: Some(target), inputs: vec![], attempted: target, completed: target }
    }

    #[test]
    fn centralized_parent_spinoff_prefers_vertical_line_via_integration_credit() {
        let (mut factuals, mut market) = vertical_world();
        factuals.config.firm.subfirm.spinoff_min_complexity = 20.0;
        let build = |centralization: f64| {
            let mut parent = Firm::new(1, "Parent".into());
            parent.personality.centralization = centralization;
            // Primary carpentry line, a larger unrelated smelter line, a smaller vertical sawmill line.
            parent.add_production_line(line(30, 400.0));
            parent.add_production_line(line(20, 300.0));
            parent.add_production_line(line(10, 150.0));
            parent
        };
        let pick = |factuals: &Factuals, market: &Market, parent: &Firm| {
            let mut own = HashMap::default();
            own.insert(1, complexity(parent, factuals, None).total);
            best_spinoff_candidate(parent, factuals, &market.ownership_graph, &own, &factuals.config.firm.subfirm, &market.currencies)
        };

        let centralized = build(1.0);
        let sawmill = factuals.get_process(10).unwrap().clone();
        let credit = vertical_integration_credit(&centralized, &sawmill, Some(2), &factuals, &market.currencies, &factuals.config.firm.subfirm);
        assert!(credit > 0.0, "vertical sawmill line earns integration credit for a centralized parent");
        let smelter = factuals.get_process(20).unwrap().clone();
        assert_eq!(
            vertical_integration_credit(&centralized, &smelter, Some(1), &factuals, &market.currencies, &factuals.config.firm.subfirm),
            0.0,
            "unrelated smelter line earns no credit"
        );
        let decentralized = build(-1.0);
        assert_eq!(
            vertical_integration_credit(&decentralized, &sawmill, Some(2), &factuals, &market.currencies, &factuals.config.firm.subfirm),
            0.0,
            "fully decentralized parent earns no integration credit"
        );

        let (c_idx, _) = pick(&factuals, &market, &centralized).expect("centralized parent finds a spin-off");
        assert_eq!(c_idx, 2, "centralized parent spins off the vertical sawmill line");
        if let Some((d_idx, _)) = pick(&factuals, &market, &decentralized) {
            assert_eq!(d_idx, 1, "without integration credit the larger unrelated line wins on complexity savings");
        }

        // Executing the spin-off yields a 100%-owned vertical arm with integrated control.
        market.firms.insert(1);
        let mut firms: HashMap<usize, Firm> = [(1, centralized)].into_iter().collect();
        let child = execute_spinoff(1, c_idx, 7, &mut factuals, &mut market, &mut firms).expect("spinoff");
        assert_eq!(firms[&child].production_line_at(0).process, 10);
        let graph = OwnershipGraph::build_from_maps(&market, &HashMap::default(), &firms);
        let ctrl = graph.effective_control.get(&(1, child)).copied().unwrap_or(0.0);
        assert!(
            ctrl + 1e-12 >= factuals.config.firm.subfirm.internal_transfer_min_control,
            "centralized parent's spun-off vertical arm is integrated (ctrl {ctrl})"
        );
        assert!(vertical_fit(&firms[&1], &firms[&child], &factuals, &market.currencies) > 0);
    }

    #[test]
    fn centralized_parent_direct_founding_prefers_vertical_supplier() {
        let (mut factuals, mut market) = vertical_world();
        factuals.config.firm.subfirm.oversight_base_cost = 4.0;
        factuals.config.firm.found_target = 25.0;
        let build = |centralization: f64| {
            let mut parent = Firm::new(1, "Carpenter".into());
            parent.personality.centralization = centralization;
            parent.property.insert(1, FirmPRow::new().with_quantity(20_000.0));
            parent.add_production_line(line(30, 300.0));
            parent
        };
        // Make the unrelated smelter clearly the best by margin/demand so only the
        // vertical preference can steer a centralized parent to the sawmill.
        market.set_amv(5, 40.0);

        market.firms.insert(1);
        let mut firms: HashMap<usize, Firm> = [(1, build(1.0))].into_iter().collect();
        let created = run_direct_subfirm_founding(3, &mut factuals, &mut market, &mut firms);
        assert_eq!(created.len(), 1, "centralized parent directly founds a subsidiary");
        let child = created[0];
        assert_eq!(firms[&child].production_line_at(0).process, 10, "centralized parent founds its vertical plank supplier");
        let graph = OwnershipGraph::build_from_maps(&market, &HashMap::default(), &firms);
        let ctrl = graph.effective_control.get(&(1, child)).copied().unwrap_or(0.0);
        assert!(ctrl + 1e-12 >= factuals.config.firm.subfirm.internal_transfer_min_control, "ctrl {ctrl}");

        let mut firms2: HashMap<usize, Firm> = [(1, build(-1.0))].into_iter().collect();
        let created2 = run_direct_subfirm_founding(3, &mut factuals, &mut market, &mut firms2);
        if let Some(&child2) = created2.first() {
            assert_eq!(firms2[&child2].production_line_at(0).process, 20, "decentralized parent follows plain demand/margin scoring");
        }
    }

    #[test]
    fn direct_founding_respects_cooldown_and_complexity_bar() {
        let (mut factuals, mut market) = world_with_two_unrelated_processes();
        factuals.config.firm.subfirm.oversight_base_cost = 4.0;
        factuals.config.firm.subfirm.direct_found_cooldown_days = 15;
        factuals.config.firm.found_target = 25.0;
        let mut parent = Firm::new(1, "RichParent".into());
        parent.personality.centralization = -0.5;
        parent.property.insert(1, FirmPRow::new().with_quantity(10_000.0));
        parent.add_production_line(ProductionLine {
            process: 10,
            target: Some(300.0),
            inputs: vec![],
            attempted: 300.0,
            completed: 300.0,
        });
        market.firms.insert(1);
        let mut firms: HashMap<usize, Firm> = [(1, parent)].into_iter().collect();

        let first = direct_found_subfirm(1, 20, 5, &mut factuals, &mut market, &mut firms);
        assert!(first.is_some());
        assert_eq!(firms[&1].direct_found_cooldown, 15);
        // Immediate second attempt is blocked by cooldown.
        assert!(direct_found_subfirm(1, 20, 6, &mut factuals, &mut market, &mut firms).is_none());
    }

    #[test]
    fn rescue_buyout_merges_non_viable_vertical_target_conserving_coin_and_goods() {
        let (mut factuals, mut market) = world_with_two_unrelated_processes();
        // Add a downstream process 30 that consumes planks (good 3) to make iron (good 5),
        // making sawmill (process 10, outputs planks) vertically upstream of buyer!
        let mut p30 = Process::new(30, "carpentry", 0);
        p30.inputs.push(ProcessInput::new(3, 1.0, false, InputType::Destroyed, false));
        p30.outputs.push(ProcessOutput { good: 5, amount: 1.0, fixed: false });
        factuals.processes.insert(30, p30);

        let mut buyer = Firm::new(1, "CarpentryBuyer".into());
        buyer.personality.aggression = 0.6;
        buyer.property.insert(1, FirmPRow::new().with_quantity(3000.0));
        buyer.add_production_line(ProductionLine {
            process: 30,
            target: Some(10.0),
            inputs: vec![],
            attempted: 10.0,
            completed: 10.0,
        });

        let mut target = Firm::new(2, "FailingSawmill".into());
        target.starve_days = 3; // non-viable
        target.shares_outstanding = 1.0;
        target.property.insert(1, FirmPRow::new().with_quantity(15.0));
        target.property.insert(2, FirmPRow::new().with_quantity(40.0)); // wood inventory
        target.property.insert(share_id(2), FirmPRow::new().with_quantity(9.0));
        target.add_production_line(ProductionLine {
            process: 10,
            target: Some(5.0),
            inputs: vec![],
            attempted: 5.0,
            completed: 5.0,
        });
        target.line_age.insert(10, 22);

        market.firms.insert(1);
        market.firms.insert(2);
        let mut firms: HashMap<usize, Firm> = [(1, buyer), (2, target)].into_iter().collect();
        let before_coin = firms[&1].holding(1) + firms[&2].holding(1);
        let before_wood = firms[&1].holding(2) + firms[&2].holding(2);

        let done = run_rescue_buyouts(&mut factuals, &market, &mut firms);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].disposition, RescueDisposition::Merged);
        assert!(firms[&2].is_dead(), "merged shell must be marked dead");
        assert_eq!(firms[&1].production_line_count(), 2, "buyer absorbed sawmill line");
        assert_eq!(firms[&1].line_age.get(&10), Some(&22), "per-process state transferred");
        // Strict coin and good conservation.
        let after_coin = firms[&1].holding(1) + firms[&2].holding(1);
        let after_wood = firms[&1].holding(2) + firms[&2].holding(2);
        assert!((after_coin - before_coin).abs() < 1e-9);
        assert!((after_wood - before_wood).abs() < 1e-9);
        assert!((firms[&1].holding(2) - 40.0).abs() < 1e-9);
    }

    #[test]
    fn rescue_buyout_liquidates_non_viable_unrelated_target_conserving_coin_and_goods() {
        let (mut factuals, mut market) = world_with_two_unrelated_processes();
        let mut buyer = Firm::new(1, "SawmillBuyer".into());
        buyer.personality.aggression = 0.6;
        buyer.property.insert(1, FirmPRow::new().with_quantity(3000.0));
        buyer.add_production_line(ProductionLine {
            process: 10,
            target: Some(10.0),
            inputs: vec![],
            attempted: 10.0,
            completed: 10.0,
        });

        // Unrelated smelter (process 20) that is non-viable but has positive asset value.
        let mut target = Firm::new(2, "FailingSmelter".into());
        target.starve_days = 3;
        target.shares_outstanding = 1.0;
        target.property.insert(1, FirmPRow::new().with_quantity(20.0));
        target.property.insert(4, FirmPRow::new().with_quantity(50.0)); // ore
        target.property.insert(share_id(2), FirmPRow::new().with_quantity(9.0));
        target.add_production_line(ProductionLine {
            process: 20,
            target: Some(5.0),
            inputs: vec![],
            attempted: 5.0,
            completed: 5.0,
        });

        let mut pop = crate::game::pop::Pop::new(1);
        pop.property.insert(share_id(2), crate::game::pop_property::PopPRow::new(1.0));
        let mut pops: HashMap<usize, crate::game::pop::Pop> = [(1, pop)].into_iter().collect();

        market.firms.insert(1);
        market.firms.insert(2);
        let mut firms: HashMap<usize, Firm> = [(1, buyer), (2, target)].into_iter().collect();
        let before_coin = firms[&1].holding(1) + firms[&2].holding(1) + pops[&1].holding(1);
        let before_ore = firms[&1].holding(4) + firms[&2].holding(4) + pops[&1].holding(4);

        let done = run_rescue_buyouts(&mut factuals, &market, &mut firms);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].disposition, RescueDisposition::Liquidated);
        assert!(firms[&2].is_dead(), "non-viable unrelated target must be marked dead for liquidation");
        assert_eq!(firms[&1].production_line_count(), 1, "buyer did not absorb unrelated line");

        // Liquidate dead target and verify strict coin & ore conservation across buyer + pop.
        let mut dead_target = firms.remove(&2).unwrap();
        let left = crate::game::share::liquidate(&mut dead_target, &market, &mut pops, &mut firms, None);
        assert!(left.is_empty());
        let after_coin = firms[&1].holding(1) + pops[&1].holding(1);
        let after_ore = firms[&1].holding(4) + pops[&1].holding(4);
        assert!((after_coin - before_coin).abs() < 1e-9);
        assert!((after_ore - before_ore).abs() < 1e-9);
    }

    #[test]
    fn acquire_target_prefers_higher_value_and_vertical_fit_over_lowest_id() {
        let (mut factuals, mut market) = world_with_two_unrelated_processes();
        // Process 30 consumes planks (3) -> iron (5), so sawmill (process 10, outputs planks)
        // is vertically upstream of buyer!
        let mut p30 = Process::new(30, "carpentry", 0);
        p30.inputs.push(ProcessInput::new(3, 1.0, false, InputType::Destroyed, false));
        p30.outputs.push(ProcessOutput { good: 5, amount: 1.0, fixed: false });
        factuals.processes.insert(30, p30);

        let mut buyer = Firm::new(1, "Buyer".into());
        buyer.add_production_line(ProductionLine {
            process: 30,
            target: Some(10.0),
            inputs: vec![],
            attempted: 10.0,
            completed: 10.0,
        });

        // Lower-ID unrelated firm (id 2): smelter, overpriced shares.
        let mut unrelated = Firm::new(2, "Unrelated".into());
        unrelated.shares_outstanding = 10.0;
        unrelated.property.insert(1, FirmPRow::new().with_quantity(10.0));
        unrelated.add_production_line(ProductionLine {
            process: 20,
            target: Some(5.0),
            inputs: vec![],
            attempted: 5.0,
            completed: 5.0,
        });

        // Higher-ID vertically related & undervalued firm (id 5): sawmill!
        let mut supplier = Firm::new(5, "Supplier".into());
        supplier.shares_outstanding = 10.0;
        supplier.property.insert(1, FirmPRow::new().with_quantity(500.0));
        supplier.add_production_line(ProductionLine {
            process: 10,
            target: Some(10.0),
            inputs: vec![],
            attempted: 10.0,
            completed: 10.0,
        });

        market.firms.insert(1);
        market.firms.insert(2);
        market.firms.insert(5);
        market.set_amv(share_id(2), 50.0);
        market.set_amv(share_id(5), 20.0);
        let firms: HashMap<usize, Firm> = [(1, buyer.clone()), (2, unrelated), (5, supplier)].into_iter().collect();
        market.target_profiles = build_target_profiles(&factuals, &market, &firms);

        let picked = buyer.pick_acquire_target(&factuals, Some(&market));
        assert_eq!(picked, Some(5), "Acquire must prefer higher-value / vertically related target over lowest id");
    }

    #[test]
    fn integrated_parent_bails_out_starving_child_conserving_coin() {
        let (factuals, mut market) = world_with_two_unrelated_processes();
        let mut parent = Firm::new(1, "Parent".into());
        parent.personality.centralization = 1.0; // ctrl = 1.0 >= 0.60
        parent.personality.aggression = 1.0;
        parent.property.insert(1, FirmPRow::new().with_quantity(1000.0));
        parent.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));

        let mut child = Firm::new(2, "Child".into());
        child.starve_days = 2;
        child.shares_outstanding = 10.0;
        child.property.insert(1, FirmPRow::new().with_quantity(0.0));
        child.costs.push(20.0);

        market.firms.insert(1);
        market.firms.insert(2);
        let mut firms: HashMap<usize, Firm> = [(1, parent), (2, child)].into_iter().collect();
        market.ownership_graph = OwnershipGraph::build_from_maps(&market, &HashMap::default(), &firms);

        let before = firms[&1].holding(1) + firms[&2].holding(1);
        let moved = run_integrated_bailouts(&factuals, &market, &mut firms);
        assert_eq!(moved.len(), 1);
        assert!(firms[&2].holding(1) > 0.0);
        assert_eq!(firms[&2].starve_days, 0);
        assert!(((firms[&1].holding(1) + firms[&2].holding(1)) - before).abs() < 1e-9);
    }

    #[test]
    fn parent_collapse_absorbs_losses_from_integrated_child_but_spares_low_control_child() {
        let (factuals, _market) = world_with_two_unrelated_processes();
        // Dying parent has 100 uncovered operating shortfall (input_cost 100, cash 0).
        let mut parent = Firm::new(1, "DyingParent".into());
        parent.dead = true;
        parent.personality.centralization = 1.0;
        parent.budget.input_cost = 100.0;
        parent.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0)); // 100% -> ctrl 1.0
        parent.property.insert(share_id(3), FirmPRow::new().with_quantity(3.0));  // 30% -> cap 0.167 < 0.60

        let mut int_child = Firm::new(2, "IntegratedChild".into());
        int_child.shares_outstanding = 10.0;
        int_child.property.insert(1, FirmPRow::new().with_quantity(40.0)); // less than 100 -> collapses!

        let mut low_child = Firm::new(3, "LowControlChild".into());
        low_child.shares_outstanding = 10.0;
        low_child.property.insert(1, FirmPRow::new().with_quantity(200.0));

        let mut firms: HashMap<usize, Firm> = [(1, parent), (2, int_child), (3, low_child)].into_iter().collect();
        let before = firms[&1].holding(1) + firms[&2].holding(1) + firms[&3].holding(1);

        let res = absorb_parent_collapse_losses(1, 1, &factuals, &mut firms);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].0, 2);
        assert!((res[0].1 - 40.0).abs() < 1e-9);
        assert!(res[0].2, "drained integrated child should collapse");
        assert!(firms[&2].is_dead());
        assert!(!firms[&3].is_dead(), "low-control child keeps strict limited liability");
        assert_eq!(firms[&3].holding(1), 200.0);
        assert!((firms[&1].holding(1) - 40.0).abs() < 1e-9);
        let after = firms[&1].holding(1) + firms[&2].holding(1) + firms[&3].holding(1);
        assert!((after - before).abs() < 1e-9);
    }

    #[test]
    fn same_day_parent_and_child_liquidation_orders_parent_first_with_zero_loss() {
        let (_factuals, market) = world_with_two_unrelated_processes();
        let mut pop = crate::game::pop::Pop::new(1);
        pop.property.insert(1, crate::game::pop_property::PopPRow::new(0.0));
        pop.property.insert(share_id(10), crate::game::pop_property::PopPRow::new(10.0));

        // Intentionally give child a LOWER id (2) than parent (10) to verify topological order beats id order!
        let mut parent = Firm::new(10, "Parent".into());
        parent.dead = true;
        parent.shares_outstanding = 10.0;
        parent.property.insert(1, FirmPRow::new().with_quantity(50.0));
        parent.property.insert(share_id(2), FirmPRow::new().with_quantity(10.0));

        let mut child = Firm::new(2, "Child".into());
        child.dead = true;
        child.shares_outstanding = 10.0;
        child.property.insert(1, FirmPRow::new().with_quantity(75.0));

        let mut pops: HashMap<usize, crate::game::pop::Pop> = [(1, pop)].into_iter().collect();
        let mut firms: HashMap<usize, Firm> = [(10, parent), (2, child)].into_iter().collect();

        let order = liquidation_order(&[2, 10], &firms);
        assert_eq!(order, vec![10, 2], "parent must liquidate before dying child");

        for id in order {
            let mut f = firms.remove(&id).unwrap();
            let left = crate::game::share::liquidate(&mut f, &market, &mut pops, &mut firms, None);
            assert!(left.is_empty(), "nothing should be left unowned: {left:?}");
        }
        // Pop 1 should receive ALL 125 coin (50 from parent + 75 from child via inherited shares).
        assert!((pops[&1].holding(1) - 125.0).abs() < 1e-9);
    }
}
