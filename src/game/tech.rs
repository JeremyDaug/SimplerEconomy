use std::collections::{BTreeMap};
use crate::game::util::HashSet;
use std::fmt;
use std::path::Path;

use serde::Deserialize;

use crate::game::desire::DesireTargetType;
use crate::game::scalingfactor::ScalingFactor;

/// # Technology
///
/// A node in our technology tree.
///
/// A tech locks the goods in [`Self::goods`] and the processes in
/// [`Self::processes`] until a holder unlocks it, see
/// [`crate::game::techtree::TechTree`]. A holder unlocks it by gathering
/// [`Self::cost`] experience from runs of processes that share one of
/// [`Self::categories`], see [`crate::game::techtree::TechTree::learn`].
#[derive(Debug, Clone, PartialEq)]
pub struct Technology {
    pub id: usize,
    pub name: String,
    pub description: String,
    /// String tags that sort the tech into industries. A tech may carry
    /// several. A run counts toward the tech when its process shares one,
    /// see [`crate::game::process::Process::categories`].
    pub categories: Vec<String>,
    /// Experience needed to unlock the tech.
    pub cost: f64,
    pub parents: Vec<usize>,
    /// Techs that list this one as a parent. Built on load by
    /// [`crate::game::techtree::TechTree::link`].
    pub children: Vec<usize>,
    /// 0 with no parents, else one more than the highest parent's tier.
    /// Built on load by [`crate::game::techtree::TechTree::link`].
    pub tier: usize,
    /// Known to every holder from the start. Its goods and processes are
    /// never locked.
    pub start: bool,

    // unlocks
    /// Processes locked behind this tech, in id order: each process whose
    /// [`crate::game::process::Process::tech_source`] is this id. World
    /// data may list them here or set the process's `tech_source`.
    /// [`crate::game::techtree::TechTree::link`] joins both.
    pub processes: Vec<usize>,
    /// Goods locked behind this tech. Each needs a process in
    /// [`Self::processes`] that puts it out.
    pub goods: Vec<usize>,
    /// Changes to pops' desires, made once the first holder in a market
    /// unlocks this tech, in list order, see [`DesireChange`].
    pub desire_changes: Vec<DesireChange>,
    /// Named features this tech unlocks. A feature listed on no tech is
    /// open to all. A feature listed only on non-start techs is locked
    /// until a holder knows one of those techs. Share-count boosts use
    /// the form `share_cap:+N` (additive) or `share_cap:*N` / `share_cap:xN` (multiplicative). See [`crate::game::techtree::TechTree::is_feature_open`].
    pub features: Vec<String>,
}

/// # Desire Change
///
/// One change a [`Technology`] makes to the demographic desires of every
/// species and culture, see
/// [`crate::game::factuals::Factuals::apply_desire_changes`].
///
/// A good names a desire by being in its bucket. Adding a good a desire
/// already holds keeps the larger efficiency, and removing one no desire
/// holds does nothing, so techs that repeat a change do not stack.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesireChange {
    /// A new desire for every culture, or every species when no culture is
    /// loaded. A demographic that already holds a desire with any of
    /// `goods` merges into it instead: each good keeps its larger
    /// efficiency and the desire its larger `amount`.
    AddDesire {
        /// The goods that satisfy it.
        goods: Vec<DesireGood>,
        /// Satisfaction per step of `scalar`, at least 1.
        #[serde(default = "one")]
        amount: f64,
        /// 0 basic, 1 common, 2 luxury.
        #[serde(default = "luxury")]
        tier: usize,
        /// What the amount is per.
        #[serde(default)]
        scalar: DesireScale,
        /// Share of satisfaction lost each night.
        #[serde(default = "one")]
        decay: f64,
    },
    /// Puts `good` in every desire that holds `to`.
    AddGood {
        /// A good already in the desires to change.
        to: usize,
        /// The good added.
        good: DesireGood,
    },
    /// Takes `good` out of every desire. A desire left with no good is
    /// removed.
    RemoveGood {
        /// The good removed.
        good: usize,
    },
    /// Removes every desire that holds `with`.
    RemoveDesire {
        /// A good in the desires removed.
        with: usize,
    },
    /// Moves every luxury (tier 2) desire that holds `with` to common (tier 1).
    LowerDesire {
        /// A good in the desires moved.
        with: usize,
    },
}

/// # Desire Good
///
/// A good a [`DesireChange`] puts in a desire, with its efficiency and use.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesireGood {
    /// The good.
    pub good: usize,
    /// Satisfaction from one unit, above 0.
    #[serde(default = "one")]
    pub efficiency: f64,
    /// Whether the good is used or consumed.
    #[serde(default, rename = "type")]
    pub kind: DesireUse,
}

/// # Desire Use
///
/// How a [`DesireGood`] satisfies its desire. Defaults to use.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesireUse {
    #[default]
    Use,
    Consume,
}

impl DesireUse {
    /// # Target Type
    ///
    /// The [`DesireTargetType`] this use names. Returns it.
    pub fn target_type(self) -> DesireTargetType {
        match self {
            Self::Use => DesireTargetType::Use,
            Self::Consume => DesireTargetType::Consume,
        }
    }
}

/// # Desire Scale
///
/// What an added desire's amount is per, see [`ScalingFactor`]. Defaults to
/// household.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesireScale {
    All,
    #[default]
    Household,
    Adults,
    Children,
    Elders,
    Labor,
}

impl DesireScale {
    /// # Scaling
    ///
    /// The [`ScalingFactor`] of 1 this scale names. Returns it.
    pub fn scaling(self) -> ScalingFactor {
        match self {
            Self::All => ScalingFactor::All(1.0),
            Self::Household => ScalingFactor::Household(1.0),
            Self::Adults => ScalingFactor::Adults(1.0),
            Self::Children => ScalingFactor::Children(1.0),
            Self::Elders => ScalingFactor::Elders(1.0),
            Self::Labor => ScalingFactor::Labor(1.0),
        }
    }
}

impl DesireChange {
    /// # Goods
    ///
    /// Every good this change names. Returns them.
    pub fn goods(&self) -> Vec<usize> {
        match self {
            Self::AddDesire { goods, .. } => goods.iter().map(|good| good.good).collect(),
            Self::AddGood { to, good } => vec![*to, good.good],
            Self::RemoveGood { good } => vec![*good],
            Self::RemoveDesire { with } | Self::LowerDesire { with } => vec![*with],
        }
    }

    /// # Check
    ///
    /// Holds the change to its numbers: efficiencies, amount and decay
    /// finite, efficiency above 0, amount at least 1, decay from 0 to 1, tier at
    /// most 2, and an added desire with a good, none repeated. `tech` names
    /// the tech in the error. Returns the first problem.
    fn check(&self, tech: usize) -> Result<(), TechLoadError> {
        let bad = |what: &str| Err(TechLoadError::Invalid(format!("tech {tech} desire change {what}")));
        let efficient = |good: &DesireGood| good.efficiency.is_finite() && good.efficiency > 0.0;
        match self {
            Self::AddDesire { goods, amount, tier, decay, .. } => {
                if goods.is_empty() || repeats(&self.goods()) {
                    return bad("adds a desire with no goods or a repeated good");
                }
                if !goods.iter().all(efficient) {
                    return bad("needs each efficiency finite and above 0");
                }
                if !(amount.is_finite() && *amount >= 1.0) {
                    return bad("needs an amount finite and at least 1");
                }
                if !(decay.is_finite() && (0.0..=1.0).contains(decay)) {
                    return bad("needs a decay from 0 to 1");
                }
                if *tier > 2 {
                    return bad("needs a tier of 0, 1 or 2");
                }
            }
            Self::AddGood { to, good } => {
                if !efficient(good) {
                    return bad("needs each efficiency finite and above 0");
                }
                if *to == good.good {
                    return bad("adds a good to its own desire");
                }
            }
            Self::RemoveGood { .. } | Self::RemoveDesire { .. } | Self::LowerDesire { .. } => {}
        }
        Ok(())
    }
}

/// # One
///
/// 1, the serde default of an amount, decay or efficiency.
fn one() -> f64 {
    1.0
}

/// # Luxury
///
/// 2, the serde default tier of an added desire.
fn luxury() -> usize {
    2
}

/// Failed to load technologies from world data.
#[derive(Debug)]
pub enum TechLoadError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    Duplicate(usize),
    Invalid(String),
}

impl fmt::Display for TechLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "read techs: {err}"),
            Self::Toml(err) => write!(f, "parse techs: {err}"),
            Self::Duplicate(id) => write!(f, "duplicate tech id {id}"),
            Self::Invalid(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for TechLoadError {}

/// TOML document that carries a `techs` array. Other tables are ignored.
#[derive(Debug, Deserialize)]
struct TechsFile {
    #[serde(default)]
    techs: Vec<TechFile>,
}

#[derive(Debug, Deserialize)]
struct TechFile {
    id: usize,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    cost: f64,
    #[serde(default)]
    parents: Vec<usize>,
    #[serde(default)]
    start: bool,
    #[serde(default)]
    processes: Vec<usize>,
    #[serde(default)]
    goods: Vec<usize>,
    #[serde(default)]
    desire_changes: Vec<DesireChange>,
    #[serde(default)]
    features: Vec<String>,
}

impl Technology {
    /// # New
    ///
    /// A tech with this id, name, experience `cost`, and `categories`.
    /// No parents, no unlocks, tier 0, and not known from the start.
    /// Returns that tech.
    pub fn new(id: usize, name: impl Into<String>, cost: f64, categories: &[&str]) -> Self {
        Technology {
            id,
            name: name.into(),
            description: String::new(),
            categories: categories.iter().map(|tag| tag.to_string()).collect(),
            cost,
            parents: Vec::new(),
            children: Vec::new(),
            tier: 0,
            start: false,
            processes: Vec::new(),
            goods: Vec::new(),
            desire_changes: Vec::new(),
            features: Vec::new(),
        }
    }

    /// # Get Features
    ///
    /// Returns the feature keys this technology unlocks.
    pub fn get_features(&self) -> &[String] {
        &self.features
    }

    /// # Get Id
    ///
    /// Returns this technology's id.
    pub fn get_id(&self) -> usize {
        self.id
    }

    /// # Shares Category
    ///
    /// Whether any of `categories` is one of [`Self::categories`]. Tags
    /// match exactly. Returns that check.
    pub fn shares_category(&self, categories: &[String]) -> bool {
        categories.iter().any(|tag| self.categories.contains(tag))
    }

    /// # Load From Path
    ///
    /// `path` is a TOML file. Reads it and passes the text to
    /// [`Self::load_from_toml`]. Returns the techs keyed by id, or the first
    /// error.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<BTreeMap<usize, Technology>, TechLoadError> {
        let text = std::fs::read_to_string(path.as_ref()).map_err(TechLoadError::Io)?;
        Self::load_from_toml(&text)
    }

    /// # Load From Toml
    ///
    /// `text` is a TOML document. The `techs` array is read. Other tables
    /// stay for their own loaders.
    ///
    /// Id 0 is none, so it is rejected, and so is a repeated id. A category
    /// may not be blank, and no list may repeat an entry. A tech known from
    /// the start may cost 0. Any other tech needs a finite cost above 0.
    /// Links to goods, processes, and other techs are checked later by
    /// [`crate::game::techtree::TechTree::link`].
    ///
    /// Returns the techs keyed by id, or the first error.
    pub fn load_from_toml(text: &str) -> Result<BTreeMap<usize, Technology>, TechLoadError> {
        let file: TechsFile = toml::from_str(text).map_err(TechLoadError::Toml)?;
        let mut techs = BTreeMap::new();
        for row in file.techs {
            if techs.contains_key(&row.id) {
                return Err(TechLoadError::Duplicate(row.id));
            }
            let tech = row.into_tech()?;
            techs.insert(tech.id, tech);
        }
        Ok(techs)
    }
}

/// # Repeats
///
/// Whether `list` holds any entry twice. Returns that check.
fn repeats<T: std::hash::Hash + Eq>(list: &[T]) -> bool {
    list.iter().collect::<HashSet<_>>().len() != list.len()
}

impl TechFile {
    fn into_tech(self) -> Result<Technology, TechLoadError> {
        let id = self.id;
        if id == 0 {
            return Err(TechLoadError::Invalid("tech id 0 is reserved for none".into()));
        }
        let floor_ok = if self.start { self.cost >= 0.0 } else { self.cost > 0.0 };
        if !(self.cost.is_finite() && floor_ok) {
            return Err(TechLoadError::Invalid(format!("tech {id} needs a finite cost above 0, got {}", self.cost)));
        }
        let categories: Vec<String> = self.categories.iter().map(|tag| tag.trim().to_string()).collect();
        if categories.iter().any(|tag| tag.is_empty()) {
            return Err(TechLoadError::Invalid(format!("tech {id} has a blank category")));
        }
        let repeated = [
            ("category", repeats(&categories)),
            ("parent", repeats(&self.parents)),
            ("process", repeats(&self.processes)),
            ("good", repeats(&self.goods)),
            ("feature", repeats(&self.features)),
        ];
        if let Some((what, _)) = repeated.iter().find(|(_, repeated)| *repeated) {
            return Err(TechLoadError::Invalid(format!("tech {id} repeats a {what}")));
        }
        for change in &self.desire_changes {
            change.check(id)?;
        }
        Ok(Technology {
            id,
            name: self.name,
            description: self.description,
            categories,
            cost: self.cost,
            parents: self.parents,
            children: Vec::new(),
            tier: 0,
            start: self.start,
            processes: self.processes,
            goods: self.goods,
            desire_changes: self.desire_changes,
            features: self.features,
        })
    }
}
