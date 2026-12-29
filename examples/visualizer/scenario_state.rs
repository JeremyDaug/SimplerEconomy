//! Optional scenario files that carry an exported world's live state:
//! shareholders, relations, nations, institutions and the external market.
//!
//! Every file here is optional, so a scenario written before export existed
//! loads exactly as before.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use simpler_economy::game::actor::Actor;
use simpler_economy::game::good::SHARE_BASE;
use simpler_economy::game::personality::Personality;
use simpler_economy::game::share::share_id;
use simpler_economy::playstate::PlayState;

use crate::load::{actor_text, parse_actor, ScenarioError};

#[derive(Deserialize)]
struct FirmsFile {
    #[serde(default)]
    firms: Vec<FirmShares>,
}

#[derive(Deserialize)]
struct FirmShares {
    id: usize,
    #[serde(default)]
    shareholders: Vec<ShareRow>,
    #[serde(default)]
    shareholders_written: bool,
    #[serde(default)]
    owners: Vec<usize>,
}

#[derive(Deserialize)]
struct ShareRow {
    actor: String,
    shares: f64,
}

/// # Apply Shareholders
///
/// Places the exported share units named in `firms.toml`.
///
/// Each firm's share good is registered, and each listed holder gets its
/// units. A firm listed as holding its own shares holds them in treasury.
/// Legacy `owners` firms are left to the usual minting. Also records pop
/// holders in `market.ownership` as fractions of the units held outside the
/// firm, so ownership views agree with the shares. Returns once placed.
pub(crate) fn apply_shareholders(dir: &Path, state: &mut PlayState) -> Result<(), ScenarioError> {
    let path = dir.join("firms.toml");
    let text = std::fs::read_to_string(&path)
        .map_err(|err| ScenarioError::new(format!("read {}: {err}", path.display())))?;
    let file: FirmsFile = toml::from_str(&text)
        .map_err(|err| ScenarioError::new(format!("parse {}: {err}", path.display())))?;
    for row in file.firms {
        if !(row.shareholders_written || !row.shareholders.is_empty()) {
            continue;
        }
        let good = share_id(row.id);
        ensure_share_good(&mut state.factuals, row.id);
        let mut outside = 0.0;
        let mut pop_units: Vec<(usize, f64)> = Vec::new();
        for holder in &row.shareholders {
            let actor = parse_actor(&holder.actor).ok_or_else(|| {
                ScenarioError::new(format!("{}: firm {} shareholder {} is not kind:id", path.display(), row.id, holder.actor))
            })?;
            if !holder.shares.is_finite() || holder.shares < 0.0 {
                return Err(ScenarioError::new(format!("{}: firm {} shares must be 0 or more", path.display(), row.id)));
            }
            let landed = give(state, actor, good, holder.shares);
            if !landed {
                return Err(ScenarioError::new(format!("{}: firm {} shareholder {} is not loaded", path.display(), row.id, holder.actor)));
            }
            if actor != Actor::Firm(row.id) {
                outside += holder.shares;
                if let Actor::Pop(pop) = actor {
                    pop_units.push((pop, holder.shares));
                }
            }
        }
        if let Some(firm) = state.actors.firms.get_mut(&row.id) {
            if firm.shares_outstanding < outside {
                firm.shares_outstanding = outside;
            }
        }
        if outside > 0.0 {
            for (pop, units) in pop_units {
                state.market.issue_ownership(
                    simpler_economy::game::market::OwnershipSubject::Firm(row.id),
                    pop,
                    units / outside,
                );
            }
        } else if !row.owners.is_empty() {
            let share = 1.0 / row.owners.len() as f64;
            for pop in row.owners {
                state.market.issue_ownership(
                    simpler_economy::game::market::OwnershipSubject::Firm(row.id),
                    pop,
                    share,
                );
            }
        }
    }
    Ok(())
}

fn ensure_share_good(factuals: &mut simpler_economy::game::factuals::Factuals, firm: usize) {
    use simpler_economy::game::share::{abstract_share, ensure_abstract};
    ensure_abstract(factuals);
    let id = share_id(firm);
    if !factuals.goods.contains_key(&id) {
        let mut share = abstract_share();
        share.id = id;
        share.name = format!("share of firm {firm}");
        share.class = Some(SHARE_BASE);
        factuals.goods.insert(id, share);
    }
}

fn give(state: &mut PlayState, actor: Actor, good: usize, units: f64) -> bool {
    match actor {
        Actor::Pop(id) => match state.actors.pops.get_mut(&id) {
            Some(pop) => {
                pop.property.entry(good).or_default().quantity += units;
                true
            }
            None => false,
        },
        Actor::Firm(id) => match state.actors.firms.get_mut(&id) {
            Some(firm) => {
                firm.property.entry(good).or_default().quantity += units;
                true
            }
            None => false,
        },
        Actor::Nation(id) => match state.actors.nations.get_mut(&id) {
            Some(nation) => {
                *nation.property.entry(good).or_default() += units;
                true
            }
            None => false,
        },
        Actor::Institution(id) => match state.actors.institutions.get_mut(&id) {
            Some(inst) => {
                inst.receive(good, units);
                true
            }
            None => false,
        },
    }
}

#[derive(Deserialize, Default)]
struct RelationsFile {
    #[serde(default)]
    market_trust: Option<f64>,
    #[serde(default)]
    local_reputation: Vec<ActorValue>,
    #[serde(default)]
    foreign_reputation: Vec<ActorValue>,
    #[serde(default)]
    relations: Vec<RelationRow>,
}

#[derive(Deserialize)]
struct ActorValue {
    actor: String,
    value: f64,
}

#[derive(Deserialize)]
struct RelationRow {
    from: String,
    to: String,
    value: f64,
}

/// # Apply Relations
///
/// Loads `relations.toml` when present: market trust, reputations and
/// directed bilateral relations.
pub(crate) fn apply_relations(dir: &Path, state: &mut PlayState) -> Result<(), ScenarioError> {
    let path = dir.join("relations.toml");
    if !path.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|err| ScenarioError::new(format!("read {}: {err}", path.display())))?;
    let file: RelationsFile = toml::from_str(&text)
        .map_err(|err| ScenarioError::new(format!("parse {}: {err}", path.display())))?;
    let actor = |text: &str| {
        parse_actor(text).ok_or_else(|| ScenarioError::new(format!("{}: actor {text} is not kind:id", path.display())))
    };
    let rel = &mut state.market.relations;
    if let Some(trust) = file.market_trust {
        rel.market_trust = trust;
    }
    for row in &file.local_reputation {
        rel.local_reputation.insert(actor(&row.actor)?, row.value);
    }
    for row in &file.foreign_reputation {
        rel.foreign_reputation.insert(actor(&row.actor)?, row.value);
    }
    for row in &file.relations {
        rel.relations.insert((actor(&row.from)?, actor(&row.to)?), row.value);
    }
    let _ = actor_text;
    Ok(())
}

/// Stock row used by nations and institutions.
#[derive(Deserialize)]
struct StockRow {
    good: String,
    amount: f64,
}

fn good_ids(state: &PlayState) -> BTreeMap<String, usize> {
    state.factuals.goods.iter().map(|(id, g)| (g.name.clone(), *id)).collect()
}

#[derive(Deserialize)]
struct NationsFile {
    #[serde(default)]
    nations: Vec<NationRow>,
}

#[derive(Deserialize)]
struct BondRow {
    holder: String,
    principal: f64,
    rate: f64,
}

#[derive(Deserialize)]
struct NationRow {
    id: usize,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    ruler: Option<usize>,
    #[serde(default)]
    ruler_share: Option<f64>,
    #[serde(default)]
    personality: Option<Personality>,
    #[serde(default)]
    legitimacy: Option<f64>,
    #[serde(default)]
    authority: Option<f64>,
    #[serde(default)]
    debt: Option<f64>,
    #[serde(default)]
    bonds: Vec<BondRow>,
    #[serde(default)]
    foreign_debt: Option<f64>,
    #[serde(default)]
    foreign_rate: Option<f64>,
    #[serde(default)]
    interest_rate: Option<f64>,
    #[serde(default)]
    debt_crisis: Option<bool>,
    #[serde(default)]
    interest_crisis: Option<bool>,
    #[serde(default)]
    revenue_ema: Option<f64>,
    #[serde(default)]
    debt_brake: Option<f64>,
    #[serde(default)]
    black_market: Option<f64>,
    #[serde(default)]
    institutions: Option<Vec<usize>>,
    #[serde(default)]
    modules: Vec<toml::Value>,
    #[serde(default)]
    stock: Vec<StockRow>,
}

/// Modules are read through the library's own deserializer.
#[derive(Deserialize)]
struct ModuleWrap {
    modules: Vec<simpler_economy::game::module::Module>,
}

fn modules_from(path: &Path, values: &[toml::Value]) -> Result<Vec<simpler_economy::game::module::Module>, ScenarioError> {
    if values.is_empty() {
        return Ok(Vec::new());
    }
    let mut table = toml::Table::new();
    table.insert("modules".into(), toml::Value::Array(values.to_vec()));
    let text = toml::to_string(&table).map_err(|err| ScenarioError::new(format!("{}: {err}", path.display())))?;
    let wrap: ModuleWrap = toml::from_str(&text)
        .map_err(|err| ScenarioError::new(format!("{}: modules: {err}", path.display())))?;
    Ok(wrap.modules)
}

/// # Apply Nations
///
/// Loads `nations.toml` when present. A listed nation replaces one with the
/// same id, or is created.
pub(crate) fn apply_nations(dir: &Path, state: &mut PlayState) -> Result<(), ScenarioError> {
    let path = dir.join("nations.toml");
    if !path.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|err| ScenarioError::new(format!("read {}: {err}", path.display())))?;
    let file: NationsFile = toml::from_str(&text)
        .map_err(|err| ScenarioError::new(format!("parse {}: {err}", path.display())))?;
    let goods = good_ids(state);
    for row in file.nations {
        let mut nation = state
            .actors
            .nations
            .remove(&row.id)
            .unwrap_or_else(|| simpler_economy::game::nation::Nation::new(row.id, row.name.clone().unwrap_or_default()));
        if let Some(name) = row.name { nation.name = name; }
        if row.ruler.is_some() { nation.ruler = row.ruler; }
        if let Some(v) = row.ruler_share { nation.ruler_share = v; }
        if let Some(v) = row.personality { nation.personality = v; }
        if let Some(v) = row.legitimacy { nation.legitimacy = v; }
        if let Some(v) = row.authority { nation.authority = v; }
        if let Some(v) = row.debt { nation.debt = v; }
        if let Some(v) = row.foreign_debt { nation.foreign_debt = v; }
        if let Some(v) = row.foreign_rate { nation.foreign_rate = v; }
        if let Some(v) = row.interest_rate { nation.interest_rate = v; }
        if let Some(v) = row.debt_crisis { nation.debt_crisis = v; }
        if let Some(v) = row.interest_crisis { nation.interest_crisis = v; }
        if let Some(v) = row.revenue_ema { nation.revenue_ema = v; }
        if let Some(v) = row.debt_brake { nation.debt_brake = v; }
        if let Some(v) = row.black_market { nation.black_market = v; }
        if let Some(v) = row.institutions { nation.institutions = v; }
        if !row.modules.is_empty() {
            nation.modules = modules_from(&path, &row.modules)?;
        }
        nation.bonds.clear();
        for b in &row.bonds {
            let holder = parse_actor(&b.holder).ok_or_else(|| {
                ScenarioError::new(format!("{}: bond holder {} is not kind:id", path.display(), b.holder))
            })?;
            nation.bonds.push(simpler_economy::game::nation::BondHolding { holder, principal: b.principal, rate: b.rate });
        }
        for s in &row.stock {
            let good = *goods.get(&s.good).ok_or_else(|| {
                ScenarioError::new(format!("{}: good {} is not in the world", path.display(), s.good))
            })?;
            nation.property.insert(good, s.amount);
        }
        state.actors.nations.insert(row.id, nation);
    }
    Ok(())
}

#[derive(Deserialize)]
struct InstitutionsFile {
    #[serde(default)]
    institutions: Vec<InstitutionRow>,
}

#[derive(Deserialize)]
struct InstitutionRow {
    id: usize,
    #[serde(default)]
    nation: Option<usize>,
    #[serde(default)]
    stock: Vec<StockRow>,
}

/// # Apply Institutions
///
/// Loads live institution state from `institutions.toml` when present:
/// the nation it is joined to and its holdings. Institution definitions
/// come from the world's `religions.toml`.
pub(crate) fn apply_institutions(dir: &Path, state: &mut PlayState) -> Result<(), ScenarioError> {
    let path = dir.join("institutions.toml");
    if !path.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|err| ScenarioError::new(format!("read {}: {err}", path.display())))?;
    let file: InstitutionsFile = toml::from_str(&text)
        .map_err(|err| ScenarioError::new(format!("parse {}: {err}", path.display())))?;
    let goods = good_ids(state);
    for row in file.institutions {
        let inst = state
            .actors
            .institutions
            .entry(row.id)
            .or_insert_with(|| simpler_economy::game::institution::Institution::new(row.id));
        inst.nation_id = row.nation;
        for s in &row.stock {
            let good = *goods.get(&s.good).ok_or_else(|| {
                ScenarioError::new(format!("{}: good {} is not in the world", path.display(), s.good))
            })?;
            let held = inst.holding(good);
            if s.amount > held {
                inst.receive(good, s.amount - held);
            } else if held > s.amount {
                inst.pay_out(good, held - s.amount);
            }
        }
    }
    Ok(())
}

/// # Apply External State
///
/// Restores live external market prices, momentum and trade history stored
/// in `[state]` and per-good `price` / `momentum` of `external_market.toml`.
pub(crate) fn apply_external_state(dir: &Path, state: &mut PlayState) -> Result<(), ScenarioError> {
    let path = dir.join("external_market.toml");
    if !path.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|err| ScenarioError::new(format!("read {}: {err}", path.display())))?;
    let value: toml::Value = toml::from_str(&text)
        .map_err(|err| ScenarioError::new(format!("parse {}: {err}", path.display())))?;
    let goods = good_ids(state);
    let Some(data) = state.factuals.external_market.clone() else { return Ok(()); };
    let has_state = value.get("state").is_some()
        || value.get("goods").and_then(|g| g.as_array()).is_some_and(|rows| rows.iter().any(|r| r.get("price").is_some()));
    if !has_state {
        return Ok(());
    }
    let mut ext = simpler_economy::game::trade::ExternalMarket::from_data(&data);
    if let Some(rows) = value.get("goods").and_then(|g| g.as_array()) {
        for row in rows {
            let Some(name) = row.get("name").and_then(|n| n.as_str()) else { continue };
            let Some(&id) = goods.get(name) else { continue };
            let Some(good) = ext.goods.get_mut(&id) else { continue };
            if let Some(price) = row.get("price").and_then(num) {
                good.price = price;
            }
            if let Some(m) = row.get("momentum").and_then(|m| m.as_array()) {
                for (slot, v) in good.momentum.iter_mut().zip(m.iter().filter_map(num)) {
                    *slot = v;
                }
            }
        }
    }
    if let Some(s) = value.get("state") {
        if let Some(v) = s.get("days").and_then(|v| v.as_integer()) { ext.days = v as u64; }
        if let Some(v) = s.get("trade_imbalance").and_then(num) { ext.trade_imbalance = v; }
        if let Some(v) = s.get("rolling_border_in").and_then(num) { ext.rolling_border_in = v; }
        if let Some(v) = s.get("rolling_border_out").and_then(num) { ext.rolling_border_out = v; }
    }
    state.market.external = Some(ext);
    Ok(())
}

fn num(v: &toml::Value) -> Option<f64> {
    v.as_float().or_else(|| v.as_integer().map(|i| i as f64))
}

/// # Rebuild Derived
///
/// Rebuilds `ownership_graph` and `target_profiles` from the loaded actors.
pub(crate) fn rebuild_derived(state: &mut PlayState) {
    state.market.ownership_graph = simpler_economy::game::ownership_graph::OwnershipGraph::build_from_maps(
        &state.market,
        &state.actors.pops,
        &state.actors.firms,
    );
    state.market.target_profiles = simpler_economy::game::subfirm::build_target_profiles(
        &state.factuals,
        &state.market,
        &state.actors.firms,
    );
}
