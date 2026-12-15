use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::Path;

use serde::Deserialize;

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
        }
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
        ];
        if let Some((what, _)) = repeated.iter().find(|(_, repeated)| *repeated) {
            return Err(TechLoadError::Invalid(format!("tech {id} repeats a {what}")));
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
        })
    }
}
