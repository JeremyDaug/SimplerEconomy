#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

use rand::SeedableRng;
use rand::seq::SliceRandom;
use rand::RngCore;

use crate::game::actor::Actor;
use crate::game::firm::{buffer_days, Firm, FirmBudget};
use crate::game::good::TIME;
use crate::game::deal::{self, DealDay, DealGood, DealStats};
use crate::game::pop::{buy_step, grid_down, Pop, SellOffer, ShopBook};
use crate::game::process::{InputType, Process};
use crate::game::config::{
    CURRENCY_STEP, MIN_PRICE, MarketConfig,
};
use crate::game::factuals::Factuals;
pub use crate::game::market_ownership::{OwnershipSubject, OwnershipRight};

/// # Posted Offers
///
/// Units of each good in `offers`.
///
/// Amounts of the same good add. A non-positive amount is left out.
/// Returns those totals.
fn posted_offers(offers: &[SellOffer]) -> HashMap<usize, f64> {
    let mut totals = HashMap::new();
    for offer in offers {
        if offer.amount > 0.0 {
            *totals.entry(offer.good).or_insert(0.0) += offer.amount;
        }
    }
    totals
}

/// Why a pop was removed today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopExit {
    /// Household count was under 1 after growth and the population cap.
    UnderOneHousehold,
    /// The pop split off to work a labor line, matched pop `into`, and
    /// merged into it.
    Merged { into: usize },
}

/// A firm a pop founded.
///
/// `turn` is the day it was founded. `firm` is the new firm, `owner` the
/// pop that owns it, `founder` the pop the founding came from, and `good`
/// the short good it makes. In a normal founding the founder pays the capital and `owner` is the pop split off from it, or the founder itself
/// when it refounds. In an owner split the founder is the owner pop that
/// split in half and `owner` is the new half, which paid the capital.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmFounding {
    pub turn: u64,
    pub firm: usize,
    pub owner: usize,
    pub founder: usize,
    pub good: usize,
    /// Whether an owner split founded it, see
    /// [`crate::playstate::PlayState::found_by_owner_split`].
    pub owner_split: bool,
}

/// Coin an owner paid into its own firm for a new line.
///
/// `turn` is the day. `pop` paid `amount` of the principal into `firm`,
/// which added a line running `process` for the short good `good`.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnerReinvestment {
    pub turn: u64,
    pub pop: usize,
    pub firm: usize,
    pub process: usize,
    pub good: usize,
    pub amount: f64,
}

/// Households that split off a pop to run a labor or craft line.
///
/// `turn` is the day. `from` is the pop they left and `pop` the new pop.
/// `process` is the labor or craft line the pop did not run before.
/// `merged_into` is the pop it merged
/// into that same day, or `None` when it stayed its own pop.
#[derive(Debug, Clone, PartialEq)]
pub struct LaborSplit {
    pub turn: u64,
    pub from: usize,
    pub pop: usize,
    pub households: f64,
    pub process: usize,
    pub merged_into: Option<usize>,
}

/// A craft-and-labor pop that cut its dying craft to nothing.
///
/// `turn` is the day, `pop` the pop, `craft` the craft process it cut to a
/// target of 0 and kept, and `labor` the labor process it runs beside it.
/// `cause` is why the craft was dying.
#[derive(Debug, Clone, PartialEq)]
pub struct CraftDrop {
    pub turn: u64,
    pub pop: usize,
    pub craft: usize,
    pub labor: usize,
    pub cause: CraftDeath,
}

/// Why a craft beside a labor line was dying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CraftDeath {
    /// It finished no run for `pop.craft_dying_days` days in a row.
    Idle,
    /// Its revenue over `pop.craft_loss_days` days was below its input cost.
    Loss,
}

/// A pop removed today.
///
/// `id` is the pop. `why` is the rule that removed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PopRemoval {
    pub id: usize,
    pub why: PopExit,
}

/// The market. Member ids point at actors. Goods hold the day's ledger.
/// One action between actors, recorded for the visualizer.
#[derive(Debug, Clone)]
pub enum SimEvent {
    Trade { buyer: usize, buyer_firm: bool, seller: usize, seller_firm: bool, good: usize, money: f64 },
    Dividend { firm: usize, pop: usize, amount: f64 },
    Migration { from: usize, to: usize, households: f64 },
    Split { parent: usize, child: usize },
    FoundFirm { pop: usize, firm: usize },
    DiePop { id: usize },
    DieFirm { id: usize },
}

#[derive(Debug, Clone)]
pub struct Market {
    /// Unique id.
    pub id: usize,
    /// Seed for the day's rng. Planning draws from the same one.
    pub day_seed: u64,
    /// Shared rng for the day. Planning locks it to draw.
    pub day_rng: std::sync::Arc<std::sync::Mutex<rand::rngs::StdRng>>,
    /// Pop ids present here.
    pub pops: HashSet<usize>,
    /// Firm ids present here.
    pub firms: HashSet<usize>,
    /// Per-good quantity record. Keyed by good id.
    pub goods: HashMap<usize, MarketGood>,
    /// Abstract market value of one unit, in units of the principal
    /// currency. Keyed by good id.
    ///
    /// A missing good has no stored value. See [`Self::principal`].
    pub amv: HashMap<usize, f64>,
    /// Value of one unit of time, in units of the principal currency.
    ///
    /// 1 until [`Self::anchor_prices`] sets it.
    pub time_price: f64,
    /// Distance / size multiplier on deal bulk. 0 on a one-hex market.
    pub friction: f64,
    /// Tender goods. Can be any number of goods up to the number of goods marked as 'currency'.
    pub currencies: Vec<usize>,
    /// Pops removed today. [`Self::reset_day`] clears them.
    pop_removals: Vec<PopRemoval>,
    /// Rights in special goods. Empty means none are issued.
    pub(crate) ownership: Vec<crate::game::market_ownership::OwnershipRight>,
    /// Actions this day, for the visualizer. Cleared by the reader.
    pub events: std::sync::Arc<std::sync::Mutex<Vec<SimEvent>>>,
    /// Central record for each auctioned good: price, revenue, liquidation, history, trend.
    pub auction_records: std::collections::HashMap<usize, crate::game::auction_record::AuctionRecord>,
    /// Firms founded here, oldest first.
    pub foundings: Vec<FirmFounding>,
    /// Tech shared by everyone in this market, see
    /// [`crate::game::techtree::TechTree`]. A firm uses it on top of its
    /// own, and pops' craft runs teach it.
    pub tech: crate::game::techtree::TechState,
    /// Spread progress toward this market of techs firms here know, see
    /// [`crate::game::techtree::TechTree::spread_day`].
    pub tech_spread: std::collections::BTreeMap<usize, f64>,
    /// Techs unlocked here, by the market or a firm, oldest first.
    pub tech_unlocks: Vec<crate::game::techtree::TechUnlock>,
    /// Techs whose desire changes this market has made, see
    /// [`crate::playstate::PlayState::apply_tech_desires`].
    pub desire_techs: std::collections::BTreeSet<usize>,
    /// Coin owners paid into their own firms for new lines, oldest first.
    pub reinvestments: Vec<OwnerReinvestment>,
    /// Labor splits here, oldest first.
    pub labor_splits: Vec<LaborSplit>,
    /// Dying crafts dropped here, oldest first.
    pub craft_drops: Vec<CraftDrop>,
    /// Turn each pop lost its last live firm, by pop id. A pop with a live
    /// firm has no row. [`crate::playstate::PlayState`] keeps it.
    pub idle_owners: HashMap<usize, u64>,
    /// Days each seller's offer of a good has been left with units unsold,
    /// by seller and good. A partial sale adds less than a day, see
    /// [`Self::age_soft_offers`]. A sell-out or a day without the offer drops
    /// the row. [`Self::hard_offers`] reads it.
    pub soft_days: HashMap<(Actor, usize), f64>,
    /// Today's ask, by seller and good, set once the offers are posted
    /// while `deal.enabled` is on. A seller with no row asks the market
    /// price rounded down to the tick.
    pub deal_asks: HashMap<(Actor, usize), f64>,
    /// Mean coin of the market's pops at the start of today's shops, in the
    /// principal currency. The wealth bonus reads it.
    pub deal_mean_coin: f64,
    /// Today's deal counts, see [`crate::game::deal::DealStats`].
    pub deal_stats: crate::game::deal::DealStats,
    /// Units and coin value each seller gave today, by seller and good.
    /// Filled by [`Self::write_deal_day`] so taxes can read it after the shops.
    pub sold: HashMap<(Actor, usize), (f64, f64)>,
}
