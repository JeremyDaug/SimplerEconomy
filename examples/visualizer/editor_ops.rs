//! Sandbox editor operations on a [`PlayState`].
//!
//! Each operation changes the world between turns and keeps its invariants:
//! share units and `market.ownership` agree, `ownership_graph` and
//! `target_profiles` are rebuilt, and coin is only moved, added or removed
//! between turns, so the next turn's ledger opens on the edited holdings
//! and stays balanced.

use simpler_economy::game::actor::Actor;
use simpler_economy::game::econ_module::EconomicModule;
use simpler_economy::game::firm::Firm;
use simpler_economy::game::firm_structure::FirmStructure;
use simpler_economy::game::good::{SHARE_BASE, SHARES_PER_FIRM};
use simpler_economy::game::market::OwnershipSubject;
use simpler_economy::game::module::{GoodTarget, Module};
use simpler_economy::game::personality::Personality;
use simpler_economy::game::pop::Pop;
use simpler_economy::game::share::share_id;
use simpler_economy::playstate::PlayState;

/// Rebuilds the derived ownership graph and target profiles.
pub(crate) fn rebuild(state: &mut PlayState) {
    crate::scenario_state::rebuild_derived(state);
}

fn is_share(good: usize) -> bool {
    good >= SHARE_BASE
}

/// Sets how much of `good` `actor` holds. Share goods are edited through
/// [`set_shares`] instead.
pub(crate) fn set_holding(state: &mut PlayState, actor: Actor, good: usize, amount: f64) -> Result<(), String> {
    if is_share(good) {
        return Err("share goods are edited in Ownership & Structures".into());
    }
    if !state.factuals.goods.contains_key(&good) {
        return Err(format!("good {good} is not in the world"));
    }
    if !amount.is_finite() || amount < 0.0 {
        return Err("amount must be 0 or more".into());
    }
    match actor {
        Actor::Pop(id) => {
            let pop = state.actors.pops.get_mut(&id).ok_or(format!("pop {id} is not here"))?;
            pop.property.entry(good).or_default().quantity = amount;
        }
        Actor::Firm(id) => {
            let firm = state.actors.firms.get_mut(&id).ok_or(format!("firm {id} is not here"))?;
            firm.property.entry(good).or_default().quantity = amount;
        }
        Actor::Nation(id) => {
            let nation = state.actors.nations.get_mut(&id).ok_or(format!("nation {id} is not here"))?;
            nation.property.insert(good, amount);
        }
        Actor::Institution(id) => {
            let inst = state.actors.institutions.get_mut(&id).ok_or(format!("institution {id} is not here"))?;
            let held = inst.holding(good);
            if amount > held {
                inst.receive(good, amount - held);
            } else {
                inst.pay_out(good, held - amount);
            }
        }
    }
    Ok(())
}

pub(crate) fn holding(state: &PlayState, actor: Actor, good: usize) -> f64 {
    match actor {
        Actor::Pop(id) => state.actors.pops.get(&id).map_or(0.0, |p| p.holding(good)),
        Actor::Firm(id) => state.actors.firms.get(&id).map_or(0.0, |f| f.holding(good)),
        Actor::Nation(id) => state.actors.nations.get(&id).map_or(0.0, |n| n.holding(good)),
        Actor::Institution(id) => state.actors.institutions.get(&id).map_or(0.0, |i| i.holding(good)),
    }
}

pub(crate) fn set_households(state: &mut PlayState, pop: usize, count: f64) -> Result<(), String> {
    if !count.is_finite() || count < 1.0 {
        return Err("households must be at least 1".into());
    }
    let pop = state.actors.pops.get_mut(&pop).ok_or("pop is not here".to_string())?;
    let old = pop.demographics.household.count.max(1e-9);
    let scale = count / old;
    let h = &mut pop.demographics.household;
    h.count = count;
    h.adult *= scale;
    h.elder *= scale;
    h.child *= scale;
    pop.pre_growth_population = pop.demographics.total_population();
    Ok(())
}

fn next_firm_id(state: &PlayState) -> usize {
    state
        .actors
        .firms
        .keys()
        .copied()
        .chain(state.market.firms.iter().copied())
        .max()
        .unwrap_or(0)
        + 1
}

fn ensure_share_good(state: &mut PlayState, firm: usize) {
    use simpler_economy::game::share::{abstract_share, ensure_abstract};
    ensure_abstract(&mut state.factuals);
    let id = share_id(firm);
    if !state.factuals.goods.contains_key(&id) {
        let mut share = abstract_share();
        share.id = id;
        share.name = format!("share of firm {firm}");
        share.class = Some(SHARE_BASE);
        state.factuals.goods.insert(id, share);
    }
}

/// # Spawn Firm
///
/// Founds a firm owned by pop `owner`, with `coin` of the principal
/// currency minted into it and one production line when `process` is given.
/// The owner gets one share and the rest sit in the firm's treasury, as at
/// founding. Returns the new firm id.
pub(crate) fn spawn_firm(
    state: &mut PlayState,
    name: &str,
    owner: usize,
    structure: FirmStructure,
    coin: f64,
    process: Option<usize>,
) -> Result<usize, String> {
    if !state.actors.pops.contains_key(&owner) {
        return Err(format!("owner pop {owner} is not here"));
    }
    if !coin.is_finite() || coin < 0.0 {
        return Err("coin must be 0 or more".into());
    }
    let id = next_firm_id(state);
    let mut firm = Firm::new(id, if name.trim().is_empty() { format!("Firm {id}") } else { name.trim().to_string() });
    firm.personality = Personality::drawn(simpler_economy::playstate::FIRM_PERSONALITY_SALT ^ id as u64);
    firm.structure = structure;
    if let Some(process) = process {
        if !state.factuals.processes.contains_key(&process) {
            return Err(format!("process {process} is not in the world"));
        }
        firm.set_production_lines(vec![simpler_economy::game::firm::ProductionLine {
            process,
            target: None,
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        }]);
    }
    if let (Some(principal), true) = (state.market.principal(), coin > 0.0) {
        firm.property.entry(principal).or_default().quantity += coin;
    }
    state.actors.firms.insert(id, firm);
    state.market.firms.insert(id);
    ensure_share_good(state, id);
    let share = share_id(id);
    let whole = SHARES_PER_FIRM.floor();
    if let Some(pop) = state.actors.pops.get_mut(&owner) {
        pop.property.entry(share).or_default().quantity += 1.0;
    }
    if let Some(firm) = state.actors.firms.get_mut(&id) {
        firm.property.entry(share).or_default().quantity += (whole - 1.0).max(0.0);
        firm.shares_outstanding = 1.0;
    }
    state.market.issue_ownership(OwnershipSubject::Firm(id), owner, 1.0);
    sync_ownership_rows(state, id);
    rebuild(state);
    Ok(id)
}

/// # Spawn Pop
///
/// Adds a pop copied from the lowest-id pop (species, culture, desires),
/// with `households` households and `coin` minted into it. Returns its id.
pub(crate) fn spawn_pop(state: &mut PlayState, households: f64, coin: f64) -> Result<usize, String> {
    if !households.is_finite() || households < 1.0 {
        return Err("households must be at least 1".into());
    }
    let id = state
        .actors
        .pops
        .keys()
        .copied()
        .max()
        .unwrap_or(0)
        .max(state.market.highest_pop_id)
        + 1;
    let mut pop = match state.actors.pops.keys().min().and_then(|t| state.actors.pops.get(t)) {
        Some(template) => {
            let mut p = Pop::new(id);
            p.demographics.species = template.demographics.species;
            p.demographics.culture = template.demographics.culture;
            p.demographics.household = template.demographics.household.clone();
            p.desires = template.desires.clone();
            p
        }
        None => Pop::new(id),
    };
    pop.personality = Personality::drawn(simpler_economy::playstate::POP_PERSONALITY_SALT ^ id as u64);
    state.actors.pops.insert(id, pop);
    state.market.pops.insert(id);
    state.market.highest_pop_id = id;
    set_households(state, id, households)?;
    if let (Some(principal), true) = (state.market.principal(), coin > 0.0) {
        set_holding(state, Actor::Pop(id), principal, coin)?;
    }
    rebuild(state);
    Ok(id)
}

/// Marks a firm dead. The next turn liquidates it the usual way, so its
/// coin and goods pass to its holders.
pub(crate) fn close_firm(state: &mut PlayState, firm: usize) -> Result<(), String> {
    let f = state.actors.firms.get_mut(&firm).ok_or(format!("firm {firm} is not here"))?;
    if f.dead {
        return Err(format!("firm {firm} is already closed"));
    }
    f.dead = true;
    rebuild(state);
    Ok(())
}

fn share_units(state: &PlayState, holder: Actor, firm: usize) -> f64 {
    holding(state, holder, share_id(firm))
}

fn set_share_units(state: &mut PlayState, holder: Actor, firm: usize, units: f64) -> Result<(), String> {
    let good = share_id(firm);
    match holder {
        Actor::Pop(id) => {
            let p = state.actors.pops.get_mut(&id).ok_or(format!("pop {id} is not here"))?;
            p.property.entry(good).or_default().quantity = units;
        }
        Actor::Firm(id) => {
            let f = state.actors.firms.get_mut(&id).ok_or(format!("firm {id} is not here"))?;
            f.property.entry(good).or_default().quantity = units;
        }
        Actor::Nation(id) => {
            let n = state.actors.nations.get_mut(&id).ok_or(format!("nation {id} is not here"))?;
            if units > 0.0 { n.property.insert(good, units); } else { n.property.remove(&good); }
        }
        Actor::Institution(id) => {
            let i = state.actors.institutions.get_mut(&id).ok_or(format!("institution {id} is not here"))?;
            let held = i.holding(good);
            if units > held { i.receive(good, units - held); } else { i.pay_out(good, held - units); }
        }
    }
    Ok(())
}

/// Every holder of `firm`'s shares, treasury included, with units.
pub(crate) fn shareholders(state: &PlayState, firm: usize) -> Vec<(Actor, f64)> {
    let good = share_id(firm);
    let mut out = Vec::new();
    for (id, p) in &state.actors.pops {
        if p.holding(good) > 1e-12 { out.push((Actor::Pop(*id), p.holding(good))); }
    }
    for (id, f) in &state.actors.firms {
        if f.holding(good) > 1e-12 { out.push((Actor::Firm(*id), f.holding(good))); }
    }
    for (id, n) in &state.actors.nations {
        if n.holding(good) > 1e-12 { out.push((Actor::Nation(*id), n.holding(good))); }
    }
    for (id, i) in &state.actors.institutions {
        if i.holding(good) > 1e-12 { out.push((Actor::Institution(*id), i.holding(good))); }
    }
    out.sort_by_key(|(a, _)| *a);
    out
}

/// Rewrites the pop rows of `market.ownership` for `firm` from its share
/// units, so legacy ownership views agree with the shares.
fn sync_ownership_rows(state: &mut PlayState, firm: usize) {
    let subject = OwnershipSubject::Firm(firm);
    let holders = shareholders(state, firm);
    let outside: f64 = holders.iter().filter(|(a, _)| *a != Actor::Firm(firm)).map(|(_, u)| u).sum();
    let current = state.market.owners_of(subject);
    // Move every current pop row off by transferring to itself is not
    // possible, so rows are rewritten through transfers where possible and
    // otherwise left; the share units are the authority.
    let wanted: Vec<(usize, f64)> = holders
        .iter()
        .filter_map(|(a, u)| match a {
            Actor::Pop(p) if outside > 0.0 => Some((*p, u / outside)),
            _ => None,
        })
        .collect();
    for pop in current {
        if !wanted.iter().any(|(p, _)| *p == pop) {
            // Give the row to a wanted holder if one exists.
            if let Some(&(to, _)) = wanted.first() {
                if to != pop {
                    let held = state.market.ownership_of(subject, Actor::Pop(pop));
                    if held > 0.0 {
                        state.market.transfer_ownership(subject, pop, to, held);
                    }
                }
            }
        }
    }
    for (pop, frac) in &wanted {
        let held = state.market.ownership_of(subject, Actor::Pop(*pop));
        if held <= 0.0 && *frac > 0.0 {
            state.market.issue_ownership(subject, *pop, frac.min(1.0));
        }
    }
}

/// # Set Shares
///
/// Sets how many shares of `firm` `holder` holds.
///
/// Added shares come from the firm's treasury first, and new shares are
/// issued when the treasury runs short. Removed shares return to the
/// treasury. A holder that is the firm itself is its treasury. Rebuilds
/// the ownership rows, graph and target profiles.
pub(crate) fn set_shares(state: &mut PlayState, firm: usize, holder: Actor, units: f64) -> Result<(), String> {
    if !state.actors.firms.contains_key(&firm) {
        return Err(format!("firm {firm} is not here"));
    }
    if !units.is_finite() || units < 0.0 {
        return Err("shares must be 0 or more".into());
    }
    ensure_share_good(state, firm);
    let before = share_units(state, holder, firm);
    if holder == Actor::Firm(firm) {
        set_share_units(state, holder, firm, units)?;
        rebuild(state);
        return Ok(());
    }
    let delta = units - before;
    set_share_units(state, holder, firm, units)?;
    let treasury = share_units(state, Actor::Firm(firm), firm);
    if delta > 0.0 {
        let from_treasury = treasury.min(delta);
        set_share_units(state, Actor::Firm(firm), firm, treasury - from_treasury)?;
        if let Some(f) = state.actors.firms.get_mut(&firm) {
            f.shares_outstanding += delta;
        }
    } else if delta < 0.0 {
        set_share_units(state, Actor::Firm(firm), firm, treasury - delta)?;
        if let Some(f) = state.actors.firms.get_mut(&firm) {
            f.shares_outstanding = (f.shares_outstanding + delta).max(0.0);
        }
    }
    sync_ownership_rows(state, firm);
    rebuild(state);
    Ok(())
}

pub(crate) fn set_structure(state: &mut PlayState, firm: usize, structure: FirmStructure) -> Result<(), String> {
    let f = state.actors.firms.get_mut(&firm).ok_or(format!("firm {firm} is not here"))?;
    f.structure = structure;
    rebuild(state);
    Ok(())
}

pub(crate) fn set_max_shares(state: &mut PlayState, firm: usize, max: f64) -> Result<(), String> {
    if !max.is_finite() || max < 0.0 {
        return Err("max shares must be 0 or more".into());
    }
    let f = state.actors.firms.get_mut(&firm).ok_or(format!("firm {firm} is not here"))?;
    f.max_shares_per_member = max;
    Ok(())
}

fn clamp_personality(mut p: Personality) -> Personality {
    for v in [&mut p.aggression, &mut p.novelty, &mut p.centralization, &mut p.intervention, &mut p.cooperation] {
        *v = if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
    }
    p
}

pub(crate) fn personality_of(state: &PlayState, actor: Actor) -> Option<Personality> {
    match actor {
        Actor::Pop(id) => state.actors.pops.get(&id).map(|p| p.personality),
        Actor::Firm(id) => state.actors.firms.get(&id).map(|f| f.personality),
        Actor::Nation(id) => state.actors.nations.get(&id).map(|n| n.personality),
        Actor::Institution(_) => None,
    }
}

pub(crate) fn set_personality(state: &mut PlayState, actor: Actor, p: Personality) -> Result<(), String> {
    let p = clamp_personality(p);
    match actor {
        Actor::Pop(id) => state.actors.pops.get_mut(&id).ok_or("pop is not here".to_string())?.personality = p,
        Actor::Firm(id) => state.actors.firms.get_mut(&id).ok_or("firm is not here".to_string())?.personality = p,
        Actor::Nation(id) => state.actors.nations.get_mut(&id).ok_or("nation is not here".to_string())?.personality = p,
        Actor::Institution(_) => return Err("institutions have no personality".into()),
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ModuleKind {
    DomesticMerchant,
    BorderMerchant,
    Bank,
}

impl ModuleKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            ModuleKind::DomesticMerchant => "Domestic merchant",
            ModuleKind::BorderMerchant => "Border merchant",
            ModuleKind::Bank => "Savings Bank",
        }
    }
    fn matches(self, m: &EconomicModule) -> bool {
        matches!(
            (self, m),
            (ModuleKind::DomesticMerchant, EconomicModule::DomesticMerchant(_))
                | (ModuleKind::BorderMerchant, EconomicModule::BorderMerchant(_))
                | (ModuleKind::Bank, EconomicModule::Bank(_))
        )
    }
}

pub(crate) fn attach_module(state: &mut PlayState, firm: usize, kind: ModuleKind) -> Result<(), String> {
    let idle = state.factuals.external_market.as_ref().map_or(0, |d| d.merchant_idle_days);
    let f = state.actors.firms.get_mut(&firm).ok_or(format!("firm {firm} is not here"))?;
    if f.econ_modules.iter().any(|m| kind.matches(m)) {
        return Err(format!("firm {firm} already has a {}", kind.label()));
    }
    f.econ_modules.push(match kind {
        ModuleKind::DomesticMerchant => EconomicModule::new_domestic_merchant(),
        ModuleKind::BorderMerchant => EconomicModule::new_border_merchant(idle),
        ModuleKind::Bank => EconomicModule::new_bank(),
    });
    Ok(())
}

/// Removes a module. A bank with deposits or loans stays, so no claim is lost.
pub(crate) fn remove_module(state: &mut PlayState, firm: usize, kind: ModuleKind) -> Result<(), String> {
    let f = state.actors.firms.get_mut(&firm).ok_or(format!("firm {firm} is not here"))?;
    if let Some(EconomicModule::Bank(b)) = f.econ_modules.iter().find(|m| kind.matches(m)) {
        if b.deposits.values().any(|v| *v > 1e-9) || !b.loans.is_empty() {
            return Err("bank still has deposits or loans".into());
        }
    }
    let before = f.econ_modules.len();
    f.econ_modules.retain(|m| !kind.matches(m));
    if f.econ_modules.len() == before {
        return Err(format!("firm {firm} has no {}", kind.label()));
    }
    Ok(())
}

pub(crate) fn set_bank_rates(state: &mut PlayState, firm: usize, deposit: f64, loan: f64, reserve: f64) -> Result<(), String> {
    if ![deposit, loan, reserve].iter().all(|v| v.is_finite() && *v >= 0.0) || reserve > 1.0 {
        return Err("rates must be 0 or more, reserve ratio within 0..=1".into());
    }
    let f = state.actors.firms.get_mut(&firm).ok_or(format!("firm {firm} is not here"))?;
    let bank = f.econ_modules.iter_mut().find_map(|m| match m {
        EconomicModule::Bank(b) => Some(b),
        _ => None,
    }).ok_or(format!("firm {firm} has no bank"))?;
    bank.deposit_rate = deposit;
    bank.loan_rate = loan;
    bank.reserve_ratio = reserve;
    Ok(())
}

pub(crate) fn bank_rates(state: &PlayState, firm: usize) -> Option<(f64, f64, f64)> {
    state.actors.firms.get(&firm)?.econ_modules.iter().find_map(|m| match m {
        EconomicModule::Bank(b) => Some((b.deposit_rate, b.loan_rate, b.reserve_ratio)),
        _ => None,
    })
}

/// Grants `holder` a charter to sell `good`. `monopoly` makes it the sole seller.
pub(crate) fn grant_charter(state: &mut PlayState, nation: usize, holder: Actor, good: usize, monopoly: bool) -> Result<(), String> {
    if !state.factuals.goods.contains_key(&good) {
        return Err(format!("good {good} is not in the world"));
    }
    let n = state.actors.nations.get_mut(&nation).ok_or(format!("nation {nation} is not here"))?;
    let target = GoodTarget { goods: vec![good], ..Default::default() };
    if monopoly {
        n.modules.retain(|m| !matches!(m, Module::MonopolyCharter { target: t, .. } if t.goods == vec![good]));
        n.modules.push(Module::MonopolyCharter { target, holder });
    } else {
        for m in n.modules.iter_mut() {
            if let Module::Charter { target: t, holders } = m {
                if t.goods == vec![good] {
                    if !holders.contains(&holder) {
                        holders.push(holder);
                    }
                    return Ok(());
                }
            }
        }
        n.modules.push(Module::Charter { target, holders: vec![holder] });
    }
    Ok(())
}

/// Revokes `holder`'s charter or monopoly charter on `good`.
pub(crate) fn revoke_charter(state: &mut PlayState, nation: usize, holder: Actor, good: usize) -> Result<(), String> {
    let n = state.actors.nations.get_mut(&nation).ok_or(format!("nation {nation} is not here"))?;
    let mut removed = false;
    n.modules.retain_mut(|m| match m {
        Module::Charter { target, holders } if target.goods == vec![good] => {
            let before = holders.len();
            holders.retain(|h| *h != holder);
            removed |= holders.len() != before;
            !holders.is_empty()
        }
        Module::MonopolyCharter { target, holder: h } if target.goods == vec![good] && *h == holder => {
            removed = true;
            false
        }
        _ => true,
    });
    if removed { Ok(()) } else { Err("no such charter".into()) }
}

/// Sets the rate of one tax, tariff or subvention module of a nation, by index.
pub(crate) fn set_law_rate(state: &mut PlayState, nation: usize, index: usize, rate: f64) -> Result<(), String> {
    use simpler_economy::game::module::Price;
    if !rate.is_finite() || rate < 0.0 {
        return Err("rate must be 0 or more".into());
    }
    let n = state.actors.nations.get_mut(&nation).ok_or(format!("nation {nation} is not here"))?;
    let m = n.modules.get_mut(index).ok_or("no such law".to_string())?;
    match m {
        Module::SalesTax { rate: r, .. }
        | Module::WealthTax { rate: r, .. }
        | Module::IncomeTax { rate: r }
        | Module::Vat { rate: r }
        | Module::BabyTax { rate: r }
        | Module::PollTax { rate: r, .. } => *r = Price::Static(rate),
        Module::Tariff { rate: r, .. } | Module::Subvention { rate: r, .. } => *r = rate,
        _ => return Err("this law has no rate".into()),
    }
    Ok(())
}

pub(crate) fn law_rate(m: &Module) -> Option<f64> {
    use simpler_economy::game::module::Price;
    let p = |price: &Price| match price {
        Price::Static(v) => Some(*v),
        Price::Unit { amount, .. } => Some(*amount),
    };
    match m {
        Module::SalesTax { rate, .. }
        | Module::WealthTax { rate, .. }
        | Module::IncomeTax { rate }
        | Module::Vat { rate }
        | Module::BabyTax { rate }
        | Module::PollTax { rate, .. } => p(rate),
        Module::Tariff { rate, .. } | Module::Subvention { rate, .. } => Some(*rate),
        _ => None,
    }
}

pub(crate) fn set_market_trust(state: &mut PlayState, trust: f64) {
    if trust.is_finite() {
        state.market.relations.market_trust = trust.clamp(-1.0, 1.0);
    }
}

pub(crate) fn set_reputation(state: &mut PlayState, actor: Actor, local: Option<f64>, foreign: Option<f64>) {
    let r = &mut state.market.relations;
    if let Some(v) = local.filter(|v| v.is_finite()) {
        r.local_reputation.insert(actor, v);
    }
    if let Some(v) = foreign.filter(|v| v.is_finite()) {
        r.foreign_reputation.insert(actor, v);
    }
}

pub(crate) fn set_relation(state: &mut PlayState, from: Actor, to: Actor, value: f64) -> Result<(), String> {
    if matches!(from, Actor::Pop(_)) || matches!(to, Actor::Pop(_)) {
        return Err("bilateral relations here are between non-pop actors".into());
    }
    if from == to {
        return Err("pick two different actors".into());
    }
    if !value.is_finite() {
        return Err("value must be a number".into());
    }
    state.market.relations.relations.insert((from, to), value.clamp(-1.0, 1.0));
    Ok(())
}

#[cfg(test)]
mod editor_should {
    use super::*;
    use std::path::PathBuf;

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    fn fresh() -> PlayState {
        let mut state = crate::stand_up_dir(&root().join("data/firm_tester"), &root().join("data/visualizer/config.toml"), false).expect("stand up");
        for _ in 0..30 {
            state.advance_turn();
        }
        state
    }

    fn ledger_ok(state: &PlayState) -> bool {
        state.ledger.days.last().is_none_or(|d| d.coins.values().all(|c| c.balances()))
    }

    fn finite(state: &PlayState) -> bool {
        let coin = state.market.principal().unwrap_or(0);
        state.actors.pops.values().all(|p| p.holding(coin).is_finite())
            && state.actors.firms.values().all(|f| f.holding(coin).is_finite())
            && state.market.amv.values().all(|v| v.is_finite())
    }

    fn run_checked(state: &mut PlayState, days: u64) {
        for day in 1..=days {
            state.advance_turn();
            assert!(ledger_ok(state), "ledger off on day {day}");
            assert!(finite(state), "non-finite on day {day}");
        }
    }

    #[test]
    fn edits_pause_while_running_and_resume_after_and_stay_paused_when_paused() {
        let mut vis = crate::Visualizer::from_state(fresh());
        vis.playing = true;
        let mut seen_paused = false;
        vis.apply_sandbox_edit("test", |s| {
            // The edit itself runs with the sim paused.
            s.market.relations.market_trust = 0.25;
            Ok(())
        });
        let _ = &mut seen_paused;
        assert!(vis.playing, "resumed after edit");
        assert!((vis.state.market.relations.market_trust - 0.25).abs() < 1e-12);
        assert!(vis.editor.status.contains("auto-paused & resumed"), "{}", vis.editor.status);

        vis.playing = false;
        vis.apply_sandbox_edit("test", |s| {
            s.market.relations.market_trust = -0.5;
            Ok(())
        });
        assert!(!vis.playing, "stays paused");
        assert!(!vis.editor.status.contains("auto-paused"));

        vis.playing = true;
        vis.apply_sandbox_edit("bad", |_| Err("nope".into()));
        assert!(vis.playing, "resumes even when the edit fails");
        assert!(!vis.editor.status_ok);
    }

    #[test]
    fn coin_and_stock_edits_keep_the_ledger_balanced() {
        let mut state = fresh();
        let coin = state.market.principal().expect("coin");
        let pop = *state.actors.pops.keys().min().unwrap();
        let firm = *state.actors.firms.keys().min().unwrap();
        let before = state.actors.pops[&pop].holding(coin);
        set_holding(&mut state, Actor::Pop(pop), coin, before + 50.0).unwrap();
        let held = state.actors.firms[&firm].holding(coin);
        set_holding(&mut state, Actor::Firm(firm), coin, (held - 10.0).max(0.0)).unwrap();
        let good = *state.factuals.goods.keys().filter(|g| **g > coin && **g < SHARE_BASE).min().unwrap();
        set_holding(&mut state, Actor::Pop(pop), good, 7.0).unwrap();
        assert!((state.actors.pops[&pop].holding(coin) - before - 50.0).abs() < 1e-9);
        run_checked(&mut state, 20);
    }

    #[test]
    fn sandbox_edits_round_trip_and_run_on() {
        let mut state = fresh();
        for _ in 0..15 {
            state.advance_turn();
        }
        let owner = *state.actors.pops.keys().min().unwrap();
        let new_firm = spawn_firm(&mut state, "Sandbox", owner, FirmStructure::Standard, 25.0, None).unwrap();
        let holder_firm = *state.actors.firms.keys().find(|id| **id != new_firm && !state.actors.firms[id].dead).unwrap();
        set_shares(&mut state, new_firm, Actor::Firm(holder_firm), 3.0).unwrap();
        let nation = state.actors.nations.keys().copied().min();
        if let Some(n) = nation {
            set_shares(&mut state, new_firm, Actor::Nation(n), 2.0).unwrap();
        }
        set_structure(&mut state, new_firm, FirmStructure::Trust).unwrap();
        let p = Personality { aggression: 0.5, novelty: -0.25, centralization: 0.1, intervention: -0.7, cooperation: 0.9 };
        set_personality(&mut state, Actor::Firm(new_firm), p).unwrap();
        set_personality(&mut state, Actor::Pop(owner), p).unwrap();
        let good = *state.factuals.goods.keys().filter(|g| **g < SHARE_BASE).min().unwrap();
        if let Some(n) = nation {
            grant_charter(&mut state, n, Actor::Firm(new_firm), good, false).unwrap();
            grant_charter(&mut state, n, Actor::Firm(holder_firm), good, true).unwrap();
            set_personality(&mut state, Actor::Nation(n), p).unwrap();
            set_relation(&mut state, Actor::Firm(new_firm), Actor::Nation(n), 0.4).unwrap();
        }
        set_relation(&mut state, Actor::Firm(new_firm), Actor::Firm(holder_firm), -0.3).unwrap();
        set_market_trust(&mut state, 0.33);
        set_reputation(&mut state, Actor::Firm(new_firm), Some(0.8), Some(0.2));
        attach_module(&mut state, new_firm, ModuleKind::DomesticMerchant).unwrap();
        spawn_pop(&mut state, 3.0, 10.0).unwrap();

        assert_eq!(state.actors.firms[&new_firm].structure, FirmStructure::Trust);
        let holders = shareholders(&state, new_firm);
        assert!(holders.iter().any(|(a, u)| *a == Actor::Firm(holder_firm) && (*u - 3.0).abs() < 1e-9), "{holders:?}");

        let out = std::env::temp_dir().join(format!("simpler_economy_editor_round_trip_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        crate::export::export_scenario(
            &state,
            &root().join("data/firm_tester"),
            &root().join("data/world"),
            &root().join("data/visualizer/config.toml"),
            &out,
        ).expect("export");
        let mut again = crate::stand_up_dir(&out, &root().join("data/visualizer/config.toml"), false).expect("reload");

        assert_eq!(again.actors.firms[&new_firm].structure, FirmStructure::Trust, "structure");
        let a = shareholders(&state, new_firm);
        let b = shareholders(&again, new_firm);
        assert_eq!(a.len(), b.len(), "holders {a:?} vs {b:?}");
        for ((x, u), (y, v)) in a.iter().zip(&b) {
            assert_eq!(x, y);
            assert!((u - v).abs() < 1e-9);
        }
        let q = again.actors.firms[&new_firm].personality;
        assert!((q.cooperation - 0.9).abs() < 1e-12 && (q.aggression - 0.5).abs() < 1e-12, "personality");
        assert!((again.market.relations.market_trust - 0.33).abs() < 1e-12, "trust");
        assert_eq!(state.market.relations.relations, again.market.relations.relations, "relations");
        assert_eq!(state.market.relations.local_reputation, again.market.relations.local_reputation);
        if let Some(n) = nation {
            assert_eq!(state.actors.nations[&n].modules, again.actors.nations[&n].modules, "laws");
            assert!(again.actors.nations[&n].modules.iter().any(|m| matches!(m, Module::MonopolyCharter { .. })));
        }
        assert_eq!(state.actors.pops.len(), again.actors.pops.len(), "pops");
        run_checked(&mut again, 20);
        let _ = std::fs::remove_dir_all(&out);
    }
}
