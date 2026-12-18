//! Religions: belief a pop holds, the desires it brings, and the
//! institutions tied to it. See `docs/handoff/religion.md`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;

use serde::Deserialize;

use crate::game::desire::{DemoDesire, DesireTarget, DesireTargetType};
use crate::game::institution::InstitutionData;

/// Religion id `0`. A pop with this religion believes in none.
///
/// The record stored under this id is the placeholder that competes with
/// real religions for believers, see [`Religion::attraction`].
pub const NO_RELIGION: usize = 0;

/// # Religion
///
/// A belief a pop may hold. Cribbed from [`crate::game::culture::Culture`]:
/// it carries demographic desires that every believer takes on.
///
/// Id [`NO_RELIGION`] is the placeholder for holding no religion. It has no
/// desires and no institutions, and only its attraction matters.
#[derive(Debug, Clone)]
pub struct Religion {
    /// The unique id of the religion. [`NO_RELIGION`] is the placeholder.
    pub id: usize,
    /// The name of the religion.
    pub name: String,
    /// Demographic desires keyed by `DemoDesire.id`. Each believer takes
    /// them on, scaled to its size, see
    /// [`crate::game::pop::Pop::set_religion`].
    pub desires: HashMap<usize, DemoDesire>,
    /// How strongly this religion draws a pop that reconsiders its belief.
    ///
    /// A pop that reconsiders picks a religion with odds in proportion to
    /// each one's attraction, see [`pick_religion`]. Finite and `>= 0`. `0`
    /// never draws anyone.
    pub attraction: f64,
    /// Ids of the institutions tied to this religion, such as its church.
    ///
    /// Each one is an [`InstitutionData`] whose `religion` is this id.
    pub institutions: Vec<usize>,
}

impl Religion {
    /// # New
    ///
    /// A religion with this id and name, no desires, no institutions, and
    /// an attraction of 1.
    pub fn new(id: usize, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            desires: HashMap::new(),
            attraction: 1.0,
            institutions: Vec::new(),
        }
    }

    /// # With Attraction
    ///
    /// Sets [`Self::attraction`]. Returns this religion.
    pub fn with_attraction(mut self, attraction: f64) -> Self {
        debug_assert!(attraction.is_finite() && attraction >= 0.0);
        self.attraction = attraction;
        self
    }

    /// # With Institution
    ///
    /// Lists institution `id` as tied to this religion. An id already
    /// listed stays where it is. Returns this religion.
    pub fn with_institution(mut self, id: usize) -> Self {
        if !self.institutions.contains(&id) {
            self.institutions.push(id);
        }
        self
    }

    /// # With Desire
    ///
    /// Adds a demographic desire keyed by its id.
    ///
    /// Debug-asserts that the desire's tier is 0, 1, or 2. Panics if a
    /// desire with the same id already exists. Returns this religion.
    pub fn with_desire(mut self, desire: DemoDesire) -> Self {
        debug_assert!(desire.tier <= 2, "Desire tier must be 0, 1, or 2.");
        let id = desire.id;
        if self.desires.insert(id, desire).is_some() {
            panic!("DemoDesire {id} already exists on religion {}.", self.id);
        }
        self
    }

    /// # Find Desire
    ///
    /// The demographic desire stored under `desire_id`, if any.
    pub fn find_desire(&self, desire_id: usize) -> Option<&DemoDesire> {
        self.desires.get(&desire_id)
    }

    /// # Is Placeholder
    ///
    /// Whether this is the [`NO_RELIGION`] record. Returns that check.
    pub fn is_placeholder(&self) -> bool {
        self.id == NO_RELIGION
    }
}

/// # Pick Religion
///
/// Draws a religion for a pop that reconsiders its belief.
///
/// `religions` is every stored religion as `(id, attraction)`, in
/// ascending id order. `roll` is a draw in `0..1`. Each religion's odds
/// are its attraction over the sum of all attractions. Returns the id
/// drawn, or `None` when the attractions sum to 0.
pub fn pick_religion(religions: &[(usize, f64)], roll: f64) -> Option<usize> {
    let total: f64 = religions.iter().map(|&(_, attraction)| attraction).sum();
    if !(total > 0.0) {
        return None;
    }
    let mut at = roll.clamp(0.0, 1.0) * total;
    for &(id, attraction) in religions {
        if attraction <= 0.0 {
            continue;
        }
        if at < attraction {
            return Some(id);
        }
        at -= attraction;
    }
    // A roll at the top edge falls to the last religion that draws anyone.
    religions.iter().rev().find(|&&(_, attraction)| attraction > 0.0).map(|&(id, _)| id)
}

/// Failed to load religions or institutions.
#[derive(Debug)]
pub enum ReligionLoadError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    /// A religion or institution id is listed twice.
    Duplicate(String),
    /// A value is out of its bounds, or a link does not match.
    Invalid(String),
}

impl fmt::Display for ReligionLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "read religions: {err}"),
            Self::Toml(err) => write!(f, "parse religions: {err}"),
            Self::Duplicate(msg) | Self::Invalid(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for ReligionLoadError {}

/// The religions and institutions one file holds.
#[derive(Debug, Default)]
pub struct ReligionSet {
    /// Religions keyed by id.
    pub religions: BTreeMap<usize, Religion>,
    /// Institutions keyed by id.
    pub institutions: BTreeMap<usize, InstitutionData>,
}

#[derive(Debug, Deserialize)]
struct ReligionsFile {
    #[serde(default)]
    religions: Vec<ReligionFile>,
    #[serde(default)]
    institutions: Vec<InstitutionData>,
}

#[derive(Debug, Deserialize)]
struct ReligionFile {
    id: usize,
    name: String,
    #[serde(default = "one")]
    attraction: f64,
    #[serde(default)]
    desires: Vec<ReligionDesireFile>,
}

/// One religion desire: a single good, consumed, at efficiency 1.
#[derive(Debug, Deserialize)]
struct ReligionDesireFile {
    id: usize,
    good: usize,
    #[serde(default = "one")]
    amount: f64,
    tier: usize,
}

/// # One
///
/// The serde default for an attraction or a desire amount. Returns 1.
fn one() -> f64 {
    1.0
}

impl ReligionSet {
    /// # Load From Path
    ///
    /// `path` is a TOML file. Reads it and passes the text to
    /// [`Self::load_from_toml`]. Returns that set, or the first error.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, ReligionLoadError> {
        let text = std::fs::read_to_string(path.as_ref()).map_err(ReligionLoadError::Io)?;
        Self::load_from_toml(&text)
    }

    /// # Load From Toml
    ///
    /// `text` is a TOML document with `religions` and `institutions` arrays.
    ///
    /// A repeated religion or institution id is an error. Attraction is
    /// finite and `>= 0`. A desire's tier is 0, 1, or 2, and its amount is
    /// finite and `>= 1`. The placeholder [`NO_RELIGION`] may not carry
    /// desires. Each institution is checked by [`InstitutionData::check`], its
    /// religion must be in this file and not the placeholder, and it is
    /// listed on that religion. Goods are checked later against the world,
    /// see [`crate::game::factuals::Factuals::insert_religions`].
    ///
    /// Returns the set, or the first error.
    pub fn load_from_toml(text: &str) -> Result<Self, ReligionLoadError> {
        let file: ReligionsFile = toml::from_str(text).map_err(ReligionLoadError::Toml)?;
        let mut set = ReligionSet::default();
        // Religions first, so institutions can link to them.
        for row in file.religions {
            if set.religions.contains_key(&row.id) {
                return Err(ReligionLoadError::Duplicate(format!("religion id {} is repeated", row.id)));
            }
            if !(row.attraction.is_finite() && row.attraction >= 0.0) {
                return Err(ReligionLoadError::Invalid(format!(
                    "religion {} needs a finite attraction >= 0, got {}",
                    row.id, row.attraction
                )));
            }
            if row.id == NO_RELIGION && !row.desires.is_empty() {
                return Err(ReligionLoadError::Invalid("the no-religion placeholder may not carry desires".into()));
            }
            let mut religion = Religion::new(row.id, row.name).with_attraction(row.attraction);
            for desire in row.desires {
                if desire.tier > 2 {
                    return Err(ReligionLoadError::Invalid(format!(
                        "religion {} desire {} needs tier 0, 1, or 2, got {}",
                        row.id, desire.id, desire.tier
                    )));
                }
                if !(desire.amount.is_finite() && desire.amount >= 1.0) {
                    return Err(ReligionLoadError::Invalid(format!(
                        "religion {} desire {} needs a finite amount >= 1, got {}",
                        row.id, desire.id, desire.amount
                    )));
                }
                if religion.desires.contains_key(&desire.id) {
                    return Err(ReligionLoadError::Duplicate(format!(
                        "religion {} repeats desire id {}",
                        row.id, desire.id
                    )));
                }
                let mut demo = DemoDesire::new(desire.id)
                    .with_good(DesireTarget::new(desire.good, DesireTargetType::Consume, 1.0))
                    .with_amount(desire.amount);
                demo.tier = desire.tier;
                religion = religion.with_desire(demo);
            }
            set.religions.insert(religion.id, religion);
        }
        // Institutions, each listed on its religion.
        for data in file.institutions {
            if set.institutions.contains_key(&data.id) {
                return Err(ReligionLoadError::Duplicate(format!("institution id {} is repeated", data.id)));
            }
            data.check().map_err(ReligionLoadError::Invalid)?;
            let Some(religion) = set.religions.get_mut(&data.religion) else {
                return Err(ReligionLoadError::Invalid(format!(
                    "institution {} names religion {}, which is not in this file",
                    data.id, data.religion
                )));
            };
            if religion.is_placeholder() {
                return Err(ReligionLoadError::Invalid(format!(
                    "institution {} may not belong to the no-religion placeholder",
                    data.id
                )));
            }
            if !religion.institutions.contains(&data.id) {
                religion.institutions.push(data.id);
            }
            set.institutions.insert(data.id, data);
        }
        Ok(set)
    }
}

#[cfg(test)]
mod religion_should {
    use super::*;

    #[test]
    fn pick_each_religion_in_proportion_to_its_attraction() {
        let religions = [(0, 1.0), (1, 3.0)];
        assert_eq!(pick_religion(&religions, 0.0), Some(0));
        assert_eq!(pick_religion(&religions, 0.24), Some(0));
        assert_eq!(pick_religion(&religions, 0.26), Some(1));
        assert_eq!(pick_religion(&religions, 1.0), Some(1));
    }

    #[test]
    fn pick_nothing_when_no_religion_draws_anyone() {
        assert_eq!(pick_religion(&[(0, 0.0), (1, 0.0)], 0.5), None);
        assert_eq!(pick_religion(&[], 0.5), None);
    }

    #[test]
    fn skip_a_religion_with_no_attraction() {
        assert_eq!(pick_religion(&[(0, 0.0), (1, 2.0)], 0.0), Some(1));
    }

    #[test]
    fn load_religions_and_list_each_institution_on_its_religion() {
        let set = ReligionSet::load_from_toml(
            r#"
            [[religions]]
            id = 0
            name = "none"
            attraction = 2.0

            [[religions]]
            id = 1
            name = "temple"
            desires = [ { id = 1, good = 109, tier = 1 }, { id = 2, good = 108, amount = 2.0, tier = 2 } ]

            [[institutions]]
            id = 4
            name = "temple church"
            religion = 1
            "#,
        )
        .unwrap();
        assert_eq!(set.religions[&0].attraction, 2.0);
        assert!(set.religions[&0].is_placeholder());
        let temple = &set.religions[&1];
        assert_eq!(temple.attraction, 1.0);
        assert_eq!(temple.institutions, vec![4]);
        assert_eq!(temple.find_desire(2).unwrap().tier, 2);
        assert_eq!(temple.find_desire(2).unwrap().amount, 2.0);
        assert_eq!(set.institutions[&4].tithe_rate, 0.1);
    }

    #[test]
    fn reject_desires_on_the_placeholder() {
        let err = ReligionSet::load_from_toml(
            r#"
            [[religions]]
            id = 0
            name = "none"
            desires = [ { id = 1, good = 109, tier = 1 } ]
            "#,
        );
        assert!(matches!(err, Err(ReligionLoadError::Invalid(_))));
    }

    #[test]
    fn reject_an_institution_of_an_unknown_religion() {
        let err = ReligionSet::load_from_toml(
            r#"
            [[institutions]]
            id = 1
            name = "lost"
            religion = 3
            "#,
        );
        assert!(matches!(err, Err(ReligionLoadError::Invalid(_))));
    }

    #[test]
    fn load_religions_from_the_world_folder() {
        // data/world/religions.toml is read with the world. The church's
        // charity and services are modules, not the flat good fields.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let factuals = crate::game::factuals::Factuals::load_from_path(root.join("data/world")).unwrap();
        assert!(factuals.has_religion_choice());
        let temple = factuals.get_religion(1).unwrap();
        assert_eq!(temple.institutions, vec![1]);
        assert_eq!(temple.find_desire(1).unwrap().tier, 1);
        assert_eq!(temple.find_desire(2).unwrap().amount, 10.0);
        let church = factuals.get_institution(1).unwrap();
        assert_eq!(church.tithe_rate, 0.1);
        let produce = church.modules.iter().find_map(|module| module.produce());
        assert_eq!(produce.map(|(good, _, _)| good), Some(108));
        let services = church.modules.iter().find_map(|module| module.services());
        let outputs = services.map(|(_, rows, _)| rows.iter().map(|row| row.good).collect::<Vec<_>>());
        assert_eq!(outputs, Some(vec![109]));
    }
}
