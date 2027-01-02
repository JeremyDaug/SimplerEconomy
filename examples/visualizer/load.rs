//! The firm tester's scenario folder.
//!
//! `goods.toml` and `processes.toml` add to the world already loaded.
//! `desires.toml` holds platonic desires. `species.toml` and `cultures.toml`
//! derive demographic desires from those names. `pops.toml`, `firms.toml`,
//! and `market.toml` name goods and processes from that combined set.
//! `config.toml`, when present, is applied by the tester after the world
//! config, with missing keys keeping their defaults.

use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

use simpler_economy::game::culture::Culture;
use simpler_economy::game::demographic_source::DemographicSource;
use simpler_economy::game::desire::{DemoDesire, DesireTarget, DesireTargetType, PlatonicDesire};
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::firm::{Firm, FirmPRow, ProductionLine};
use simpler_economy::game::good::Good;
use simpler_economy::game::household::Household;
use simpler_economy::game::job::{Job, JobLine};
use simpler_economy::game::market::{Market, OwnershipSubject};
use simpler_economy::game::pop::Pop;
use simpler_economy::game::process::Process;
use simpler_economy::game::scalingfactor::ScalingFactor;
use simpler_economy::game::species::Species;

/// Species, cultures, pops, firms, and the market loaded from one scenario folder.
/// Marker file written by the exporter. Its folder is a whole world.
pub(crate) const EXPORT_MARKER: &str = "export.toml";

pub(crate) struct Scenario {
    /// Turn the scenario starts on. 0 unless the export stored one.
    pub(crate) turn: u64,
    /// Exported player pop id, when the export carried one.
    pub(crate) player_pop: Option<usize>,
    /// Exported player firm id, when the export carried one.
    pub(crate) player_firm: Option<usize>,
    pub(crate) species: Vec<Species>,
    pub(crate) cultures: Vec<Culture>,
    pub(crate) pops: Vec<Pop>,
    pub(crate) firms: Vec<Firm>,
    pub(crate) market: Market,
}

/// A scenario file that could not be read or applied.
#[derive(Debug)]
pub(crate) struct ScenarioError {
    message: String,
}

impl ScenarioError {
    /// # New
    ///
    /// An error whose text is `message`.
    ///
    /// Returns that error.
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self { message: message.into() }
    }
}

impl std::fmt::Display for ScenarioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// # Default Tier
///
/// The tier [`DemoDesire::new`] starts on.
///
/// Returns 1.
fn default_tier() -> usize {
    1
}

/// # Default Priority
///
/// The priority [`DemoDesire::new`] starts on.
///
/// Returns 1.
fn default_priority() -> isize {
    1
}

/// # Default One
///
/// A missing desire scale or good efficiency.
///
/// Returns 1.
fn default_one() -> f64 {
    1.0
}

#[derive(Deserialize)]
struct DesireFile {
    #[serde(default)]
    desires: Vec<PlatonicRow>,
}

#[derive(Deserialize)]
struct PlatonicRow {
    id: usize,
    name: String,
    #[serde(default)]
    decay: f64,
    #[serde(default)]
    scalar: Option<String>,
    #[serde(default = "default_one")]
    scale: f64,
    #[serde(default)]
    goods: Vec<GoodRow>,
}

#[derive(Deserialize)]
struct GoodRow {
    good: String,
    #[serde(default = "default_one")]
    efficiency: f64,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    /// Omitted leaves the implicit share. `0` is stored as a share of none.
    #[serde(default)]
    minimum: Option<f64>,
}

#[derive(Deserialize)]
struct SpeciesFile {
    #[serde(default)]
    species: Vec<SpeciesRow>,
}

#[derive(Deserialize)]
struct SpeciesRow {
    id: usize,
    name: String,
    #[serde(default)]
    desires: Vec<DemoLink>,
}

#[derive(Deserialize)]
struct CultureFile {
    #[serde(default)]
    cultures: Vec<CultureRow>,
}

#[derive(Deserialize)]
struct CultureRow {
    id: usize,
    name: String,
    #[serde(default)]
    desires: Vec<DemoLink>,
}

#[derive(Deserialize)]
struct DemoLink {
    id: usize,
    desire: String,
    #[serde(default = "default_tier")]
    tier: usize,
    #[serde(default = "default_priority")]
    priority: isize,
    amount: f64,
}

#[derive(Deserialize)]
struct PopFile {
    #[serde(default)]
    pops: Vec<PopRow>,
}

#[derive(Deserialize)]
struct PopRow {
    id: usize,
    species: String,
    #[serde(default)]
    culture: Option<String>,
    /// Omitted keeps the one household from [`Pop::new`].
    #[serde(default)]
    households: Option<f64>,
    #[serde(default)]
    lines: Vec<LineRow>,
    /// Exported 5-axis personality. Omitted draws from the pop id.
    #[serde(default)]
    personality: Option<simpler_economy::game::personality::Personality>,
    /// Exported property, goods and coin, by good name.
    #[serde(default)]
    stock: Vec<StockRow>,
    /// Exported coin set aside as savings, by good name.
    #[serde(default)]
    savings: Vec<StockRow>,
    /// Exported household composition.
    #[serde(default)]
    household: Option<HouseholdRow>,
    #[serde(default)]
    religion: Option<usize>,
    /// none, soldier, conscript or government_agent.
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    bank_deposits: Option<f64>,
    #[serde(default)]
    time_preference: Option<f64>,
}

#[derive(Deserialize)]
struct HouseholdRow {
    count: f64,
    #[serde(default)]
    adult: Option<f64>,
    #[serde(default)]
    elder: Option<f64>,
    #[serde(default)]
    child: Option<f64>,
    #[serde(default)]
    adult_mf: Option<f64>,
    #[serde(default)]
    elder_mf: Option<f64>,
    #[serde(default)]
    child_mf: Option<f64>,
    #[serde(default)]
    adult_labor: Option<f64>,
    #[serde(default)]
    elder_labor: Option<f64>,
    #[serde(default)]
    child_labor: Option<f64>,
    #[serde(default)]
    partnership_rate: Option<f64>,
}

#[derive(Deserialize)]
struct LineRow {
    process: String,
    #[serde(default)]
    target: Option<f64>,
    #[serde(default)]
    inputs: Vec<String>,
    /// Exported lines say they keep their slot order.
    #[serde(default)]
    slots: bool,
}

#[derive(Deserialize)]
struct MarketFile {
    id: usize,
    #[serde(default)]
    currencies: Vec<String>,
    #[serde(default)]
    pops: Option<Vec<usize>>,
    #[serde(default)]
    friction: Option<f64>,
    /// Exported turn. Omitted starts at 0.
    #[serde(default)]
    turn: Option<u64>,
    #[serde(default)]
    day_seed: Option<u64>,
    #[serde(default)]
    time_price: Option<f64>,
    #[serde(default)]
    highest_pop_id: Option<usize>,
    /// Exported firms on the market, including ids of firms that closed.
    #[serde(default)]
    firms: Option<Vec<usize>>,
    /// Exported active partnerships, pairs of firm ids.
    #[serde(default)]
    active_partnerships: Vec<Vec<usize>>,
    /// Exported stored prices by good name.
    #[serde(default)]
    prices: Vec<StockRow>,
    #[serde(default)]
    tech_unlocked: Option<Vec<usize>>,
    #[serde(default)]
    tech_experience: Vec<TechRow>,
}

#[derive(Deserialize)]
struct FirmFile {
    #[serde(default)]
    firms: Vec<FirmRow>,
}

#[derive(Deserialize)]
struct FirmRow {
    id: usize,
    name: String,
    #[serde(default)]
    owners: Vec<usize>,
    #[serde(default)]
    lines: Vec<FirmLineRow>,
    #[serde(default)]
    stock: Vec<StockRow>,
    /// Exported share units by holder. When present, replaces legacy owners.
    #[serde(default)]
    shareholders: Vec<toml::Value>,
    /// True when the export wrote shareholders, even if the list is empty.
    #[serde(default)]
    shareholders_written: bool,
    #[serde(default)]
    shares_outstanding: Option<f64>,
    #[serde(default)]
    structure: Option<simpler_economy::game::firm_structure::FirmStructure>,
    #[serde(default)]
    max_shares_per_member: Option<f64>,
    #[serde(default)]
    personality: Option<simpler_economy::game::personality::Personality>,
    #[serde(default)]
    econ_modules: Vec<ModuleRow>,
    #[serde(default)]
    dead: Option<bool>,
    #[serde(default)]
    age: Option<u32>,
    #[serde(default)]
    time_preference: Option<f64>,
    #[serde(default)]
    tech_unlocked: Option<Vec<usize>>,
    #[serde(default)]
    tech_experience: Vec<TechRow>,
}

#[derive(Deserialize)]
struct TechRow {
    tech: usize,
    experience: f64,
}


#[derive(Deserialize)]
struct ModuleRow {
    kind: String,
    #[serde(default)]
    foreign: bool,
    #[serde(default)]
    idle_days: u32,
    #[serde(default)]
    idle_limit: u32,
    #[serde(default)]
    imported: f64,
    #[serde(default)]
    exported: f64,
    #[serde(default)]
    deposits: Vec<ActorAmount>,
    #[serde(default)]
    pending_withdrawals: Vec<ActorAmount>,
    #[serde(default)]
    loans: Vec<LoanRow>,
    #[serde(default)]
    deposit_rate: Option<f64>,
    #[serde(default)]
    loan_rate: Option<f64>,
    #[serde(default)]
    reserve_ratio: Option<f64>,
    #[serde(default)]
    references: Vec<GoodAmount>,
    #[serde(default)]
    lots: Vec<LotRow>,
    #[serde(default)]
    loss_days: u32,
    #[serde(default)]
    age_days: u32,
    #[serde(default)]
    low_capital_days: u32,
    #[serde(default)]
    ema_profit: f64,
    #[serde(default)]
    lifetime_net: f64,
}

#[derive(Deserialize)]
struct ActorAmount {
    actor: String,
    amount: f64,
}

#[derive(Deserialize)]
struct GoodAmount {
    good: usize,
    amount: f64,
}

#[derive(Deserialize)]
struct LotRow {
    good: usize,
    held_qty: f64,
    #[serde(default)]
    cost_basis: f64,
    #[serde(default)]
    age_days: f64,
}

#[derive(Deserialize)]
struct LoanRow {
    borrower: String,
    principal: f64,
    rate: f64,
    #[serde(default)]
    term_days: u32,
    #[serde(default)]
    age: u32,
    #[serde(default)]
    arrears: u32,
    #[serde(default)]
    daily_payment: f64,
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct StockRow {
    good: String,
    amount: f64,
}

#[derive(Deserialize)]
struct FirmLineRow {
    process: String,
    #[serde(default)]
    target: Option<f64>,
    #[serde(default)]
    inputs: Vec<String>,
}

/// # Load Scenario
///
/// Species, cultures, pops, firms, and the market in `dir`, named against `factuals`.
///
/// `goods.toml` and `processes.toml` are inserted into `factuals` first.
/// `dir` also holds `desires.toml`, `species.toml`, `cultures.toml`,
/// `pops.toml`, `market.toml`, and `firms.toml`. Good and process names
/// resolve against that combined set. A species or culture desire is derived
/// from the platonic desire it names. A pop copies both. A job of more than
/// two lines is an error. Returns that stand-up.
pub(crate) fn load_scenario(dir: &Path, factuals: &mut Factuals) -> Result<Scenario, ScenarioError> {
    // An exported scenario folder is a whole world, already loaded by the caller.
    if !dir.join(EXPORT_MARKER).exists() {
        load_goods(&dir.join("goods.toml"), factuals)?;
        load_processes(&dir.join("processes.toml"), factuals)?;
    }
    // The scenario's external market lays over the world's, when it has one.
    factuals
        .merge_external_market(dir.join("external_market.toml"))
        .map_err(|err| ScenarioError::new(err.to_string()))?;
    let goods = name_index(
        factuals.goods.iter().map(|(id, good)| (*id, good.name.as_str())),
        "good",
    )?;
    let processes = name_index(
        factuals.processes.iter().map(|(id, process)| (*id, process.name.as_str())),
        "process",
    )?;
    // Platonic desires first, so a species or culture can derive from a name.
    let desires = load_platonic(&dir.join("desires.toml"), &goods)?;
    let species = load_species(&dir.join("species.toml"), &desires)?;
    let cultures = load_cultures(&dir.join("cultures.toml"), &desires)?;
    let pops = load_pops(&dir.join("pops.toml"), &species, &cultures, &processes, &goods, factuals)?;
    let mut market = load_market(&dir.join("market.toml"), &goods, &pops)?;
    let firms = load_firms(&dir.join("firms.toml"), &processes, &goods, &mut market)?;
    let turn = market_turn(&dir.join("market.toml"))?;
    let (player_pop, player_firm) = load_export_player(&dir.join(EXPORT_MARKER))?;
    Ok(Scenario { turn, player_pop, player_firm, species, cultures, pops, firms, market })
}

/// # Load Export Player
///
/// Reads player_pop and player_firm from an export marker file when
/// present. Returns (None, None) when the file does not exist or omits
/// those fields.
fn load_export_player(path: &Path) -> Result<(Option<usize>, Option<usize>), ScenarioError> {
    if !path.exists() {
        return Ok((None, None));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|err| ScenarioError::new(format!("{}: {err}", path.display())))?;
    let value: toml::Value = toml::from_str(&text)
        .map_err(|err| ScenarioError::new(format!("{}: {err}", path.display())))?;
    let id = |key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_integer())
            .and_then(|n| usize::try_from(n).ok())
    };
    Ok((id("player_pop"), id("player_firm")))
}

/// # Load Goods
///
/// Inserts the goods in `path` into `factuals`.
///
/// A repeated id or name is an error. Returns once those goods are stored.
fn load_goods(path: &Path, factuals: &mut Factuals) -> Result<(), ScenarioError> {
    let loaded = Good::load_from_path(path).map_err(|err| {
        ScenarioError::new(format!("{}: {err}", path.display()))
    })?;
    for (id, good) in loaded {
        if factuals.goods.contains_key(&id) {
            return Err(ScenarioError::new(format!(
                "{}: good id {id} is already loaded",
                path.display()
            )));
        }
        if factuals.goods.values().any(|other| other.name == good.name) {
            return Err(ScenarioError::new(format!(
                "{}: good name {} is used twice",
                path.display(), good.name
            )));
        }
        factuals.goods.insert(id, good);
    }
    Ok(())
}

/// # Load Processes
///
/// Inserts the processes in `path` into `factuals`.
///
/// Good ids are checked against the goods already stored. A repeated id or
/// name is an error. The tech tree then links again, see
/// [`Factuals::link_techs`], so a process may name a tech. Returns once
/// those processes are stored.
fn load_processes(path: &Path, factuals: &mut Factuals) -> Result<(), ScenarioError> {
    let loaded = Process::load_from_path(path, &factuals.goods).map_err(|err| {
        ScenarioError::new(format!("{}: {err}", path.display()))
    })?;
    for (id, process) in loaded {
        if factuals.processes.contains_key(&id) {
            return Err(ScenarioError::new(format!(
                "{}: process id {id} is already loaded",
                path.display()
            )));
        }
        if factuals.processes.values().any(|other| other.name == process.name) {
            return Err(ScenarioError::new(format!(
                "{}: process name {} is used twice",
                path.display(), process.name
            )));
        }
        factuals.processes.insert(id, process);
    }
    // A process may name a tech, so the tree links again.
    factuals.link_techs().map_err(|err| ScenarioError::new(format!("{}: {err}", path.display())))?;
    Ok(())
}

/// # Load Platonic
///
/// The platonic desires in `path`, keyed by name.
///
/// `goods` resolves bucket names. Id 0 is reserved. A repeated id or name,
/// or an empty bucket, is an error. Returns that map.
fn load_platonic(path: &Path, goods: &HashMap<String, usize>) -> Result<HashMap<String, PlatonicDesire>, ScenarioError> {
    let file: DesireFile = read_toml(path)?;
    let mut desires = HashMap::new();
    for row in file.desires {
        if desires.values().any(|desire: &PlatonicDesire| desire.id == row.id) {
            return Err(ScenarioError::new(format!("{}: desire id {} is repeated", path.display(), row.id)));
        }
        if desires.contains_key(&row.name) {
            return Err(ScenarioError::new(format!("{}: desire name {} is used twice", path.display(), row.name)));
        }
        let name = row.name.clone();
        desires.insert(name, build_platonic(path, row, goods)?);
    }
    Ok(desires)
}

/// # Build Platonic
///
/// One platonic desire.
///
/// `path` names the file in an error. `goods` resolves the bucket. Decay is
/// from 0 to 1. An omitted scalar is [`ScalingFactor::All`]. Returns that desire.
fn build_platonic(path: &Path, row: PlatonicRow, goods: &HashMap<String, usize>) -> Result<PlatonicDesire, ScenarioError> {
    if row.id == 0 {
        return Err(ScenarioError::new(format!("{}: desire id 0 is reserved", path.display())));
    }
    if row.name.is_empty() {
        return Err(ScenarioError::new(format!("{}: a desire needs a name", path.display())));
    }
    if !row.decay.is_finite() || !(0.0..=1.0).contains(&row.decay) {
        return Err(ScenarioError::new(format!(
            "{}: desire {} decay must be from 0 to 1",
            path.display(), row.name
        )));
    }
    if !row.scale.is_finite() {
        return Err(ScenarioError::new(format!("{}: desire {} scale is not finite", path.display(), row.name)));
    }
    if row.goods.is_empty() {
        return Err(ScenarioError::new(format!("{}: desire {} needs a good", path.display(), row.name)));
    }
    let scalar = match &row.scalar {
        Some(name) => scaling(path, &row.name, name, row.scale)?,
        None => ScalingFactor::All(row.scale),
    };
    let mut desire = PlatonicDesire::new(row.id).with_decay(row.decay).with_scalar(scalar);
    for good in &row.goods {
        let id = lookup(goods, &good.good, "good")
            .map_err(|err| ScenarioError::new(format!("{}: {err}", path.display())))?;
        if desire.bucket.iter().any(|target| target.good == id) {
            return Err(ScenarioError::new(format!(
                "{}: desire {} repeats {}",
                path.display(), row.name, good.good
            )));
        }
        if !good.efficiency.is_finite() || good.efficiency <= 0.0 {
            return Err(ScenarioError::new(format!(
                "{}: desire {} good {} needs a positive efficiency",
                path.display(), row.name, good.good
            )));
        }
        let mut target = DesireTarget::new(id, desire_kind(path, &row.name, &good.kind)?, good.efficiency);
        if let Some(minimum) = good.minimum {
            if !minimum.is_finite() || minimum < 0.0 {
                return Err(ScenarioError::new(format!(
                    "{}: desire {} good {} minimum must be 0 or more",
                    path.display(),
                    row.name,
                    good.good
                )));
            }
            target = target.with_min(minimum);
        }
        desire = desire.with_good(target);
    }
    Ok(desire)
}

/// # Load Species
///
/// The species in `path`.
///
/// `desires` resolves each demographic desire by platonic name. A repeated
/// species id or name is an error. Returns those species.
fn load_species(path: &Path, desires: &HashMap<String, PlatonicDesire>) -> Result<Vec<Species>, ScenarioError> {
    let file: SpeciesFile = read_toml(path)?;
    let mut species: Vec<Species> = Vec::new();
    for row in file.species {
        if row.name.is_empty() {
            return Err(ScenarioError::new(format!("{}: a species needs a name", path.display())));
        }
        if species.iter().any(|other| other.id == row.id) {
            return Err(ScenarioError::new(format!("{}: species id {} is repeated", path.display(), row.id)));
        }
        if species.iter().any(|other| other.name == row.name) {
            return Err(ScenarioError::new(format!("{}: species name {} is used twice", path.display(), row.name)));
        }
        let mut built = Species::new(row.id, row.name);
        for desire in demo_desires(path, row.desires, desires)? {
            built = built.with_desire(desire);
        }
        species.push(built);
    }
    Ok(species)
}

/// # Load Cultures
///
/// The cultures in `path`.
///
/// `desires` resolves each demographic desire by platonic name. A repeated
/// culture id or name is an error. Returns those cultures.
fn load_cultures(path: &Path, desires: &HashMap<String, PlatonicDesire>) -> Result<Vec<Culture>, ScenarioError> {
    let file: CultureFile = read_toml(path)?;
    let mut cultures: Vec<Culture> = Vec::new();
    for row in file.cultures {
        if row.name.is_empty() {
            return Err(ScenarioError::new(format!("{}: a culture needs a name", path.display())));
        }
        if cultures.iter().any(|other| other.id == row.id) {
            return Err(ScenarioError::new(format!("{}: culture id {} is repeated", path.display(), row.id)));
        }
        if cultures.iter().any(|other| other.name == row.name) {
            return Err(ScenarioError::new(format!("{}: culture name {} is used twice", path.display(), row.name)));
        }
        let mut built = Culture::new(row.id, row.name);
        for desire in demo_desires(path, row.desires, desires)? {
            built = built.with_desire(desire);
        }
        cultures.push(built);
    }
    Ok(cultures)
}

/// # Demo Desires
///
/// Demographic desires derived from `rows`.
///
/// `path` names the file in an error. `desires` is the platonic map. A
/// repeated demographic id, or a name that is not platonic, is an error.
/// Returns those desires in file order.
fn demo_desires(
    path: &Path, rows: Vec<DemoLink>, desires: &HashMap<String, PlatonicDesire>,
) -> Result<Vec<DemoDesire>, ScenarioError> {
    let mut made = Vec::new();
    for row in rows {
        if made.iter().any(|desire: &DemoDesire| desire.id == row.id) {
            return Err(ScenarioError::new(format!("{}: desire id {} is repeated", path.display(), row.id)));
        }
        let platonic = desires.get(&row.desire).ok_or_else(|| {
            ScenarioError::new(format!("{}: desire {} is not in desires.toml", path.display(), row.desire))
        })?;
        made.push(derive_demo(path, &row, platonic)?);
    }
    Ok(made)
}

/// # Derive Demo
///
/// The demographic desire `row` takes from `platonic`.
///
/// The bucket is the whole platonic bucket. `tier` is recorded on the
/// platonic desire when it does not already allow that tier. Amount is at
/// least 1. Returns that demographic desire.
fn derive_demo(path: &Path, row: &DemoLink, platonic: &PlatonicDesire) -> Result<DemoDesire, ScenarioError> {
    if !row.amount.is_finite() || row.amount < 1.0 {
        return Err(ScenarioError::new(format!(
            "{}: desire {} amount must be at least 1",
            path.display(), row.desire
        )));
    }
    if row.tier > 2 {
        return Err(ScenarioError::new(format!(
            "{}: desire {} tier must be 0, 1, or 2",
            path.display(), row.desire
        )));
    }
    // The platonic list is the tiers this desire is allowed to use.
    let mut source = platonic.clone();
    if !source.tiers.contains(&row.tier) {
        source = source.with_tier(row.tier);
    }
    let goods: Vec<usize> = source.bucket.iter().map(|target| target.good).collect();
    Ok(source.derive_demographic_desire(row.id, row.tier, row.amount, goods, row.priority))
}

/// # Scaling
///
/// The scalar named `name` at `scale`.
///
/// `path` and `desire` name the file and desire in an error. `fixed`,
/// `all`, `household`, `adults`, `children`, `elders`, and `labor` are
/// the names. Returns that factor.
fn scaling(path: &Path, desire: &str, name: &str, scale: f64) -> Result<ScalingFactor, ScenarioError> {
    match name {
        "fixed" => Ok(ScalingFactor::Fixed(scale)),
        "all" => Ok(ScalingFactor::All(scale)),
        "household" => Ok(ScalingFactor::Household(scale)),
        "adults" => Ok(ScalingFactor::Adults(scale)),
        "children" => Ok(ScalingFactor::Children(scale)),
        "elders" => Ok(ScalingFactor::Elders(scale)),
        "labor" => Ok(ScalingFactor::Labor(scale)),
        other => Err(ScenarioError::new(format!(
            "{}: desire {desire} scalar {other} is not a known scalar",
            path.display()
        ))),
    }
}

/// # Desire Kind
///
/// Consume or use for one desire good.
///
/// An omitted kind is consume. `path` and `desire` name the file and
/// desire in an error. Returns that kind.
fn desire_kind(path: &Path, desire: &str, kind: &Option<String>) -> Result<DesireTargetType, ScenarioError> {
    match kind.as_deref().unwrap_or("consume") {
        "consume" => Ok(DesireTargetType::Consume),
        "use" => Ok(DesireTargetType::Use),
        other => Err(ScenarioError::new(format!(
            "{}: desire {desire} type {other} is not consume or use",
            path.display()
        ))),
    }
}

/// # Load Pops
///
/// The pops in `path`.
///
/// `species` and `cultures` supply desires. `processes` and `goods` resolve
/// the job. `factuals` says which process is labor. A repeated pop id is an
/// error. More than two lines is an error. One labor line takes the second
/// slot. Any other single line takes the first. Returns those pops.
fn load_pops(
    path: &Path, species: &[Species], cultures: &[Culture], processes: &HashMap<String, usize>,
    goods: &HashMap<String, usize>, factuals: &Factuals,
) -> Result<Vec<Pop>, ScenarioError> {
    let file: PopFile = read_toml(path)?;
    let mut pops: Vec<Pop> = Vec::new();
    for row in file.pops {
        if pops.iter().any(|other| other.id == row.id) {
            return Err(ScenarioError::new(format!("{}: pop id {} is repeated", path.display(), row.id)));
        }
        let kind = species.iter().find(|species| species.name == row.species).ok_or_else(|| {
            ScenarioError::new(format!("{}: species {} is not in species.toml", path.display(), row.species))
        })?;
        if row.lines.len() > 2 {
            return Err(ScenarioError::new(format!(
                "{}: pop {} has {} job lines and a job holds 2",
                path.display(), row.id, row.lines.len()
            )));
        }
        let mut lines = [JobLine::new(0, None, Vec::new()), JobLine::new(0, None, Vec::new())];
        if row.lines.len() == 1 && !row.lines[0].slots {
            let line = build_line(path, &row.lines[0], processes, goods)?;
            let labor = factuals
                .get_process(line.process)
                .is_some_and(|process| process.is_labor());
            if labor {
                lines[1] = line;
            } else {
                lines[0] = line;
            }
        } else {
            for (slot, line) in row.lines.iter().enumerate() {
                lines[slot] = build_line(path, line, processes, goods)?;
            }
        }
        let mut pop = Pop::new(row.id);
        pop.personality = simpler_economy::game::personality::Personality::drawn(
            simpler_economy::playstate::POP_PERSONALITY_SALT ^ (row.id as u64),
        );
        // Desire amounts use the household count, so the count is set first.
        if let Some(count) = row.households {
            if !count.is_finite() || count <= 0.0 {
                return Err(ScenarioError::new(format!(
                    "{}: pop {} households must be above 0",
                    path.display(),
                    row.id
                )));
            }
            pop.demographics.household = Household::with_count(count);
            pop.pre_growth_population = pop.demographics.total_population();
        }
        pop.demographics.species = kind.id;
        copy_desires(&mut pop, DemographicSource::Species(kind.id), &kind.desires);
        if let Some(name) = &row.culture {
            let culture = cultures.iter().find(|culture| culture.name == *name).ok_or_else(|| {
                ScenarioError::new(format!("{}: culture {name} is not in cultures.toml", path.display()))
            })?;
            pop.demographics.culture = culture.id;
            copy_desires(&mut pop, DemographicSource::Culture(culture.id), &culture.desires);
        }
        pop.job = Job::new(lines);
        if let Some(personality) = row.personality {
            pop.personality = personality;
        }
        if let Some(h) = &row.household {
            let hh = &mut pop.demographics.household;
            hh.count = h.count;
            if let Some(v) = h.adult { hh.adult = v; }
            if let Some(v) = h.elder { hh.elder = v; }
            if let Some(v) = h.child { hh.child = v; }
            if let Some(v) = h.adult_mf { hh.adult_mf = v; }
            if let Some(v) = h.elder_mf { hh.elder_mf = v; }
            if let Some(v) = h.child_mf { hh.child_mf = v; }
            if let Some(v) = h.adult_labor { hh.adult_labor = v; }
            if let Some(v) = h.elder_labor { hh.elder_labor = v; }
            if let Some(v) = h.child_labor { hh.child_labor = v; }
            if let Some(v) = h.partnership_rate { hh.partnership_rate = v; }
            pop.pre_growth_population = pop.demographics.total_population();
        }
        if let Some(religion) = row.religion {
            pop.set_religion(religion, factuals);
        }
        if let Some(role) = &row.role {
            use simpler_economy::game::pop::PopRole;
            pop.role = match role.as_str() {
                "soldier" => PopRole::Soldier,
                "conscript" => PopRole::Conscript,
                "government_agent" => PopRole::GovernmentAgent,
                "politico" => PopRole::Politico,
                "owner" => PopRole::Owner,
                _ => PopRole::None,
            };
        }
        if let Some(v) = row.bank_deposits {
            pop.set_bank_deposits(v);
        }
        if let Some(v) = row.time_preference {
            pop.time_preference = v;
        }
        for stock in row.stock.iter().chain(row.savings.iter()) {
            let good = lookup(&goods, &stock.good, "good").map_err(|err| {
                ScenarioError::new(format!("{}: {err}", path.display()))
            })?;
            if !stock.amount.is_finite() || stock.amount < 0.0 {
                return Err(ScenarioError::new(format!("{}: pop {} stock {} must be 0 or more", path.display(), row.id, stock.good)));
            }
            pop.property.entry(good).or_default().quantity += stock.amount;
        }
        pops.push(pop);
    }
    Ok(pops)
}

/// # Build Line
///
/// One job line.
///
/// `path` names the file in an error. `processes` and `goods` resolve the
/// process and any optional inputs. Returns that line.
fn build_line(
    path: &Path, line: &LineRow, processes: &HashMap<String, usize>, goods: &HashMap<String, usize>,
) -> Result<JobLine, ScenarioError> {
    let process = if line.process == "none" { 0 } else { processes.get(&line.process).copied().ok_or_else(|| {
        ScenarioError::new(format!("{}: process {} is not in the world", path.display(), line.process))
    })? };
    let mut inputs = Vec::new();
    for name in &line.inputs {
        inputs.push(lookup(goods, name, "good").map_err(|err| {
            ScenarioError::new(format!("{}: {err}", path.display()))
        })?);
    }
    Ok(JobLine::new(process, line.target, inputs))
}

/// # Copy Desires
///
/// Puts `desires` onto `pop` from `source`.
///
/// Desires are ordered by tier, then priority, then id. Each is appended
/// to its tier.
fn copy_desires(pop: &mut Pop, source: DemographicSource, desires: &HashMap<usize, DemoDesire, impl std::hash::BuildHasher>) {
    let mut ordered: Vec<_> = desires.values().collect();
    ordered.sort_by_key(|desire| (desire.tier, desire.priority, desire.id));
    let copied: Vec<_> = ordered
        .iter()
        .map(|desire| (desire.tier, desire.create_desire(pop, source)))
        .collect();
    for (tier, desire) in copied {
        pop.desires[tier].push(desire);
    }
}

/// # Load Market
///
/// The market in `path`.
///
/// `goods` resolves currency names. `pops` are the loaded pops. An omitted
/// pop list is every pop, lowest id first. A named pop that was not loaded
/// is an error. An omitted friction leaves the market at 0. A friction
/// below 0 is an error. Returns that market.
fn load_market(path: &Path, goods: &HashMap<String, usize>, pops: &[Pop]) -> Result<Market, ScenarioError> {
    let file: MarketFile = read_toml(path)?;
    let members = match file.pops {
        Some(ids) => ids,
        None => {
            let mut ids: Vec<usize> = pops.iter().map(|pop| pop.id).collect();
            ids.sort_unstable();
            ids
        }
    };
    let mut market = Market::new(file.id);
    for name in &file.currencies {
        market.currencies.push(lookup(goods, name, "good").map_err(|err| {
            ScenarioError::new(format!("{}: {err}", path.display()))
        })?);
    }
    for id in members {
        if !pops.iter().any(|pop| pop.id == id) {
            return Err(ScenarioError::new(format!("{}: pop {id} is not in pops.toml", path.display())));
        }
        market.pops.insert(id);
    }
    if let Some(friction) = file.friction {
        if !friction.is_finite() || friction < 0.0 {
            return Err(ScenarioError::new(format!(
                "{}: friction must be 0 or more",
                path.display()
            )));
        }
        market.friction = friction;
    }
    if let Some(seed) = file.day_seed {
        market.day_seed = seed;
    }
    if let Some(price) = file.time_price {
        market.time_price = price;
    }
    if let Some(id) = file.highest_pop_id {
        market.highest_pop_id = id;
    }
    if let Some(firms) = &file.firms {
        market.firms.extend(firms.iter().copied());
    }
    for pair in &file.active_partnerships {
        if pair.len() == 2 {
            market.active_partnerships.insert((pair[0].min(pair[1]), pair[0].max(pair[1])));
        }
    }
    for price in &file.prices {
        let good = lookup(goods, &price.good, "good").map_err(|err| {
            ScenarioError::new(format!("{}: {err}", path.display()))
        })?;
        market.amv.insert(good, price.amount);
    }
    if let Some(unlocked) = &file.tech_unlocked {
        market.tech.unlocked.extend(unlocked.iter().copied());
    }
    for row in &file.tech_experience {
        market.tech.experience.insert(row.tech, row.experience);
    }
    Ok(market)
}

/// # Load Firms
///
/// The firms in `path`, and their membership on `market`.
///
/// `processes` and `goods` resolve each line. A repeated firm id is an
/// error. `owners` names the pops that hold the firm. The market records
/// those rights. One owner holds all of it. Several owners hold equal
/// parts, and the last part is whatever is left so the total is 1.
/// An empty owner list, pop 0, a repeated pop, or a pop that is not on
/// `market` is an error. `stock` is opening property. A missing good, a
/// repeated good, or an amount that is not above 0 is an error. Each firm
/// is added to `market`. Returns those firms.
fn load_firms(
    path: &Path, processes: &HashMap<String, usize>, goods: &HashMap<String, usize>, market: &mut Market,
) -> Result<Vec<Firm>, ScenarioError> {
    let file: FirmFile = read_toml(path)?;
    let mut firms = Vec::new();
    for row in file.firms {
        if firms.iter().any(|other: &Firm| other.id == row.id) {
            return Err(ScenarioError::new(format!("{}: firm id {} is repeated", path.display(), row.id)));
        }
        let explicit = row.shareholders_written || !row.shareholders.is_empty() || row.shares_outstanding.is_some();
        if row.owners.is_empty() && !explicit {
            return Err(ScenarioError::new(format!("{}: firm {} has no owner", path.display(), row.id)));
        }
        let mut seen = Vec::new();
        for pop in row.owners.iter().filter(|_| !explicit) {
            if *pop == 0 {
                return Err(ScenarioError::new(format!(
                    "{}: firm {} owner 0 is not a pop",
                    path.display(),
                    row.id
                )));
            }
            if seen.contains(pop) {
                return Err(ScenarioError::new(format!(
                    "{}: firm {} owner {pop} is repeated",
                    path.display(),
                    row.id
                )));
            }
            seen.push(*pop);
            if !market.pops.contains(pop) {
                return Err(ScenarioError::new(format!(
                    "{}: firm {} owner {pop} is not in pops.toml",
                    path.display(),
                    row.id
                )));
            }
        }
        let mut production_line = Vec::new();
        for line in &row.lines {
            production_line.push(build_firm_line(path, line, processes, goods)?);
        }
        let mut firm = Firm::new(row.id, row.name);
        firm.personality = simpler_economy::game::personality::Personality::drawn(
            simpler_economy::playstate::FIRM_PERSONALITY_SALT ^ (row.id as u64),
        );
        firm.set_production_lines(production_line);
        let mut seen_goods = Vec::new();
        for stock in &row.stock {
            if !stock.amount.is_finite() || stock.amount <= 0.0 {
                return Err(ScenarioError::new(format!(
                    "{}: firm {} stock {} must be above 0",
                    path.display(),
                    row.id,
                    stock.good
                )));
            }
            let good = lookup(goods, &stock.good, "good").map_err(|err| {
                ScenarioError::new(format!("{}: {err}", path.display()))
            })?;
            if seen_goods.contains(&good) {
                return Err(ScenarioError::new(format!(
                    "{}: firm {} stock {} is repeated",
                    path.display(),
                    row.id,
                    stock.good
                )));
            }
            seen_goods.push(good);
            firm.property
                .insert(good, FirmPRow::new().with_quantity(stock.amount));
        }
        if let Some(personality) = row.personality {
            firm.personality = personality;
        }
        if let Some(structure) = row.structure {
            firm.structure = structure;
        }
        if let Some(v) = row.max_shares_per_member {
            firm.max_shares_per_member = v;
        }
        if let Some(v) = row.dead {
            firm.dead = v;
        }
        if let Some(v) = row.age {
            firm.age = v;
        }
        if let Some(v) = row.time_preference {
            firm.time_preference = v;
        }
        if let Some(unlocked) = &row.tech_unlocked {
            firm.tech.unlocked.extend(unlocked.iter().copied());
        }
        for tech in &row.tech_experience {
            firm.tech.experience.insert(tech.tech, tech.experience);
        }
        for module in &row.econ_modules {
            firm.econ_modules.push(build_module(path, module)?);
        }
        if explicit {
            // Share goods and holdings are placed once every actor exists,
            // see crate::scenario_state::apply_shareholders.
            firm.shares_outstanding = row.shares_outstanding.unwrap_or(0.0).max(1.0);
        }
        // The last owner takes the remainder, so the parts add to 1.
        let count = row.owners.len();
        if explicit {
            market.firms.insert(firm.id);
            firms.push(firm);
            continue;
        }
        let mut given = 0.0;
        for (index, pop) in row.owners.iter().enumerate() {
            let fraction = if index + 1 == count {
                1.0 - given
            } else {
                let part = 1.0 / count as f64;
                given += part;
                part
            };
            market.issue_ownership(OwnershipSubject::Firm(row.id), *pop, fraction);
        }
        market.firms.insert(firm.id);
        firms.push(firm);
    }
    Ok(firms)
}

/// # Build Firm Line
///
/// One production line.
///
/// `path` names the file in an error. `processes` and `goods` resolve the
/// process and any optional inputs. An omitted target runs as many
/// iterations as the inputs allow. Returns that line.
fn build_firm_line(
    path: &Path, line: &FirmLineRow, processes: &HashMap<String, usize>, goods: &HashMap<String, usize>,
) -> Result<ProductionLine, ScenarioError> {
    let process = processes.get(&line.process).copied().ok_or_else(|| {
        ScenarioError::new(format!("{}: process {} is not in the world", path.display(), line.process))
    })?;
    let mut inputs = Vec::new();
    for name in &line.inputs {
        inputs.push(lookup(goods, name, "good").map_err(|err| {
            ScenarioError::new(format!("{}: {err}", path.display()))
        })?);
    }
    Ok(ProductionLine {
        process,
        target: line.target,
        inputs,
        attempted: 0.0,
        completed: 0.0,
    })
}

/// # Name Index
///
/// `pairs` of id and name, keyed by name.
///
/// A repeated name is an error naming `kind`. Returns that map.
fn name_index<'a>(pairs: impl Iterator<Item = (usize, &'a str)>, kind: &str) -> Result<HashMap<String, usize>, ScenarioError> {
    let mut index = HashMap::new();
    for (id, name) in pairs {
        if index.insert(name.to_string(), id).is_some() {
            return Err(ScenarioError::new(format!("{kind} name {name} is used twice")));
        }
    }
    Ok(index)
}

/// # Lookup
///
/// The id of `name` in `index`.
///
/// A missing name is an error naming `kind`. Returns that id.
fn lookup(index: &HashMap<String, usize>, name: &str, kind: &str) -> Result<usize, ScenarioError> {
    index.get(name).copied().ok_or_else(|| ScenarioError::new(format!("{kind} {name} is not in the world")))
}

/// # Read Toml
///
/// `path` parsed as `T`.
///
/// A missing file or a document that does not match `T` is an error.
/// Returns that value.
fn read_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, ScenarioError> {
    let text = std::fs::read_to_string(path)
        .map_err(|err| ScenarioError::new(format!("read {}: {err}", path.display())))?;
    toml::from_str(&text).map_err(|err| ScenarioError::new(format!("parse {}: {err}", path.display())))
}

/// # Market Turn
///
/// The `turn` stored in `market.toml`, or 0 when it is left out.
fn market_turn(path: &Path) -> Result<u64, ScenarioError> {
    let file: MarketFile = read_toml(path)?;
    Ok(file.turn.unwrap_or(0))
}

/// # Parse Actor
///
/// `"pop:30"`, `"firm:2"`, `"nation:1"` or `"institution:1"`.
pub(crate) fn parse_actor(text: &str) -> Option<simpler_economy::game::actor::Actor> {
    use simpler_economy::game::actor::Actor;
    let (kind, id) = text.split_once(':')?;
    let id: usize = id.trim().parse().ok()?;
    match kind.trim() {
        "pop" => Some(Actor::Pop(id)),
        "firm" => Some(Actor::Firm(id)),
        "nation" => Some(Actor::Nation(id)),
        "institution" => Some(Actor::Institution(id)),
        _ => None,
    }
}

/// # Actor Text
///
/// The `kind:id` name of `actor`.
pub(crate) fn actor_text(actor: simpler_economy::game::actor::Actor) -> String {
    use simpler_economy::game::actor::Actor;
    match actor {
        Actor::Pop(id) => format!("pop:{id}"),
        Actor::Firm(id) => format!("firm:{id}"),
        Actor::Nation(id) => format!("nation:{id}"),
        Actor::Institution(id) => format!("institution:{id}"),
    }
}

/// # Build Module
///
/// One exported economic module of a firm.
fn build_module(path: &Path, row: &ModuleRow) -> Result<simpler_economy::game::econ_module::EconomicModule, ScenarioError> {
    use simpler_economy::game::econ_module::{Bank, BorderMerchant, DomesticMerchant, EconomicModule, Lot};
    let actor = |text: &str| {
        parse_actor(text).ok_or_else(|| ScenarioError::new(format!("{}: actor {text} is not kind:id", path.display())))
    };
    match row.kind.as_str() {
        "border_merchant" => Ok(EconomicModule::BorderMerchant(BorderMerchant {
            foreign: row.foreign,
            idle_days: row.idle_days,
            idle_limit: row.idle_limit,
            imported: row.imported,
            exported: row.exported,
            ..BorderMerchant::default()
        })),
        "bank" => {
            let mut bank = Bank::default();
            for d in &row.deposits {
                bank.deposits.insert(actor(&d.actor)?, d.amount);
            }
            for d in &row.pending_withdrawals {
                bank.pending_withdrawals.insert(actor(&d.actor)?, d.amount);
            }
            for l in &row.loans {
                bank.loans.push(simpler_economy::game::econ_module::Loan {
                    borrower: actor(&l.borrower)?,
                    principal: l.principal,
                    rate: l.rate,
                    term_days: l.term_days,
                    age: l.age,
                    arrears: l.arrears,
                    daily_payment: l.daily_payment,
                    transferred_fiduciary: 0.0,
                    kind: if l.kind.as_deref() == Some("investment") {
                        simpler_economy::game::econ_module::LoanKind::Investment
                    } else {
                        simpler_economy::game::econ_module::LoanKind::WorkingCapital
                    },
                });
            }
            if let Some(v) = row.deposit_rate { bank.deposit_rate = v; }
            if let Some(v) = row.loan_rate { bank.loan_rate = v; }
            if let Some(v) = row.reserve_ratio { bank.reserve_ratio = v; }
            bank.idle_days = row.idle_days;
            bank.loss_days = row.loss_days;
            bank.low_capital_days = row.low_capital_days;
            bank.ema_profit = row.ema_profit;
            Ok(EconomicModule::Bank(bank))
        }
        "domestic_merchant" => {
            let mut m = DomesticMerchant::default();
            for r in &row.references {
                m.references.insert(r.good, r.amount);
            }
            for l in &row.lots {
                m.lots.insert(l.good, Lot { held_qty: l.held_qty, cost_basis: l.cost_basis, age_days: l.age_days });
            }
            m.idle_days = row.idle_days;
            m.loss_days = row.loss_days;
            m.age_days = row.age_days;
            m.low_capital_days = row.low_capital_days;
            m.ema_profit = row.ema_profit;
            m.lifetime_net = row.lifetime_net;
            Ok(EconomicModule::DomesticMerchant(m))
        }
        other => Err(ScenarioError::new(format!("{}: unknown econ module {other}", path.display()))),
    }
}
