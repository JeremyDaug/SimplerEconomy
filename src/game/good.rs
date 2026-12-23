use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::game::actor::Actor;

/// Foundational good id. Time is 0; other goods start at 1.
/// Exception to "0 means none" for good ids.
pub const TIME: usize = 0;

/// Core goods the sim always expects. Packed at the front of the world data.
/// Shared so no module hardcodes a local copy that can drift.
pub const LAND: usize = 1;
pub const LAND_USE: usize = 2;
pub const SHORELINE: usize = 3;
pub const SHORELINE_USE: usize = 4;
pub const LONGSHOREMAN_LABOR: usize = 5;
pub const PORT_HANDLING: usize = 6;
pub const CARGO: usize = 7;
pub const CLERICAL_WORK: usize = 8;
pub const MANAGERIAL_WORK: usize = 9;
pub const BUREAUCRACY: usize = 10;
pub const ENFORCEMENT: usize = 11;
pub const MILITARY_SUPPLIES: usize = 12;

/// Base id for share goods. The abstract template is this id.
/// A firm's shares are `firm_id + SHARE_BASE`.
pub const SHARE_BASE: usize = 10_000;

/// Shares issued per firm for now. Later this depends on size, tech, and law.
pub const SHARES_PER_FIRM: f64 = 10.0;

fn default_decay_rate() -> f64 {
    1.0
}

/// # Good
///
/// Goods are things that are bought, sold, and traded in the economy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Good {
    /// Unique ID of the good
    pub id: usize,
    /// The name of the good, should be unique.
    pub name: String,

    /// What class the good this is in.
    ///
    /// This is another good which exists. it points to the 'ideal' example of the
    /// class of good. Think generic bread vs wonder bread.
    #[serde(default)]
    pub class: Option<usize>,

    /// The rate that the good decays.
    ///
    /// [0, 1]
    ///
    /// Decay rate of 0, means no decay, decay of 1 means it always decays.
    /// Missing world-data keys default to 1.0 (full daily decay).
    #[serde(default = "default_decay_rate")]
    pub decay_rate: f64,
    /// Share of a unit lost on a day it is used and not consumed, as a
    /// process's capital or a desire's used good.
    ///
    /// [0, 1]
    ///
    /// A unit used that day loses this instead of [`Self::decay_rate`], see
    /// [`Self::working_decay`]. It is usually above the decay rate, so a
    /// tool at work wears faster than one that sits idle. 0 means the good
    /// wears at its decay rate. Missing world-data keys default to 0.
    #[serde(default)]
    pub wear_rate: f64,
    /// What the good decays into.
    ///
    /// General Rule 1, what it decays into should be of similar mass .
    ///
    /// General Rule 2, it should only decay into goods that are either indestructable
    /// or decay into nothing.
    #[serde(default)]
    pub decay_result: HashMap<usize, f64>,

    /// The mass(kg) of the object, used as part of transportation, storage, and friction
    /// cost calculations.
    pub mass: f64,
    /// The volume (m^3) needed to store the object, used as part of transportation,
    /// storage, and friction cost calculations.
    pub volume: f64,

    /// Tags which modify how the good is treated in markets.
    #[serde(default)]
    pub tags: HashSet<GoodTag>,

    /// Categories that a Good belongs to. A tool for searching, sorting, and refining
    /// goods into various sections. For example, a bucket of desires should all be
    /// goods which share a primary category.
    #[serde(default)]
    pub categories: Vec<String>,

    /// Storage: the classes this good belongs to for storage services, and,
    /// when the good is itself a storage service, what it does. See
    /// [GoodStorage] and [crate::game::storage].
    #[serde(default)]
    pub storage: GoodStorage,
}

/// # Good Storage
///
/// How a good takes part in storage services, see [crate::game::storage].
///
/// Both halves are data. A stored good lists the **classes** it belongs to
/// (for example `dry_goods`), and a storage service good, such as
/// `warehousing`, carries a [StorageRule] naming the classes it protects. A
/// new storage tier (cold storage, a granary) is one more service good with
/// its own rule, and no code.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GoodStorage {
    /// Storage classes this good belongs to. Empty means no storage service
    /// protects it.
    pub classes: Vec<String>,
    /// Present when this good is a storage service.
    pub service: Option<StorageRule>,
}

/// # Storage Rule
///
/// What one unit of a storage service good does for the stock its holder
/// keeps overnight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StorageRule {
    /// Storage classes of goods the service protects.
    pub protects: Vec<String>,
    /// Units of protected goods one unit of the service covers for a night.
    pub capacity: f64,
    /// What a covered unit's nightly decay is multiplied by, in `[0, 1]`: 0.2
    /// cuts the decay by 80%, 1 does nothing.
    pub decay_multiplier: f64,
}

impl Good {
    pub fn with_id(mut self, id: usize) -> Self {
        self.id = id;
        self
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    pub fn with_class(mut self, class: Option<usize>) -> Self {
        self.class = class;
        self
    }

    pub fn with_decay_rate(mut self, decay_rate: f64) -> Self {
        debug_assert!(decay_rate >= 0.0 && decay_rate <= 1.0);
        self.decay_rate = decay_rate;
        self
    }

    pub fn with_wear_rate(mut self, wear_rate: f64) -> Self {
        debug_assert!(wear_rate >= 0.0 && wear_rate <= 1.0);
        self.wear_rate = wear_rate;
        self
    }

    /// # Working Decay
    ///
    /// Share of a unit lost on a day it is used and not consumed, as a
    /// process's capital or a desire's used good.
    ///
    /// [`Self::wear_rate`] when it is above 0, else [`Self::decay_rate`],
    /// at most 1. A [`GoodTag::Exposure`] good does not decay while owned,
    /// so with no wear rate it does not wear either: 0. Anything that
    /// values or wears a used good reads this. Returns that share.
    pub fn working_decay(&self) -> f64 {
        let rate = if self.wear_rate > 0.0 {
            self.wear_rate
        } else if self.tags.contains(&GoodTag::Exposure) {
            0.0
        } else {
            self.decay_rate
        };
        rate.clamp(0.0, 1.0)
    }

    pub fn with_decay_result(mut self, decay_result: HashMap<usize, f64>) -> Self {
        self.decay_result = decay_result;
        self
    }

    pub fn with_mass(mut self, mass: f64) -> Self {
        self.mass = mass;
        self
    }

    pub fn with_volume(mut self, volume: f64) -> Self {
        self.volume = volume;
        self
    }

    pub fn with_tags(mut self, tags: HashSet<GoodTag>) -> Self {
        self.tags = tags;
        self
    }

    pub fn with_categories(mut self, categories: Vec<String>) -> Self {
        self.categories = categories;
        self
    }

    /// # With Storage Classes
    ///
    /// Puts this good in the given storage classes, see [GoodStorage].
    pub fn with_storage_classes(mut self, classes: &[&str]) -> Self {
        self.storage.classes = classes.iter().map(|c| c.to_string()).collect();
        self
    }

    /// # With Storage Service
    ///
    /// Makes this good a storage service with `rule`, see [StorageRule].
    pub fn with_storage_service(mut self, rule: StorageRule) -> Self {
        self.storage.service = Some(rule);
        self
    }

    /// # Storage Rule
    ///
    /// The rule of this good if it is a storage service.
    pub fn storage_rule(&self) -> Option<&StorageRule> {
        self.storage.service.as_ref()
    }

    /// # Is Stored In
    ///
    /// Whether this good is in any of the storage `classes`.
    pub fn is_stored_in(&self, classes: &[String]) -> bool {
        self.storage.classes.iter().any(|class| classes.contains(class))
    }

    /// Sets the Transport tag to this efficiency, replacing any previous one.
    /// Must be `> 0.0`.
    pub fn with_transport_efficiency(mut self, efficiency: f64) -> Self {
        self.set_transport_efficiency(efficiency);
        self
    }

    /// Sets the Transport tag to this efficiency, replacing any previous one.
    /// Must be `> 0.0`.
    pub fn set_transport_efficiency(&mut self, efficiency: f64) -> &mut Self {
        self.tags.retain(|tag| tag.transport_efficiency().is_none());
        self.tags.insert(GoodTag::transport(efficiency));
        self
    }

    /// # Is Buyable
    ///
    /// Whether the open market can trade this good.
    ///
    /// A good tagged [`GoodTag::Untradeable`] cannot be traded. A good tagged
    /// [`GoodTag::Auctioned`] trades only by auction, so the open market
    /// posts no bid or offer for it. Returns false for either tag.
    pub fn is_buyable(&self) -> bool {
        !self.is_untradeable() && !self.is_auctioned()
    }

    /// # Is Untradeable
    ///
    /// True when this good is tagged [`GoodTag::Untradeable`], such as a skill.
    pub fn is_untradeable(&self) -> bool {
        self.tags.contains(&GoodTag::Untradeable)
    }

    /// # Is Auctioned
    ///
    /// True when this good is tagged [`GoodTag::Auctioned`].
    pub fn is_auctioned(&self) -> bool {
        self.tags.contains(&GoodTag::Auctioned)
    }

    /// True when this good is tagged [`GoodTag::Share`].
    pub fn is_share(&self) -> bool {
        self.tags.contains(&GoodTag::Share)
    }

    /// # Is Skill
    ///
    /// True when this good is tagged [`GoodTag::Skill`].
    pub fn is_skill(&self) -> bool {
        self.tags.contains(&GoodTag::Skill)
    }

    /// # Is Industrial
    ///
    /// True when this good is tagged [`GoodTag::Industrial`].
    pub fn is_industrial(&self) -> bool {
        self.tags.contains(&GoodTag::Industrial)
    }

    /// # Is Land Use
    ///
    /// # Is Research
    ///
    /// True when this good is tagged [`GoodTag::Research`].
    pub fn is_research(&self) -> bool {
        self.tags.contains(&GoodTag::Research)
    }

    /// # Research Suits
    ///
    /// Whether this research good can teach a tech with `categories`.
    ///
    /// A good that is not research suits none. A research good with no
    /// [`Self::categories`] is general research and suits any tech, even one
    /// with no categories. A research good with categories is specialized
    /// and suits a tech only when one of its categories is one of
    /// `categories`. Returns that check.
    pub fn research_suits(&self, categories: &[String]) -> bool {
        self.is_research()
            && (self.categories.is_empty() || self.categories.iter().any(|tag| categories.contains(tag)))
    }

    /// True when this good is tagged [`GoodTag::LandUse`].
    pub fn is_land_use(&self) -> bool {
        self.tags.contains(&GoodTag::LandUse)
    }

    /// # Is Money
    ///
    /// True when this good is tagged [`GoodTag::Money`].
    pub fn is_money(&self) -> bool {
        self.tags.contains(&GoodTag::Money)
    }

    /// # Token Good
    ///
    /// The good a [`GoodTag::Token`] on this good stands for.
    ///
    /// Returns that id, or `None` when this good has no token tag.
    pub fn token_good(&self) -> Option<usize> {
        self.tags.iter().find_map(|tag| tag.backed_good())
    }

    /// # Credit Issuer
    ///
    /// The actor who issues this good, when it is tagged [`GoodTag::Credit`].
    ///
    /// Returns that actor, or `None` when this good has no credit tag.
    pub fn credit_issuer(&self) -> Option<Actor> {
        self.tags.iter().find_map(|tag| tag.credit_issuer())
    }

    /// # Is Restricted
    ///
    /// True when this good is tagged [`GoodTag::Restricted`].
    pub fn is_restricted(&self) -> bool {
        self.tags.contains(&GoodTag::Restricted)
    }

    /// # Is Immobile
    ///
    /// True when this good is tagged [`GoodTag::Immobile`].
    ///
    /// [`Self::bulk`] still reports the mass and volume.
    pub fn is_immobile(&self) -> bool {
        self.tags.contains(&GoodTag::Immobile)
    }

    /// # May Leave Market
    ///
    /// Whether a shipment may carry this good to another market.
    ///
    /// A trade on this good's own tile does not ask this. A restricted
    /// good stays in its market. Returns false when it is restricted.
    pub fn may_leave_market(&self) -> bool {
        !self.is_restricted()
    }

    /// True if this good can pay intramarket transport / friction.
    pub fn is_transport(&self) -> bool {
        self.tags
            .iter()
            .any(|tag| tag.transport_efficiency().is_some())
    }

    /// Friction cover per unit from the Transport tag, or 0.0 if none.
    pub fn transport_efficiency(&self) -> f64 {
        self.tags
            .iter()
            .find_map(|tag| tag.transport_efficiency())
            .unwrap_or(0.0)
    }

    /// Friction cover from `qty` units. 0 if this is not a transport good.
    pub fn transport_cover(&self, qty: f64) -> f64 {
        qty * self.transport_efficiency()
    }

    /// # Durability
    ///
    /// Calculates the durability of an item (1 - decay_rate).
    ///
    /// Also used for remaining goods after decay.
    pub fn durability(&self) -> f64 {
        1.0 - self.decay_rate
    }

    /// # Bulk
    ///
    /// Calculates the bulk of an item.
    /// Equal to mass + 400 * Volume.
    ///
    /// This is meant to be scaled up or down to match friction scaling and so
    /// it may be added here later.
    ///
    /// Bulk may be negative, but it cannot reduce the transportation cost of a
    /// transaction below the flat friction cost.
    pub fn bulk(&self) -> f64 {
        self.mass + self.volume * 400.0
    }
}

/// # Good Tag
///
/// Tags for goods.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoodTag {
    /// Stays in its market. A trade on that tile can still move it.
    Restricted,
    /// Bulk stays on the good. A transaction's haul leaves that bulk out.
    Immobile,
    /// Good only decays when unowned.
    Exposure,
    /// The good cannot be bought or sold and has no direct pricing.
    Untradeable,
    /// The good trades only by auction, not on the open market. The open
    /// market posts no bid, offer or price move for it. Land is one.
    Auctioned,
    /// A skill. Priced like any other good, and tradeable.
    Skill,
    /// An industrial good. Capital-intensive, and not made by subsistence.
    Industrial,
    /// Research. Pops make it by labor and firms buy it to turn into tech
    /// experience, see [`crate::game::techtree::TechTree::research`].
    Research,
    /// A day's use of land, rented from the land's owner. The subsistence
    /// options "on land" take it as an ordinary input.
    LandUse,
    /// A weapon. The military counts holdings of goods with this tag as force.
    Weapon,
    /// Armor. The military counts holdings of goods with this tag as armor.
    Armor,
    /// Military supplies. Rations and basics the army buys and holds.
    MilitarySupply,
    /// A share in a firm. Always auctioned and bulkless. The abstract
    /// template is [`SHARE_BASE`]; a firm's shares are `firm_id + SHARE_BASE`.
    Share,
    /// A good capable of being used as a money. Allows trade and division down to
    /// 1 / 1000th of a unit.
    Money,
    /// A fiduciary good, without direct value or use, but its trade and movement
    /// affect both its own value and the value of the good it represents. This
    /// stands for that good. Generable by banks, durable, but quickly destroyed
    /// or lost if the backing is lost. The value is the good id.
    Token(usize),
    /// A credit good, without direct value or use. It is an abstract form of credit,
    /// not tied to any specific good, but tied to institutions or governments.
    /// The actor is who issues it or is responsible for it.
    Credit(Actor),
    /// Pays intramarket friction (time, cargo, shipping). The value is
    /// friction cover per unit (1.0 = time baseline). Barter spends it from
    /// the buyer. A mass fill spends it from both sides.
    Transport(f64),
}

impl GoodTag {
    /// Transport tag with this efficiency. Must be `> 0.0`.
    pub fn transport(efficiency: f64) -> Self {
        debug_assert!(
            efficiency > 0.0 && efficiency.is_finite(),
            "transport efficiency must be > 0.0"
        );
        Self::Transport(efficiency)
    }

    /// Efficiency if this is a Transport tag.
    pub fn transport_efficiency(&self) -> Option<f64> {
        match self {
            Self::Transport(efficiency) => Some(*efficiency),
            _ => None,
        }
    }

    /// # Backed Good
    ///
    /// The good id if this is a [`Self::Token`].
    ///
    /// Returns that id, or `None` for any other tag.
    pub fn backed_good(&self) -> Option<usize> {
        match self {
            Self::Token(good) => Some(*good),
            _ => None,
        }
    }

    /// # Credit Issuer
    ///
    /// The actor if this is a [`Self::Credit`].
    ///
    /// Returns that actor, or `None` for any other tag.
    pub fn credit_issuer(&self) -> Option<Actor> {
        match self {
            Self::Credit(actor) => Some(*actor),
            _ => None,
        }
    }
}

impl PartialEq for GoodTag {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Restricted, Self::Restricted)
            | (Self::Immobile, Self::Immobile)
            | (Self::Exposure, Self::Exposure)
            | (Self::Untradeable, Self::Untradeable)
            | (Self::Auctioned, Self::Auctioned)
            | (Self::Skill, Self::Skill)
            | (Self::Industrial, Self::Industrial)
            | (Self::Research, Self::Research)
            | (Self::LandUse, Self::LandUse)
            | (Self::Weapon, Self::Weapon)
            | (Self::Armor, Self::Armor)
            | (Self::MilitarySupply, Self::MilitarySupply)
            | (Self::Share, Self::Share)
            | (Self::Money, Self::Money) => true,
            (Self::Token(a), Self::Token(b)) => a == b,
            (Self::Credit(a), Self::Credit(b)) => a == b,
            (Self::Transport(a), Self::Transport(b)) => a.to_bits() == b.to_bits(),
            _ => false,
        }
    }
}

impl Eq for GoodTag {}

impl Hash for GoodTag {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Transport(efficiency) => efficiency.to_bits().hash(state),
            Self::Token(good) => good.hash(state),
            Self::Credit(actor) => actor.hash(state),
            _ => {}
        }
    }
}

/// Failed to load goods from a world-data file.
#[derive(Debug)]
pub enum GoodLoadError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    Duplicate(usize),
}

impl fmt::Display for GoodLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "read goods: {err}"),
            Self::Toml(err) => write!(f, "parse goods: {err}"),
            Self::Duplicate(id) => write!(f, "duplicate good id {id} in world data"),
        }
    }
}

impl std::error::Error for GoodLoadError {}

/// TOML document that carries a `goods` array. Other tables are ignored.
#[derive(Debug, Deserialize)]
struct GoodsFile {
    #[serde(default)]
    goods: Vec<Good>,
}

impl Good {
    /// # Load From Path
    ///
    /// `path` is a TOML file.
    ///
    /// Reads the file and passes the text to [`Self::load_from_toml`].
    /// Returns the goods keyed by id, or the first error.
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<HashMap<usize, Good>, GoodLoadError> {
        let text = std::fs::read_to_string(path.as_ref()).map_err(GoodLoadError::Io)?;
        Self::load_from_toml(&text)
    }

    /// # Load From Toml
    ///
    /// `text` is a TOML document. The `goods` array is read. Other tables
    /// stay for their own loaders.
    ///
    /// Returns the goods keyed by id. A repeated id is [`GoodLoadError::Duplicate`].
    pub fn load_from_toml(text: &str) -> Result<HashMap<usize, Good>, GoodLoadError> {
        let file: GoodsFile = toml::from_str(text).map_err(GoodLoadError::Toml)?;
        let mut goods = HashMap::new();
        for good in file.goods {
            if goods.contains_key(&good.id) {
                return Err(GoodLoadError::Duplicate(good.id));
            }
            goods.insert(good.id, good);
        }
        Ok(goods)
    }
}
