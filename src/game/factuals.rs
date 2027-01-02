use std::collections::{BTreeMap};
use crate::game::util::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::game::{
    config::{ConfigLoadError, GameConfig},
    culture::Culture,
    demographic_source::DemographicSource,
    desire::{DemoDesire, Desire},
    good::{Good, GoodLoadError},
    household::{BirthSentiment, DemographicRates},
    institution::InstitutionData,
    pop_property::DemoRow,
    process::{Process, ProcessLoadError},
    religion::{Religion, ReligionSet, NO_RELIGION},
    species::Species,
    tech::{TechLoadError, Technology},
    techtree::{TechState, TechTree},
};

/// Failed to load factuals from a world-data file.
#[derive(Debug)]
pub enum FactualsLoadError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    DuplicateGood(usize),
    DuplicateProcess(usize),
    DuplicateProcessInput { process: usize, good: usize },
    InvalidProcess(String),
    DuplicateTech(usize),
    InvalidTech(String),
    /// A religion or institution failed to load or does not match the world.
    InvalidReligion(String),
    Config(ConfigLoadError),
    /// `external_market.toml` failed to load or does not match the world.
    ExternalMarket(String),
    /// A core good that should be producible has no process that outputs it.
    UnproducibleCore { good: usize, name: String },
}

impl fmt::Display for FactualsLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "read world data: {err}"),
            Self::Toml(err) => write!(f, "parse world data: {err}"),
            Self::DuplicateGood(id) => write!(f, "duplicate good id {id} in world data"),
            Self::DuplicateProcess(id) => write!(f, "duplicate process id {id} in world data"),
            Self::DuplicateProcessInput { process, good } => write!(f, "process {process} repeats input good {good}"),
            Self::InvalidProcess(msg) => write!(f, "{msg}"),
            Self::DuplicateTech(id) => write!(f, "duplicate tech id {id} in world data"),
            Self::InvalidTech(msg) => write!(f, "{msg}"),
            Self::InvalidReligion(msg) => write!(f, "{msg}"),
            Self::ExternalMarket(msg) => write!(f, "{msg}"),
            Self::UnproducibleCore { good, name } => write!(f, "core good {good} ({name}) has no process that produces it"),
            Self::Config(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for FactualsLoadError {}

impl From<GoodLoadError> for FactualsLoadError {
    fn from(err: GoodLoadError) -> Self {
        match err {
            GoodLoadError::Io(err) => Self::Io(err),
            GoodLoadError::Toml(err) => Self::Toml(err),
            GoodLoadError::Duplicate(id) => Self::DuplicateGood(id),
        }
    }
}

impl From<ProcessLoadError> for FactualsLoadError {
    fn from(err: ProcessLoadError) -> Self {
        match err {
            ProcessLoadError::Io(err) => Self::Io(err),
            ProcessLoadError::Toml(err) => Self::Toml(err),
            ProcessLoadError::Duplicate(id) => Self::DuplicateProcess(id),
            ProcessLoadError::DuplicateInput { process, good } => {
                Self::DuplicateProcessInput { process, good }
            }
            ProcessLoadError::Invalid(msg) => Self::InvalidProcess(msg),
        }
    }
}

impl From<TechLoadError> for FactualsLoadError {
    fn from(err: TechLoadError) -> Self {
        match err {
            TechLoadError::Io(err) => Self::Io(err),
            TechLoadError::Toml(err) => Self::Toml(err),
            TechLoadError::Duplicate(id) => Self::DuplicateTech(id),
            TechLoadError::Invalid(msg) => Self::InvalidTech(msg),
        }
    }
}

/// # Factuals
///
/// This is where all the 'facts' of the world are stored, such as what goods and
/// processes exist, these rarely, if ever change, and should even be mostly the same
/// between games.
///
/// This should include Goods, Processes, Game Rules, etc.
///
/// This is as compared to 'game state' which is the current state fo the world in a
/// given game, such as the map, players, goods in the market, prices, etc.
/// One row of [`Factuals::producibility_report`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProducibilityRow {
    /// Good id.
    pub id: usize,
    /// Good name.
    pub name: String,
    /// True when at least one process outputs this good.
    pub produced: bool,
    /// True when the good is tagged auctioned.
    pub auctioned: bool,
    /// True when this is a core good that is not expected to be produced
    /// (time, land, shoreline).
    pub core_exception: bool,
}

#[derive(Debug, Clone)]
pub struct Factuals {
    pub goods: HashMap<usize, Good>,
    pub processes: HashMap<usize, Process>,
    pub species: HashMap<usize, Species>,
    pub cultures: HashMap<usize, Culture>,
    /// Every religion, keyed by id. Id [`NO_RELIGION`] is the placeholder
    /// for holding none. Loaded from `religions.toml` when reading a world
    /// folder, see [`Self::insert_religions`].
    pub religions: HashMap<usize, Religion>,
    /// Every institution's fixed definition, keyed by id. Loaded with the
    /// religions. The live state is in [`crate::game::actors::Actors`].
    pub institutions: BTreeMap<usize, InstitutionData>,
    /// Every technology, and which goods and processes each locks. Loaded
    /// from `techs.toml` when reading a world folder.
    pub tech_tree: TechTree,
    /// Gameplay tunables. Loaded from `config.toml` when reading a world folder.
    pub config: GameConfig,
    /// Auctioned good -> processes that can use it as capital, with their outputs.
    ///
    /// Built on load from process definitions. One auctioned good can have
    /// several uses (land-use, farmland, etc.). Opportunity cost and share
    /// dividend valuation are left for later.
    pub auction_uses: HashMap<usize, Vec<AuctionUse>>,
    /// The day's salt for spreading bucket demand over buyers, see
    /// [`crate::game::process::split_units`]. [`Self::pick_bucket_goods`]
    /// sets it each day.
    pub bucket_salt: u64,
    /// The outside world's prices and trade settings, loaded from
    /// `external_market.toml` when reading a world folder, then laid over by a
    /// scenario's own file, see [`Self::merge_external_market`]. `None` means
    /// no file was loaded, so the game does not trade across the border.
    pub external_market: Option<crate::game::trade::ExternalMarketData>,
    /// Cached `good -> time per unit` for base labor processes, keyed by
    /// `processes.len()` so unit tests that insert processes after a query
    /// still see up-to-date results.
    labor_time_cache: OnceLock<(usize, HashMap<usize, f64>)>,
}


/// One way an auctioned good can be used, derived from a process.
#[derive(Debug, Clone)]
pub struct AuctionUse {
    /// Process that takes the auctioned good as required capital.
    pub process: usize,
    /// Output good this use produces.
    pub output: usize,
    /// Units of `output` per unit of the auctioned capital.
    pub yield_per: f64,
}

impl Factuals {
    /// # New
    ///
    /// News up empty data.
    pub fn new() -> Self {
        Factuals {
            goods: HashMap::default(),
            processes: HashMap::default(),
            cultures: HashMap::default(),
            species: HashMap::default(),
            religions: HashMap::default(),
            institutions: BTreeMap::new(),
            tech_tree: TechTree::new(),
            config: GameConfig::default(),
            auction_uses: HashMap::default(),
            bucket_salt: 0,
            external_market: None,
            labor_time_cache: OnceLock::new(),
        }
    }

    /// # Merge External Market
    ///
    /// Lays the external market file at `path` over this world's.
    ///
    /// A world folder's `external_market.toml` gives the defaults for every
    /// tradeable good. A scenario's file of the same name overrides single
    /// values or single goods, see
    /// [`crate::game::trade::ExternalMarketData::apply_toml`]. Good names
    /// resolve against the goods loaded now, so a scenario's own goods work.
    /// A file that sets `enabled = false` switches trade off: [`Self::external_market`]
    /// becomes `None`, so no market opens, no foreign trader or merchant ever
    /// exists and no tariff is offered. (A world file that does so is
    /// not layered under: a scenario that sets `enabled = true` again starts from
    /// the default settings and lists its own goods.) A file that is not there changes nothing. With no world file the
    /// scenario's starts from the default settings. Returns the first error.
    pub fn merge_external_market(&mut self, path: impl AsRef<Path>) -> Result<(), FactualsLoadError> {
        let path = path.as_ref();
        if !path.exists() {
            return Ok(());
        }
        let mut data = self.external_market.take().unwrap_or_default();
        let result = data.apply_path(path, &self.goods);
        // A file that switches trade off leaves no external market at all.
        self.external_market = data.enabled.then_some(data);
        result.map_err(|err| FactualsLoadError::ExternalMarket(format!("{}: {err}", path.display())))
    }

    /// # Load From Path
    ///
    /// `path` is a world-data file or directory.
    ///
    /// A directory is loaded by [`Self::load_from_dir`]. A file is read and
    /// loaded by [`Self::load_from_toml`]. Returns those [`Factuals`], or the
    /// first error. Species stay empty.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, FactualsLoadError> {
        let path = path.as_ref();
        if path.is_dir() {
            Self::load_from_dir(path)
        } else {
            let text = std::fs::read_to_string(path).map_err(FactualsLoadError::Io)?;
            Self::load_from_toml(&text)
        }
    }

    /// # Core Dir
    ///
    /// The `data/core` folder holding the core goods.
    ///
    /// Prefers `data/core` next to the executable, so a portable build finds
    /// it on another machine, then `data/core` under the current folder.
    /// Falls back to the crate root from the build. Returns that folder.
    fn core_dir() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let next_to_exe = dir.join("data/core");
                if next_to_exe.join("goods.toml").exists() {
                    return next_to_exe;
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            let here = cwd.join("data/core");
            if here.join("goods.toml").exists() {
                return here;
            }
        }
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/core")
    }

    /// # Load From Dir
    ///
    /// `dir` is a world-data folder.
    ///
    /// Reads `goods.toml` through [`Good::load_from_path`], then
    /// `processes.toml` through [`Process::load_from_path`] when that file
    /// is present, then `techs.toml` through [`Technology::load_from_path`]
    /// when present, then `config.toml` when present, then `religions.toml`
    /// through [`ReligionSet::load_from_path`] when present. `config.toml`
    /// replaces [`Self::config`]. The techs are linked by
    /// [`Self::link_techs`]. The religions go in through
    /// [`Self::insert_religions`]. Returns the [`Factuals`], or the first
    /// error.
    fn load_from_dir(dir: &Path) -> Result<Self, FactualsLoadError> {
        let mut factuals = Self::new();
        // Load core first (goods 0-11 and their processes). Always present.
        let core = Self::core_dir();
        if core.join("goods.toml").exists() {
            factuals.goods = Good::load_from_path(core.join("goods.toml"))?;
        }
        // Then load the world/scenario data on top.
        let goods_path = dir.join("goods.toml");
        if goods_path.exists() {
            let world_goods = Good::load_from_path(&goods_path)?;
            factuals.goods.extend(world_goods);
        }
        let processes_path = dir.join("processes.toml");
        if processes_path.exists() {
            let world_procs = Process::load_from_path(&processes_path, &factuals.goods)?;
            factuals.processes.extend(world_procs);
        }
        let techs_path = dir.join("techs.toml");
        if techs_path.exists() {
            factuals.tech_tree.insert_techs(Technology::load_from_path(&techs_path)?)?;
        }
        let config_path = dir.join("config.toml");
        if config_path.exists() {
            factuals.config =
                GameConfig::load_from_path(&config_path).map_err(FactualsLoadError::Config)?;
        }
        let external_path = dir.join("external_market.toml");
        if external_path.exists() {
            let data = crate::game::trade::ExternalMarketData::load_from_path(&external_path, &factuals.goods)
                .map_err(|err| FactualsLoadError::ExternalMarket(format!("{}: {err}", external_path.display())))?;
            // `enabled = false` leaves no external market at all.
            factuals.external_market = data.enabled.then_some(data);
        }
        let religions_path = dir.join("religions.toml");
        if religions_path.exists() {
            let set = ReligionSet::load_from_path(&religions_path)
                .map_err(|err| FactualsLoadError::InvalidReligion(err.to_string()))?;
            factuals.insert_religions(set)?;
        }
        factuals.check_buckets()?;
        factuals.link_techs()?;
        factuals.rebuild_auction_uses();
        factuals.check_core_producibility()?;
        Ok(factuals)
    }

    /// # Load From Toml
    ///
    /// `text` is one TOML document.
    ///
    /// Starts from [`Self::new`] and merges that document through
    /// [`Self::insert_world_file`]. Returns the [`Factuals`], or the first error.
    pub fn load_from_toml(text: &str) -> Result<Self, FactualsLoadError> {
        let mut factuals = Factuals::new();
        factuals.insert_world_file(text)?;
        Ok(factuals)
    }

    /// # Insert World File
    ///
    /// `text` is one TOML document merged into these factuals.
    ///
    /// Loads goods through [`Good::load_from_toml`], then processes through
    /// [`Process::load_from_toml`], then techs through
    /// [`Technology::load_from_toml`]. A duplicate against goods, processes,
    /// or techs already stored here is an error. The techs are then linked
    /// by [`Self::link_techs`]. Returns the first error.
    fn insert_world_file(&mut self, text: &str) -> Result<(), FactualsLoadError> {
        let goods = Good::load_from_toml(text)?;
        for id in goods.keys() {
            if self.goods.contains_key(id) {
                return Err(FactualsLoadError::DuplicateGood(*id));
            }
        }
        // Validate processes against goods already stored plus this document,
        // before either map is changed.
        let mut known = self.goods.clone();
        known.extend(goods.clone());
        let processes = Process::load_from_toml(text, &known)?;
        for id in processes.keys() {
            if self.processes.contains_key(id) {
                return Err(FactualsLoadError::DuplicateProcess(*id));
            }
        }
        for process in processes.values() {
            process.check_buckets(&self.config.process).map_err(FactualsLoadError::from)?;
        }
        let techs = Technology::load_from_toml(text)?;
        self.goods.extend(goods);
        self.processes.extend(processes);
        self.tech_tree.insert_techs(techs)?;
        self.link_techs()?;
        self.rebuild_auction_uses();
        Ok(())
    }

    /// # Link Techs
    ///
    /// Checks [`Self::tech_tree`] against the goods and processes loaded,
    /// and sets each locked process's
    /// [`crate::game::process::Process::tech_source`], see
    /// [`TechTree::link`]. Call it again after adding processes. Returns the
    /// first error.
    pub fn link_techs(&mut self) -> Result<(), FactualsLoadError> {
        self.tech_tree.link(&self.goods, &mut self.processes)?;
        Ok(())
    }

    /// # Is Process Open
    ///
    /// Whether process `id` is loaded and open to `holders`, see
    /// [`TechTree::is_process_open`]. Returns that check.
    pub fn is_process_open(&self, id: usize, holders: &[&TechState]) -> bool {
        self.get_process(id).is_some_and(|process| self.tech_tree.is_process_open(process, holders))
    }

    /// # Is Good Open
    ///
    /// Whether `good` is open to `holders`, see [`TechTree::is_good_open`].
    /// Returns that check.
    pub fn is_good_open(&self, good: usize, holders: &[&TechState]) -> bool {
        self.tech_tree.is_good_open(good, holders)
    }

    /// # Check Buckets
    ///
    /// Holds every loaded process to the bucket invariant in
    /// `config.process`, see [`Process::check_buckets`]. Processes go in id
    /// order. Call it again after replacing `config`. Returns the first
    /// process that breaks it.
    pub fn check_buckets(&self) -> Result<(), FactualsLoadError> {
        let mut ids: Vec<usize> = self.processes.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            self.processes[&id].check_buckets(&self.config.process).map_err(FactualsLoadError::from)?;
        }
        Ok(())
    }

    /// Core goods that are not produced: time, land, shoreline.
    /// These are foundational or auctioned and indestructible.
    const CORE_NOT_PRODUCED: &'static [usize] = &[0, 1, 3];

    /// Core goods that must have at least one process outputting them.
    /// land use, shoreline use, longshoreman labor, port handling, cargo,
    /// clerical, managerial, bureaucracy, enforcement, military supplies.
    const CORE_MUST_PRODUCE: &'static [usize] = &[2, 4, 5, 6, 7, 8, 9, 10, 11];

    /// # Check Core Producibility
    ///
    /// After a full load, every core good that should be makeable has at
    /// least one process that outputs it. Time, land, and shoreline are
    /// the exceptions: they are foundational or auctioned and not produced.
    ///
    /// Returns the first core good that has no producing process.
    pub fn check_core_producibility(&self) -> Result<(), FactualsLoadError> {
        let produced = self.produced_goods();
        for &id in Self::CORE_MUST_PRODUCE {
            if !produced.contains(&id) {
                let name = self.goods.get(&id).map(|g| g.name.clone()).unwrap_or_else(|| "?".into());
                return Err(FactualsLoadError::UnproducibleCore { good: id, name });
            }
        }
        Ok(())
    }

    /// # Produced Goods
    ///
    /// Every good id that at least one loaded process outputs.
    pub fn produced_goods(&self) -> crate::game::util::HashSet<usize> {
        let mut out = crate::game::util::HashSet::default();
        for process in self.processes.values() {
            for output in &process.outputs {
                out.insert(output.good);
            }
        }
        out
    }

    /// # Producibility Report
    ///
    /// Soft check over every loaded good. Each entry is the good's id,
    /// name, whether any process outputs it, and whether it is auctioned.
    /// Auction goods are marked even when nothing produces them. Core
    /// exceptions (time, land, shoreline) are included so a caller can
    /// see the full picture. Returns the rows, lowest id first.
    pub fn producibility_report(&self) -> Vec<ProducibilityRow> {
        let produced = self.produced_goods();
        let mut rows: Vec<ProducibilityRow> = self.goods.values().map(|good| {
            let is_produced = produced.contains(&good.id);
            let is_auctioned = good.is_auctioned();
            let is_core_exception = Self::CORE_NOT_PRODUCED.contains(&good.id);
            ProducibilityRow {
                id: good.id,
                name: good.name.clone(),
                produced: is_produced,
                auctioned: is_auctioned,
                core_exception: is_core_exception,
            }
        }).collect();
        rows.sort_unstable_by_key(|row| row.id);
        rows
    }

    /// # Unreachable Goods
    ///
    /// Goods that no process outputs and that are not auctioned or a core
    /// exception. These are the ones a market cannot reach by production
    /// and that are not sold only by auction. Returns them, lowest id first.
    pub fn unreachable_goods(&self) -> Vec<(usize, String)> {
        self.producibility_report()
            .into_iter()
            .filter(|row| !row.produced && !row.auctioned && !row.core_exception)
            .map(|row| (row.id, row.name))
            .collect()
    }


    /// # Pick Bucket Goods
    ///
    /// Sets each bucket slot's current good and the day's split of its
    /// demand, from `market` as yesterday left it.
    ///
    /// A member's cost is [`crate::game::process::ProcessInput::unit_cost`]
    /// at [`crate::game::market::Market::price`], so a capital member counts
    /// its use wear, see [`crate::game::good::Good::working_decay`], over
    /// its [`crate::game::process::ProcessInput::effect_scale`]. A slot
    /// with effects divides by the member's efficiency, since the member's
    /// benefit is the slot's effects times that efficiency, so the cost is
    /// per unit of that benefit. A slot with no effects ranks by cost alone.
    ///
    /// The current good, [`crate::game::process::ProcessInput::good`], is
    /// where the slot's demand goes by default and what costing prices it
    /// at. The slot's demand is what its members were sought yesterday,
    /// summed. A member's cap is what it had on offer, plus
    /// `process.bucket_probe_share` of that, plus
    /// `process.bucket_probe_units`, a few households' worth. Only a member
    /// on offer or traded on the days just past whose cap covers the
    /// demand may be the current good, picked by
    /// [`crate::game::process::ProcessInput::pick_member`] with
    /// `process.bucket_switch_margin`. The current good stays eligible
    /// while it is on offer or traded. With no such member it stays.
    /// A current good the market's tech has not opened gives way to an
    /// open member, the cheapest by cost per unit of benefit when no open
    /// member qualifies.
    ///
    /// Every member that costs less than the current good, supplied or
    /// not, then takes a share of the slot's demand up to its cap,
    /// cheapest first, see [`crate::game::process::ProcessInput::split`].
    /// So a member no one sells yet is asked for a few units, not the
    /// whole slot, and its ask grows with its supply until it can take the
    /// slot. The current good
    /// keeps the rest. A member the market's tech has not opened, see
    /// [`Self::is_good_open`], is never picked or sought. `turn` becomes
    /// [`Self::bucket_salt`]. Called once a day.
    pub fn pick_bucket_goods(&mut self, market: &crate::game::market::Market, turn: u64) {
        let config = &self.config.process;
        let (margin, probe_share, probe_units) =
            (config.bucket_switch_margin, config.bucket_probe_share, config.bucket_probe_units);
        let min_wear = self.config.deal.min_wear;
        let mut picks = Vec::new();
        for (&id, process) in &self.processes {
            for (at, input) in process.inputs.iter().enumerate() {
                if !input.is_bucket() {
                    continue;
                }
                // Cost per unit of benefit: a member's efficiency scales only
                // the slot's effects, so it divides the cost only when the
                // slot has effects.
                let cost = |good: usize| {
                    let decay = self.goods.get(&good).map_or(0.0, |spec| spec.working_decay());
                    input.unit_cost(market.price(good).max(0.0), decay, min_wear) / input.effect_scale(good)
                };
                let supplied = |good: usize| {
                    market.goods.get(&good).is_some_and(|row| row.offered > 0.0 || row.trade_days > 0)
                };
                let offered = |good: usize| market.goods.get(&good).map_or(0.0, |row| row.offered.max(0.0));
                // The most a member may be asked for: its offer, a share more,
                // and a few households' worth.
                let cap = |good: usize| offered(good) * (1.0 + probe_share) + probe_units;
                let demand: f64 =
                    input.bucket.iter().map(|good| market.goods.get(good).map_or(0.0, |row| row.sought.max(0.0))).sum();
                // Only a member whose cap covers the slot's whole demand may
                // take all of it. The current good keeps its place while it
                // is supplied, so a thin supply does not send it back.
                // A member still locked in the market is never sought.
                let open = |good: usize| self.tech_tree.is_good_open(good, &[&market.tech]);
                let deep = |good: usize| open(good) && supplied(good) && (good == input.good || cap(good) >= demand);
                let mut base = input.pick_member(|good| deep(good).then(|| cost(good)), margin);
                // A locked current good gives way to an open member, the
                // cheapest by cost per unit of benefit, when none of them
                // qualified above.
                if !open(base) {
                    let cheapest = input
                        .bucket
                        .iter()
                        .copied()
                        .filter(|&good| open(good))
                        .min_by(|&a, &b| cost(a).total_cmp(&cost(b)));
                    if let Some(good) = cheapest {
                        base = good;
                    }
                }
                let base_cost = cost(base);
                let mut cheaper: Vec<(usize, f64)> = input
                    .bucket
                    .iter()
                    .copied()
                    .filter(|&good| good != base && open(good))
                    .map(|good| (good, cost(good)))
                    .filter(|&(_, unit)| unit < base_cost)
                    .collect();
                cheaper.sort_by(|a, b| a.1.total_cmp(&b.1));
                let mut split = Vec::new();
                let mut left = demand;
                if demand > 0.0 {
                    for (good, _) in cheaper {
                        let take = cap(good).min(left);
                        if take > 0.0 {
                            split.push((good, take / demand));
                            left -= take;
                        }
                    }
                }
                picks.push((id, at, base, split));
            }
        }
        for (id, at, base, split) in picks {
            if let Some(process) = self.processes.get_mut(&id) {
                process.inputs[at].good = base;
                process.inputs[at].split = split;
            }
        }
        self.bucket_salt = turn;
    }

    /// Adds a good; panics if its ID is already present.
    pub fn with_good(mut self, good: Good) -> Self {
        let id = good.id;
        if self.goods.contains_key(&id) {
            panic!("Good ID {} already exists in factuals.", id);
        }
        self.goods.insert(id, good);
        self
    }

    /// Adds a process; panics if its ID is already present.
    pub fn with_process(mut self, process: Process) -> Self {
        let id = process.id;
        if self.processes.contains_key(&id) {
            panic!("Process ID {} already exists in factuals.", id);
        }
        self.processes.insert(id, process);
        self
    }

    /// # With Species
    ///
    /// Stores `species` and returns these factuals.
    ///
    /// Panics when that id is already stored.
    pub fn with_species(mut self, species: Species) -> Self {
        let id = species.id;
        if self.species.contains_key(&id) {
            panic!("Species ID {} already exists in factuals.", id);
        }
        self.species.insert(id, species);
        self
    }

    /// # With Culture
    ///
    /// Stores `culture` and returns these factuals.
    ///
    /// Panics when that id is already stored.
    pub fn with_culture(mut self, culture: Culture) -> Self {
        let id = culture.id;
        if self.cultures.contains_key(&id) {
            panic!("Culture ID {} already exists in factuals.", id);
        }
        self.cultures.insert(id, culture);
        self
    }

    /// # Insert Religions
    ///
    /// Stores the religions and institutions of `set`.
    ///
    /// Every good a religion desire or an institution names must already be
    /// stored here, and no id may repeat one already stored. Nothing is
    /// stored on an error. Returns the first error.
    pub fn insert_religions(&mut self, set: ReligionSet) -> Result<(), FactualsLoadError> {
        for religion in set.religions.values() {
            if self.religions.contains_key(&religion.id) {
                return Err(FactualsLoadError::InvalidReligion(format!("religion id {} is repeated", religion.id)));
            }
            for desire in religion.desires.values() {
                for target in &desire.bucket {
                    if !self.goods.contains_key(&target.good) {
                        return Err(FactualsLoadError::InvalidReligion(format!(
                            "religion {} desire {} names good {}, which is not loaded",
                            religion.id, desire.id, target.good
                        )));
                    }
                }
            }
        }
        for data in set.institutions.values() {
            if self.institutions.contains_key(&data.id) {
                return Err(FactualsLoadError::InvalidReligion(format!("institution id {} is repeated", data.id)));
            }
            for good in data.goods() {
                if !self.goods.contains_key(&good) {
                    return Err(FactualsLoadError::InvalidReligion(format!(
                        "institution {} names good {good}, which is not loaded",
                        data.id
                    )));
                }
            }
        }
        self.religions.extend(set.religions);
        self.institutions.extend(set.institutions);
        Ok(())
    }

    /// # With Religion
    ///
    /// Stores `religion` and returns these factuals.
    ///
    /// Panics if that id is already stored.
    pub fn with_religion(mut self, religion: Religion) -> Self {
        let id = religion.id;
        if self.religions.contains_key(&id) {
            panic!("Religion {id} already exists.");
        }
        self.religions.insert(id, religion);
        self
    }

    /// # With Institution
    ///
    /// Stores `data` and lists it on its religion, then returns these
    /// factuals.
    ///
    /// Panics if that id is already stored, or its religion is not.
    pub fn with_institution(mut self, data: InstitutionData) -> Self {
        let id = data.id;
        if self.institutions.contains_key(&id) {
            panic!("Institution {id} already exists.");
        }
        let religion = self
            .religions
            .get_mut(&data.religion)
            .unwrap_or_else(|| panic!("institution {id} names religion {}, which is not stored", data.religion));
        if !religion.institutions.contains(&id) {
            religion.institutions.push(id);
        }
        self.institutions.insert(id, data);
        self
    }

    /// # Get Religion
    ///
    /// The religion stored under `id`, if any.
    pub fn get_religion(&self, id: usize) -> Option<&Religion> {
        self.religions.get(&id)
    }

    /// # Get Institution
    ///
    /// The institution definition stored under `id`, if any.
    pub fn get_institution(&self, id: usize) -> Option<&InstitutionData> {
        self.institutions.get(&id)
    }

    /// # Religion Attractions
    ///
    /// Every stored religion as `(id, attraction)`, in ascending id order,
    /// for [`crate::game::religion::pick_religion`]. Returns that list.
    pub fn religion_attractions(&self) -> Vec<(usize, f64)> {
        let mut list: Vec<(usize, f64)> = self.religions.values().map(|religion| (religion.id, religion.attraction)).collect();
        list.sort_unstable_by_key(|&(id, _)| id);
        list
    }

    /// # Has Religion Choice
    ///
    /// Whether religion can change here: the placeholder [`NO_RELIGION`]
    /// and at least one real religion are stored. Returns that check.
    pub fn has_religion_choice(&self) -> bool {
        self.religions.contains_key(&NO_RELIGION) && self.religions.len() > 1
    }

    /// # Get Finance Config
    ///
    /// Returns the finance configuration of this world.
    pub fn get_finance_config(&self) -> &crate::game::config::FinanceConfig {
        &self.config.finance
    }

    /// # Get Tech Tree
    ///
    /// Returns the world's technology tree.
    pub fn get_tech_tree(&self) -> &crate::game::techtree::TechTree {
        &self.tech_tree
    }

    /// # Get Good
    ///
    /// The good stored under `id`.
    ///
    /// Returns `None` when the world has no good with that id.
    pub fn get_good(&self, id: usize) -> Option<&Good> {
        self.goods.get(&id)
    }

    /// # Durability
    ///
    /// [`Good::durability`] for `good`.
    ///
    /// A missing good is 0. Returns that durability.
    pub fn durability(&self, good: usize) -> f64 {
        self.get_good(good).map(|good| good.durability()).unwrap_or(0.0)
    }

    /// # Is For Sale
    ///
    /// Whether `good` can be bought.
    ///
    /// A missing good cannot. [`Good::is_buyable`] decides a loaded good, so
    /// an untradeable or auctioned good is never for sale. Returns that check.
    pub fn is_for_sale(&self, good: usize) -> bool {
        self.get_good(good).is_some_and(|good| good.is_buyable())
    }

    /// # Is Untradeable
    ///
    /// Whether `good` is tagged untradeable, such as a skill.
    ///
    /// A missing good is not. [`Good::is_untradeable`] decides a loaded good.
    /// Returns that check.
    pub fn is_untradeable(&self, good: usize) -> bool {
        self.get_good(good).is_some_and(|good| good.is_untradeable())
    }

    /// # Untradeable Goods
    ///
    /// The ids of every untradeable good, in order.
    ///
    /// Market posting and wealth leave these out. Returns that list.
    pub fn untradeable_goods(&self) -> Vec<usize> {
        let mut ids: Vec<usize> =
            self.goods.iter().filter(|(_, good)| good.is_untradeable()).map(|(&id, _)| id).collect();
        ids.sort_unstable();
        ids
    }

    /// # Is Auctioned
    ///
    /// Whether `good` trades only by auction.
    ///
    /// A missing good does not. [`Good::is_auctioned`] decides a loaded good.
    /// Returns that check.
    pub fn is_auctioned(&self, good: usize) -> bool {
        self.get_good(good).is_some_and(|good| good.is_auctioned())
    }

    /// # Household Day
    ///
    /// Time units in one household-day, the unit a subsistence process
    /// counts its time in.
    ///
    /// It is `labor.time_per_labor` times the labor of one default
    /// household, [`crate::game::household::Household::new`]. Costing that
    /// is not done for one pop, such as an opening price, reads this. A pop
    /// running subsistence uses its own,
    /// [`crate::game::pop::Pop::household_day`]. Returns that time.
    pub fn household_day(&self) -> f64 {
        let labor = crate::game::household::Household::new().total_labor();
        let day = self.config.labor.time_per_labor * labor;
        debug_assert!(day.is_finite() && day > 0.0);
        day
    }

    /// # Labor Time Per Unit
    ///
    /// Time required to produce one unit of labor good `good`.
    ///
    /// Looks for a start-unlocked (`tech_source == 0` or a `start` tech) [`Process::is_labor`]
    /// process whose only required input is [`TIME`] and whose non-fixed
    /// output includes `good`. When several exist, the lowest process id wins.
    /// Returns `None` when `good` is not such a labor good.
    pub fn labor_time_per_unit(&self, good: usize) -> Option<f64> {
        let (cached_len, table) = self
            .labor_time_cache
            .get_or_init(|| (self.processes.len(), self.build_labor_time_table()));
        if *cached_len == self.processes.len() {
            return table.get(&good).copied();
        }
        self.build_labor_time_table().get(&good).copied()
    }

    fn build_labor_time_table(&self) -> HashMap<usize, f64> {
        let mut best: HashMap<usize, (usize, f64)> = HashMap::default();
        for (&id, process) in &self.processes {
            let open_at_start = process.tech_source == 0
                || self.tech_tree.techs.get(&process.tech_source).is_some_and(|t| t.start);
            if !process.is_labor() || !open_at_start {
                continue;
            }
            let time = process.required_time();
            if time <= 0.0 {
                continue;
            }
            let only_time = process
                .inputs
                .iter()
                .all(|input| input.is_optional() || input.good == crate::game::good::TIME);
            if !only_time {
                continue;
            }
            let mut made_by_good: HashMap<usize, f64> = HashMap::default();
            for row in &process.outputs {
                if !row.fixed && row.amount > 0.0 {
                    *made_by_good.entry(row.good).or_insert(0.0) += row.amount;
                }
            }
            for (good, made) in made_by_good {
                let per_unit = time / made;
                debug_assert!(per_unit.is_finite() && per_unit > 0.0);
                let replace = best.get(&good).is_none_or(|&(best_id, _)| id < best_id);
                if replace {
                    best.insert(good, (id, per_unit));
                }
            }
        }
        best.into_iter().map(|(g, (_, per))| (g, per)).collect()
    }

    /// # Land Use
    ///
    /// The good land is rented as.
    ///
    /// Returns the lowest id of a good [`Good::is_land_use`] takes, or
    /// `None` when no good is.
    pub fn land_use(&self) -> Option<usize> {
        self.goods.iter().filter(|(_, good)| good.is_land_use()).map(|(&id, _)| id).min()
    }

    /// # Goods With Tag
    ///
    /// Every loaded good that carries `tag`, lowest id first.
    pub fn goods_with_tag(&self, tag: crate::game::good::GoodTag) -> Vec<usize> {
        let mut ids: Vec<usize> = self.goods.iter()
            .filter(|(_, good)| good.tags.contains(&tag))
            .map(|(&id, _)| id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// # Research Good
    ///
    /// The first good firms buy as research.
    ///
    /// Returns the lowest id of [`Self::research_goods`], or `None` when
    /// no good is research.
    pub fn research_good(&self) -> Option<usize> {
        self.research_goods().first().copied()
    }

    /// # Research Goods
    ///
    /// Every good firms can buy as research, see [`Good::is_research`].
    ///
    /// A research good with no [`Good::categories`] is general research. One
    /// with categories is specialized, see [`Good::research_suits`]. Returns
    /// the ids in ascending order.
    pub fn research_goods(&self) -> Vec<usize> {
        let mut ids: Vec<usize> = self.goods.iter().filter(|(_, good)| good.is_research()).map(|(&id, _)| id).collect();
        ids.sort_unstable();
        ids
    }

    /// # Suits Research
    ///
    /// Whether research good `good` can teach tech `tech`.
    ///
    /// General research suits any tech. Specialized research suits a tech
    /// only when the two share a category, see [`Good::research_suits`]. A
    /// good that is not research, or a missing good or tech, suits none.
    /// Returns that check.
    pub fn research_suits(&self, good: usize, tech: usize) -> bool {
        let (Some(spec), Some(row)) = (self.get_good(good), self.tech_tree.get_tech(tech)) else {
            return false;
        };
        spec.research_suits(&row.categories)
    }

    /// # Rebuild Auction Uses
    ///
    /// Scans loaded processes and maps each auctioned capital good to the
    /// outputs a process can produce from it.
    ///
    /// A process contributes when it has a required [`InputType::Capital`]
    /// input whose good is tagged auctioned, and at least one non-time
    /// buyable output. Multiple processes (or outputs) for the same good
    /// are all kept. Called after goods and processes are loaded.
    pub fn rebuild_auction_uses(&mut self) {
        use crate::game::process::InputType;
        use crate::game::good::TIME;
        self.labor_time_cache = OnceLock::new();
        self.auction_uses.clear();
        for process in self.processes.values() {
            let capitals: Vec<usize> = process
                .inputs
                .iter()
                .filter(|i| !i.is_optional() && matches!(i.input_type, InputType::Capital))
                .flat_map(|i| i.members().iter().copied())
                .filter(|&good| self.is_auctioned(good))
                .collect();
            if capitals.is_empty() {
                continue;
            }
            for output in &process.outputs {
                if output.good == TIME {
                    continue;
                }
                if self.get_good(output.good).is_some_and(|g| !g.is_buyable()) {
                    continue;
                }
                for &capital in &capitals {
                    self.auction_uses.entry(capital).or_default().push(AuctionUse {
                        process: process.id,
                        output: output.good,
                        yield_per: output.amount,
                    });
                }
            }
        }
    }


    /// # Is Money
    ///
    /// Whether `good` is tagged money.
    ///
    /// A missing good is not. [`Good::is_money`] decides a loaded good.
    /// Returns that check.
    pub fn is_money(&self, good: usize) -> bool {
        self.get_good(good).is_some_and(|good| good.is_money())
    }

    /// # May Leave Market
    ///
    /// Whether a shipment may carry `good` to another market.
    ///
    /// A missing good may not. A loaded good uses [`Good::may_leave_market`].
    /// A trade on the good's own tile does not ask this. Returns that check.
    pub fn may_leave_market(&self, good: usize) -> bool {
        self.get_good(good).is_some_and(|good| good.may_leave_market())
    }

    /// # Has Transport
    ///
    /// Whether any stored good pays transport.
    ///
    /// [`Good::is_transport`] decides a good. Returns that check.
    pub fn has_transport(&self) -> bool {
        self.goods.values().any(|good| good.is_transport())
    }

    /// # Get Process
    ///
    /// The process stored under `id`.
    ///
    /// Returns `None` when the world has no process with that id. A job line
    /// can name a process that is not loaded, and that line does not run.
    pub fn get_process(&self, id: usize) -> Option<&Process> {
        self.processes.get(&id)
    }

    /// # Each Process
    ///
    /// Every process stored in this world.
    ///
    /// Map order. One id is [`Self::get_process`].
    pub fn each_process(&self) -> impl Iterator<Item = &Process> {
        self.processes.values()
    }

    /// # Each Good
    ///
    /// Every good stored in this world.
    ///
    /// Map order. One id is [`Self::get_good`].
    pub fn each_good(&self) -> impl Iterator<Item = &Good> {
        self.goods.values()
    }

    /// # Find Good
    ///
    /// The good stored under `id`.
    ///
    /// Panics when the world has no good with that id.
    pub(crate) fn find_good(&self, id: usize) -> &Good {
        self.goods
            .get(&id)
            .unwrap_or_else(|| panic!("Good {id} missing from factuals."))
    }

    /// # Find Species
    ///
    /// The species stored under `id`. Panics if it is missing.
    pub fn find_species(&self, id: usize) -> &Species {
        self.species
            .get(&id)
            .unwrap_or_else(|| panic!("Species {id} missing from factuals."))
    }

    /// # Find Culture
    ///
    /// The culture stored under `id`. Panics if it is missing.
    pub fn find_culture(&self, id: usize) -> &Culture {
        self.cultures
            .get(&id)
            .unwrap_or_else(|| panic!("Culture {id} missing from factuals."))
    }

    /// # Source Demo Desire
    ///
    /// The demographic desire behind a pop `desire`, from its source and
    /// demo desire id.
    ///
    /// Returns `None` when that holder or that desire is not stored.
    pub fn source_demo_desire(&self, desire: &Desire) -> Option<&DemoDesire> {
        let demo_id = desire.demo_desire_id;
        match desire.source {
            DemographicSource::Species(source_id) => self
                .species
                .get(&source_id)
                .and_then(|species| species.find_desire(demo_id)),
            DemographicSource::Culture(source_id) => self
                .cultures
                .get(&source_id)
                .and_then(|culture| culture.find_desire(demo_id)),
            DemographicSource::Religion(source_id) => self
                .religions
                .get(&source_id)
                .and_then(|religion| religion.find_desire(demo_id)),
        }
    }

    /// # Get Demographic Rates
    ///
    /// Structural rates for `demographics`: baseline, then species and culture.
    ///
    /// Culture id `0` is skipped. A missing record is skipped. Each call adds
    /// the stored rate bundles. Nothing is cached.
    pub fn get_demographic_rates(&self, demographics: DemoRow) -> DemographicRates {
        let mut rates = DemographicRates::baseline();
        if let Some(species) = self.species.get(&demographics.species) {
            rates = rates.add(&species.species_demo_eff);
        }
        if demographics.culture != 0 {
            if let Some(culture) = self.cultures.get(&demographics.culture) {
                rates = rates.add(&culture.culture_demo_eff);
            }
        }
        rates
    }

    /// # Birth Sentiment
    ///
    /// Species and culture birth-sentiment rates, added.
    ///
    /// `demographics` names those records. Culture id `0` is skipped. A missing
    /// species adds nothing. The result is that stacked schedule.
    pub fn birth_sentiment(&self, demographics: DemoRow) -> BirthSentiment {
        let mut mods = BirthSentiment::zero();
        if let Some(species) = self.species.get(&demographics.species) {
            mods = mods.add(species.birth_sentiment);
        }
        if demographics.culture != 0 {
            if let Some(culture) = self.cultures.get(&demographics.culture) {
                mods = mods.add(culture.birth_sentiment);
            }
        }
        mods
    }

    /// # Clear Household Changed Flags
    ///
    /// Sets `household_changed` to false on every species and culture stored here.
    pub fn clear_household_changed_flags(&mut self) {
        for species in self.species.values_mut() {
            species.household_changed = false;
        }
        for culture in self.cultures.values_mut() {
            culture.household_changed = false;
        }
    }
}

#[cfg(test)]
mod factuals_should {
    use super::*;
    use crate::game::config::GameConfig;
    use crate::game::effects::ProcessEffect;
    use crate::game::actor::Actor;
    use crate::game::good::{GoodTag};
    use crate::game::process::InputType;
    use std::path::PathBuf;

    #[allow(dead_code)]
fn repo_goods_file() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/world/goods.toml")
    }

    fn repo_world_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/world")
    }

    #[test]
    fn load_from_toml_reads_cli_goods() {
        let factuals = Factuals::load_from_toml(
            r#"
[[goods]]
id = 1
name = "grain"
mass = 1.0
volume = 1.0
"#,
        )
        .expect("toml");
        let grain = factuals.find_good(1);
        assert_eq!(grain.name, "grain");
        assert_eq!(grain.mass, 1.0);
        assert_eq!(grain.volume, 1.0);
        assert!((grain.decay_rate - 1.0).abs() < 1e-12);
        assert!(grain.tags.is_empty());
        assert!(factuals.processes.is_empty());
    }

    #[test]
    fn keep_an_auctioned_good_off_sale() {
        let factuals = Factuals::load_from_toml(
            r#"
[[goods]]
id = 9
name = "land"
mass = 0.0
volume = 0.0
tags = ["restricted", "auctioned"]

[[goods]]
id = 10
name = "bread"
mass = 1.0
volume = 1.0
"#,
        )
        .expect("toml");
        assert!(factuals.is_auctioned(9));
        assert!(!factuals.is_for_sale(9));
        assert!(!factuals.is_auctioned(10));
        assert!(factuals.is_for_sale(10));
        assert!(!factuals.is_auctioned(99));
    }

    #[test]
    fn load_from_toml_reads_tags() {
        let factuals = Factuals::load_from_toml(
            r#"
[[goods]]
id = 9
name = "cargo"
mass = 0.0
volume = 0.0
tags = ["untradeable", { transport = 2.0 }]
"#,
        )
        .expect("toml");
        let cargo = factuals.find_good(9);
        assert!(cargo.tags.contains(&GoodTag::Untradeable));
        assert_eq!(cargo.transport_efficiency(), 2.0);
    }

    #[test]
    fn load_from_toml_reads_money_token_and_credit() {
        let factuals = Factuals::load_from_toml(
            r#"
[[goods]]
id = 4
name = "coin"
mass = 0.01
volume = 0.0
decay_rate = 0.0
tags = ["money"]

[[goods]]
id = 5
name = "grain token"
mass = 0.0
volume = 0.0
tags = [{ token = 1 }]

[[goods]]
id = 6
name = "bank credit"
mass = 0.0
volume = 0.0
tags = [{ credit = { institution = 2 } }]
"#,
        )
        .expect("toml");
        assert!(factuals.find_good(4).is_money());
        assert_eq!(factuals.find_good(5).token_good(), Some(1));
        assert_eq!(
            factuals.find_good(6).credit_issuer(),
            Some(Actor::Institution(2))
        );
    }



    #[test]
    fn load_the_subsistence_starter_set_from_the_world_dir() {
        // Grain, bread, water, heating (wood and charcoal), huts and cotton,
        // each bare and on land, and heating with a tool.
        let factuals = Factuals::load_from_path(repo_world_dir()).expect("world dir");
        let options = crate::game::pop::subsistence_options(&factuals);
        assert!(!options.is_empty(), "subsistence options exist");
        let land = factuals.land_use().expect("land use");
        for process in &options {
            assert!(!process.is_craft(), "{}", process.name);
            assert!(process.required_time() > 0.0 && process.required_time() <= 0.25, "{}", process.name);
            let on_land = process.inputs.iter().any(|input| input.good == land);
            assert_eq!(on_land, process.name.ends_with("on land"), "{}", process.name);
        }
        // Every basic desire has an option: grain, water, and wood with charcoal.
        let grain = factuals.goods.values().find(|g| g.name == "grain").unwrap().id;
        let water = factuals.goods.values().find(|g| g.name == "water").unwrap().id;
        for good in [grain, water] {
            assert!(
                options.iter().any(|process| process.outputs.iter().any(|row| row.good == good)),
                "good {good}"
            );
        }
    }

    #[test]
    fn make_each_subsistence_good_three_times_slower_than_its_craft() {
        // Per unit of time, at the world's household-day, each option's
        // first output against the fastest craft that makes the same good,
        // counting raw time and labor goods via the shared work-time helper.
        let factuals = Factuals::load_from_path(repo_world_dir()).expect("world dir");
        let day = factuals.household_day();
        for option in crate::game::pop::subsistence_options(&factuals) {
            let output = option.outputs[0].clone();
            let rate = output.amount / (option.required_time() * day);
            let craft = factuals
                .each_process()
                .filter(|process| process.is_craft_in(&factuals))
                .filter_map(|process| {
                    let made: f64 = process.outputs.iter().filter(|row| row.good == output.good).map(|row| row.amount).sum();
                    (made > 0.0).then(|| made / process.work_time(&factuals))
                })
                .fold(0.0, f64::max);
            assert!(craft >= 3.0 * rate, "{}: craft {craft} option {rate}", option.name);
        }
    }

    #[test]
    fn load_from_path_reads_world_dir_goods_and_processes() {
        let factuals = Factuals::load_from_path(repo_world_dir()).expect("world dir");
        assert!(!factuals.goods.is_empty());
        assert!(!factuals.processes.is_empty());
        let survival = factuals.goods.values().find(|good| good.name == "survival");
        let survival = survival.expect("survival");
        assert_eq!(survival.mass, 0.0);
        assert_eq!(survival.volume, 0.0);
        assert!((survival.decay_rate - 0.05).abs() < 1e-12);
        assert!(survival.is_skill());
        assert!(survival.tags.contains(&GoodTag::Untradeable));
        assert!(factuals.is_untradeable(survival.id));
        assert!(factuals.untradeable_goods().contains(&survival.id));
        assert!(!factuals.is_untradeable(0));
        // Core process 1 is land use, not a recipe we assert numbers on.
        let land_use = factuals.processes.get(&1).expect("land use process");
        assert_eq!(land_use.name, "land use");
        // The world turns bids and asks on; every other key is the default.
        let mut expected = GameConfig::default();
        expected.deal.enabled = true;
        assert_eq!(factuals.config, expected);
    }

    #[test]
    fn load_from_toml_reads_a_process() {
        let factuals = Factuals::load_from_toml(
            r#"
[[processes]]
id = 10
name = "test mill"
tech_source = 2
inputs = [{ good = 1, amount = 2.0, type = "consumed", optional = true }]
outputs = [{ good = 3, amount = 1.0, fixed = true }]
effects = [{ development = 4.0 }]
"#,
        )
        .expect("toml");
        let mill = factuals.processes.get(&10).expect("mill");
        assert_eq!(mill.name, "test mill");
        assert_eq!(mill.tech_source, 2);
        assert!(mill.inputs[0].is_optional());
        assert!(matches!(mill.inputs[0].input_type, InputType::Consumed));
        assert!(mill.outputs[0].fixed);
        assert!(matches!(mill.effects[0], ProcessEffect::Development(v) if v == 4.0));
        assert!(!mill.is_subsistence());
        assert!((mill.complexity - 1.0).abs() < 1e-12);
    }

    #[test]
    fn load_from_toml_reads_complexity_and_rejects_non_positive() {
        let factuals = Factuals::load_from_toml(
            r#"
[[processes]]
id = 40
name = "camp"
complexity = 0.25
tags = ["subsistence"]
inputs = [{ good = 0, amount = 0.5 }]
outputs = [{ good = 1, amount = 1.0 }]

[[processes]]
id = 42
name = "specialized"
complexity = 1.0
outputs = [{ good = 1, amount = 1.0 }]

[[processes]]
id = 43
name = "works"
complexity = 2.5
outputs = [{ good = 1, amount = 1.0 }]
"#,
        )
        .expect("toml");
        let camp = factuals.processes.get(&40).expect("camp");
        assert!(camp.is_subsistence());
        assert!((camp.complexity - 0.25).abs() < 1e-12);
        let specialized = factuals.processes.get(&42).expect("specialized");
        assert!(!specialized.is_subsistence());
        assert!((specialized.complexity - 1.0).abs() < 1e-12);
        let works = factuals.processes.get(&43).expect("works");
        assert!(!works.is_subsistence());
        assert!((works.complexity - 2.5).abs() < 1e-12);

        let err = Factuals::load_from_toml(
            r#"
[[processes]]
id = 41
name = "bad"
complexity = 0.0
outputs = [{ good = 1, amount = 1.0 }]
"#,
        )
        .expect_err("zero complexity");
        match err {
            FactualsLoadError::InvalidProcess(msg) => {
                assert!(msg.contains("complexity"));
            }
            other => panic!("expected InvalidProcess, got {other}"),
        }
    }

    #[test]
    fn load_from_toml_errors_on_duplicate_process_id() {
        let err = Factuals::load_from_toml(
            r#"
[[processes]]
id = 1
name = "a"
outputs = [{ good = 1, amount = 1.0 }]

[[processes]]
id = 1
name = "b"
outputs = [{ good = 1, amount = 1.0 }]
"#,
        )
        .expect_err("duplicate");
        match err {
            FactualsLoadError::DuplicateProcess(1) => {}
            other => panic!("expected DuplicateProcess(1), got {other}"),
        }
    }

    #[test]
    fn load_from_toml_allows_duplicate_process_input() {
        let loaded = Factuals::load_from_toml(
            r#"
[[processes]]
id = 1
name = "a"
inputs = [
  { good = 1, amount = 1.0 },
  { good = 1, amount = 2.0 },
]
outputs = [{ good = 2, amount = 1.0 }]
"#,
        )
        .expect("duplicate inputs across slots are allowed");
        assert_eq!(loaded.processes[&1].inputs.len(), 2);
    }

    #[test]
    fn load_from_toml_errors_on_duplicate_id() {
        let err = Factuals::load_from_toml(
            r#"
[[goods]]
id = 1
name = "grain"
mass = 1.0
volume = 1.0

[[goods]]
id = 1
name = "also grain"
mass = 1.0
volume = 1.0
"#,
        )
        .expect_err("duplicate");
        match err {
            FactualsLoadError::DuplicateGood(1) => {}
            other => panic!("expected DuplicateGood(1), got {other}"),
        }
    }

    fn research_good(id: usize, categories: &[&str], research: bool) -> Good {
        let mut tags = crate::game::util::HashSet::default();
        if research {
            tags.insert(crate::game::good::GoodTag::Research);
        }
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: HashMap::default(),
            mass: 0.0,
            volume: 0.0,
            tags,
            categories: categories.iter().map(|tag| tag.to_string()).collect(),
            storage: Default::default(),
        }
    }

    #[test]
    fn list_every_research_good_and_load_its_categories() {
        // Categories load from goods TOML, beside the research tag.
        let mut factuals = Factuals::load_from_toml(
            r#"
[[goods]]
id = 107
name = "research"
mass = 0.0
volume = 0.0
tags = ["research"]

[[goods]]
id = 108
name = "metal research"
mass = 0.0
volume = 0.0
tags = ["research"]
categories = ["metal"]

[[goods]]
id = 3
name = "grain"
mass = 1.0
volume = 1.0
categories = ["metal"]
"#,
        )
        .expect("goods");
        assert_eq!(factuals.goods[&107].categories, Vec::<String>::new());
        assert_eq!(factuals.goods[&108].categories, vec!["metal".to_string()]);
        assert_eq!(factuals.research_goods(), vec![107, 108]);
        assert_eq!(factuals.research_good(), Some(107));
        // A later research good is listed too, in id order.
        factuals.goods.insert(50, research_good(50, &["cloth"], true));
        assert_eq!(factuals.research_goods(), vec![50, 107, 108]);
        assert_eq!(factuals.research_good(), Some(50));
        factuals.goods.retain(|_, good| !good.is_research());
        assert!(factuals.research_goods().is_empty());
        assert_eq!(factuals.research_good(), None);
    }

    

    #[test]
    fn core_goods_are_producible_and_auction_goods_are_marked() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/world");
        let factuals = Factuals::load_from_path(&dir).expect("world loads");
        // Hard check: every must-produce core good has a process.
        factuals.check_core_producibility().expect("core goods are producible");
        // Soft report: auction goods are marked, core exceptions are not required.
        let report = factuals.producibility_report();
        let land = report.iter().find(|r| r.name == "land").expect("land");
        assert!(land.auctioned && land.core_exception && !land.produced);
        let shoreline = report.iter().find(|r| r.name == "shoreline").expect("shoreline");
        assert!(shoreline.auctioned && shoreline.core_exception && !shoreline.produced);
        let time = report.iter().find(|r| r.name == "time").expect("time");
        assert!(time.core_exception);
        // A produced core good.
        let labor = report.iter().find(|r| r.name == "longshoreman_labor").expect("longshore");
        assert!(labor.produced && !labor.core_exception);
        // Unreachable list is available (may be empty or not).
        let _unreachable = factuals.unreachable_goods();
    }


    #[test]
    fn labor_time_per_unit_caches_and_ignores_tech_locked_labor() {
        use crate::game::process::{InputType, ProcessInput, ProcessOutput, ProcessTag};
        let mut factuals = Factuals::new();
        let mut base = Process::new(10, "base_labor", 0)
            .with_input(ProcessInput::new(crate::game::good::TIME, 0.8, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(200, 1.0, false));
        base.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(10, base);

        let mut locked = Process::new(11, "locked_labor", 99)
            .with_input(ProcessInput::new(crate::game::good::TIME, 0.8, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(201, 1.0, false));
        locked.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(11, locked);

        assert!((factuals.labor_time_per_unit(200).unwrap() - 0.8).abs() < 1e-12);
        assert!(factuals.labor_time_per_unit(201).is_none());

        // Mutating processes after the first query still sees new labor processes.
        let mut late = Process::new(12, "late_labor", 0)
            .with_input(ProcessInput::new(crate::game::good::TIME, 1.6, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(202, 2.0, false));
        late.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(12, late);
        assert!((factuals.labor_time_per_unit(202).unwrap() - 0.8).abs() < 1e-12);
    }
}
