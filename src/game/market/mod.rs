#![allow(dead_code)]

use crate::game::util::{HashMap, HashSet};

use rand::SeedableRng;
use rand::seq::SliceRandom;
use rand::RngCore;

use crate::game::actor::Actor;
use crate::game::techtree::TechState;
use crate::game::firm::{Firm, FirmBudget};
use crate::game::good::TIME;
use crate::game::deal::{self, DealDay, DealStats};
use crate::game::pop::{Pop, SellOffer};
use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
pub use ownership::{OwnershipSubject, OwnershipRight};

/// # Posted Offers
///
/// Units of each good in `offers`.
///
/// Amounts of the same good add. A non-positive amount is left out.
/// Returns those totals.
fn posted_offers(offers: &[SellOffer]) -> HashMap<usize, f64> {
    let mut totals = HashMap::default();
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
/// the short good it makes. In a normal founding the founder pays the
/// capital and `owner` is the pop split off from it, or the founder itself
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
    pub(crate) ownership: Vec<OwnershipRight>,
    /// Cached daily ownership & control graph built from live share units.
    pub ownership_graph: crate::game::ownership_graph::OwnershipGraph,
    /// Cached daily target profiles (blended share value, price, inputs/outputs)
    /// used by `FirmGoal::Acquire` to score acquisition candidates by value and
    /// vertical supply fit without cross-firm contention during parallel planning.
    pub target_profiles: std::collections::BTreeMap<usize, crate::game::subfirm::FirmTargetProfile>,
    /// Daily telemetry counters for subfirm, buyout, bailout, collapse, and internal trade activity.
    pub subfirm_stats: crate::game::subfirm::SubfirmDayStats,
    /// Active partnership firm pairs `(a, b)` with `a < b`, refreshed daily.
    pub active_partnerships: std::collections::BTreeSet<(usize, usize)>,
    /// Last turn an Association was co-founded in each industry (co-founding cooldown).
    pub association_cofound_last_day: std::collections::BTreeMap<String, u64>,
    /// Daily telemetry counters for Partnerships, Associations, Trusts, Guilds, and Cooperatives.
    pub mutual_stats: crate::game::coordination::MutualDayStats,
    /// Sparse asymmetric relations and public local/foreign reputations.
    pub relations: crate::game::relations::RelationsStore,
    /// Player savings-bank mode and chosen bank, copied from the play state.
    pub player_banking: crate::game::player_banking::PlayerBanking,
    /// Precomputed daily special-offer spread tilt per live firm id.
    pub special_offer_tilt: std::collections::BTreeMap<usize, f64>,
    /// Highest pop id ever observed on this market, preventing dead pop id reuse.
    pub highest_pop_id: usize,
    /// Fiduciary coin creation/retirement flows produced during the latest market day.
    pub last_fiduciary_flows: crate::game::ledger::FiduciaryFlows,
    /// Countercyclical capital buffer (0..=0.05) added to fiduciary checking-bank capital requirements.
    pub countercyclical_buffer: f64,
    /// Closed checking banks of liquidated firms kept while fiduciary credit remains outstanding.
    retained_closed_checking_banks: Vec<crate::game::econ_module::RetainedClosedCheckingBank>,
    /// Rolling 90-day closing money supply snapshots for the countercyclical buffer.
    money_supply_history: std::collections::VecDeque<f64>,
    /// Rolling 90-day daily trade value snapshots for the countercyclical buffer.
    trade_value_history: std::collections::VecDeque<f64>,
    /// Actions this day, for the visualizer. Cleared by the reader, or at
    /// the start of the next turn when no reader took them, see
    /// [`Self::start_event_day`].
    pub events: std::sync::Arc<std::sync::Mutex<Vec<SimEvent>>>,
    /// Actions relations has not applied yet, in the order they happened.
    /// [`Self::take_relation_events`] empties it once per relations step, so
    /// each action counts once, even one recorded after that step.
    pub relation_events: std::sync::Arc<std::sync::Mutex<Vec<SimEvent>>>,
    /// Central record for each auctioned good: price, revenue, liquidation, history, trend.
    pub auction_records: crate::game::util::HashMap<usize, crate::game::auction_record::AuctionRecord>,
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
    /// Units each buyer took from each seller in today's deals, by seller,
    /// buyer, and good. Filled by [`Self::write_deal_day`].
    pub deal_pairs: HashMap<(Actor, Actor, usize), f64>,
    /// The outside world this market trades with, see
    /// [`crate::game::trade::ExternalMarket`]. `None` means no trade across
    /// the border.
    pub external: Option<crate::game::trade::ExternalMarket>,
}

/// A special good whose holders this market records.
///
/// `Firm` is the share of that firm. A holder is a pop. These rights are
/// not bought or sold here.
/// Stored price and quantity for one good in a market.
#[derive(Debug, Clone)]
pub struct MarketGood {
    /// Percent share of the good that successfully sold on the market.
    pub salability: f64,
    /// Percent share of goods that were purchased on the market.
    pub availability: f64,

    // Market Records
    /// Units offered in trade today, whole buy steps only: each seller's
    /// offer is cut to the buy steps it holds, see [`Market::whole_offers`].
    /// An untradeable good, such as a skill, is never posted, so it has no
    /// offered units.
    pub offered: f64,
    /// Units the sellers listed before [`Market::whole_offers`] cut each
    /// offer to whole buy steps. At least `offered`.
    pub raw_offered: f64,
    /// Units of `offered` posted by pops.
    pub pop_offered: f64,
    /// Units of `offered` posted by firms.
    pub firm_offered: f64,
    /// Units sought today.
    pub sought: f64,
    /// Units of `sought` bid by pops.
    pub pop_sought: f64,
    /// Units of `sought` bid by firms.
    pub firm_sought: f64,
    /// Units buyers would have taken today whatever their purse, by good.
    ///
    /// [`Market::market_day`] writes it from each bid before the purse caps
    /// it, so it can be more than [`Self::sought`]. Bids a buyer could not
    /// pay count here as hints of demand.
    pub wanted: f64,
    /// Units bought by pops today.
    pub pop_bought: f64,
    /// Units bought by firms today.
    pub firm_bought: f64,
    /// Units sold by pops today.
    pub pop_sold: f64,
    /// Units sold by firms today.
    pub firm_sold: f64,
    /// Units made today.
    pub production: f64,
    /// Units of `production` made by pops.
    pub pop_production: f64,
    /// Units of `production` made by firms.
    pub firm_production: f64,
    /// Units consumed today, both processes and desires, plus decay and use.
    pub consumption: f64,
    /// Units of `consumption` from pops.
    pub pop_consumption: f64,
    /// Units of `consumption` from firms.
    pub firm_consumption: f64,
    /// Units lost to rot by pops.
    pub pop_decayed: f64,
    /// Units lost to rot by firms.
    pub firm_decayed: f64,
    /// Units that survived from yesterday.
    pub stock: f64,
    /// Units of this good exchanged today.
    pub volume: f64,
    /// Units lost to rot today.
    pub decayed: f64,
    /// Units of this currency paid from one actor to another today.
    pub paid: f64,
    /// Units pops made by subsistence today.
    pub subsisted: f64,
    /// Units pops consumed for their desires today.
    pub eaten: f64,
    /// Days in a row that more was sought than offered.
    ///
    /// [`Market::market_day`] counts it. A day that is not short resets it to 0.
    pub short_days: u32,
    /// Days in a row that some of the good traded.
    ///
    /// [`Market::market_day`] counts it. A day with no trade resets it to 0.
    pub trade_days: u32,
    /// Share of the dearest unit cost added to `market.cost_margin` where
    /// a rising price stops.
    ///
    /// [`Market::move_prices`] moves it: up on a short day, down on a day
    /// that is not short.
    pub cap_lift: f64,
    /// Average units sought past what traded, a day.
    ///
    /// [`Market::market_day`] moves it one part in
    /// `market.unmet_window_days` toward the day's unmet demand, so one
    /// busy day doesn't stand for a lasting want.
    pub unmet: f64,
    /// Live firms on this market with a line whose first output is this
    /// good. [`crate::playstate::PlayState`] counts it before the firms plan.
    pub makers: u32,
    /// Units sought a day, smoothed over `market.unmet_window_days`.
    ///
    /// [`Market::market_day`] moves it one part in the window toward the
    /// day's [`Self::sought`]. A labor keeper's floor reads it.
    pub sought_avg: f64,
    /// Units a day buyers wanted past what traded, smoothed over
    /// `market.unmet_window_days`, whatever their purse.
    ///
    /// [`Market::market_day`] moves it toward [`Self::wanted`] less the
    /// volume, at least 0. See [`Market::demand_gap`].
    pub want_gap: f64,
    /// How hard this good's shortage presses, built up over short days.
    ///
    /// [`Market::market_day`] adds the share of what was sought that was not
    /// offered on a short day and multiplies it by `market.pressure_decay` on
    /// any other day, so it walks down and never resets on one good day. Each
    /// firm chronically short of the good, [`Self::chronic_firms`], adds
    /// `market.chronic_pressure_per_firm` a day. See [`pressure_factor`].
    pub shortage_pressure: f64,
    /// Live firms on this market chronically short of this good as an input,
    /// see [`crate::game::firm::Firm::chronic`].
    /// [`crate::playstate::PlayState`] counts it with [`Self::makers`].
    pub chronic_firms: u32,
    /// Units a day the live firms on this market sought of this good and did
    /// not get, summed, see
    /// [`crate::game::firm::Firm::input_gap_units`].
    /// [`crate::playstate::PlayState`] counts it with [`Self::makers`].
    pub firm_gap: f64,
    /// Smoothed fractional price change a day.
    ///
    /// [`Market::move_prices`] steps it one part in
    /// `market.unmet_window_days` toward today's change. Positive is a
    /// rising price, negative a falling one.
    pub price_trend: f64,
    /// Smoothed recent value of the good, in the principal currency. 0
    /// until a value is written.
    ///
    /// [`Market::move_prices`] steps it one part in
    /// `market.price_memory_days` toward each value it writes, and the first
    /// value sets it. [`Market::reference_price`] reads it.
    pub recent_price: f64,
    /// Units of today's offers the sellers did not need to sell.
    ///
    /// The rest of [`Self::offered`] is hard, see [`Market::hard_offers`].
    /// [`Market::move_prices`] lets a price fall only while what was sought
    /// is under the hard units plus `market.soft_fall_share` of these soft
    /// units. 0 counts every offered unit as hard.
    pub soft_offered: f64,
    /// Today's deal record: trade value, unmet bids and the price pull,
    /// see [`crate::game::deal::DealGood`].
    pub deal: crate::game::deal::DealGood,
}

impl Market {
    /// # Get Player Banking
    ///
    /// Returns the player banking settings.
    pub fn get_player_banking(&self) -> &crate::game::player_banking::PlayerBanking {
        &self.player_banking
    }

    /// # Get Tech State
    ///
    /// Returns the technologies this market knows.
    /// # Take Fiduciary Flows
    ///
    /// Returns and clears the fiduciary coin flows recorded by the latest market day.
    pub fn take_fiduciary_flows(&mut self) -> crate::game::ledger::FiduciaryFlows {
        std::mem::take(&mut self.last_fiduciary_flows)
    }

    /// # Get Retained Closed Checking Banks
    ///
    /// Returns the closed checking banks kept after their host firms were
    /// liquidated while those banks still had outstanding fiduciary credit.
    pub fn get_retained_closed_checking_banks(&self) -> &[crate::game::econ_module::RetainedClosedCheckingBank] {
        &self.retained_closed_checking_banks
    }

    /// # Keep Liquidated Checking Bank
    ///
    /// Stores [firm]'s checking bank record before [firm] is removed after
    /// liquidation on [turn], if that bank still has outstanding fiduciary
    /// credit. Also removes earlier stored records whose outstanding credit
    /// has reached zero.
    pub fn keep_liquidated_checking_bank(&mut self, firm: &crate::game::firm::Firm, turn: u64) {
        self.retained_closed_checking_banks.retain(|r| r.bank.has_outstanding_fiduciary());
        if let Some(record) = crate::game::econ_module::retain_liquidated_checking_bank(firm, turn) {
            self.retained_closed_checking_banks.push(record);
        }
    }

    /// # Get Countercyclical Buffer
    ///
    /// Returns the current countercyclical capital buffer added to fiduciary checking-bank minimums.
    pub fn get_countercyclical_buffer(&self) -> f64 {
        self.countercyclical_buffer.clamp(0.0, 0.05)
    }

    /// # Update Countercyclical Buffer
    ///
    /// Records today's [money_supply] and [trade_value] into 90-day windows and
    /// nudges `countercyclical_buffer` toward up to `cfg.countercyclical_buffer_max`
    /// when money supply grows faster than trade, changing by at most
    /// `cfg.countercyclical_buffer_step` per day.
    pub fn update_countercyclical_buffer(
        &mut self,
        money_supply: f64,
        trade_value: f64,
        cfg: &crate::game::config::FinanceConfig,
    ) {
        if !(money_supply.is_finite() && trade_value.is_finite()) {
            return;
        }
        self.money_supply_history.push_back(money_supply.max(0.0));
        self.trade_value_history.push_back(trade_value.max(0.0));
        while self.money_supply_history.len() > 90 {
            self.money_supply_history.pop_front();
        }
        while self.trade_value_history.len() > 90 {
            self.trade_value_history.pop_front();
        }
        let max_buf = cfg.countercyclical_buffer_max.clamp(0.0, 0.25);
        let step = cfg.countercyclical_buffer_step.clamp(0.0, 0.05);
        let target = if self.money_supply_history.len() >= 10 {
            let m0 = self.money_supply_history.front().copied().unwrap_or(0.0);
            let m1 = self.money_supply_history.back().copied().unwrap_or(0.0);
            let t0 = self.trade_value_history.front().copied().unwrap_or(0.0);
            let t1 = self.trade_value_history.back().copied().unwrap_or(0.0);
            let m_growth = if m0 > 1e-6 { (m1 - m0) / m0 } else { 0.0 };
            let t_growth = if t0 > 1e-6 { (t1 - t0) / t0 } else { 0.0 };
            let excess = (m_growth - t_growth).max(0.0);
            (excess * 0.25).clamp(0.0, max_buf)
        } else {
            0.0
        };
        let delta = (target - self.countercyclical_buffer).clamp(-step, step);
        self.countercyclical_buffer = (self.countercyclical_buffer + delta).clamp(0.0, max_buf);
    }

    pub fn get_tech_state(&self) -> &crate::game::techtree::TechState {
        &self.tech
    }

    /// # Record Event
    ///
    /// Records one action for both readers of the market's actions.
    ///
    /// `event` goes on [`Self::events`], the day's actions a reader such as
    /// the visualizer takes, and on [`Self::relation_events`], which the
    /// relations step applies once and empties.
    pub fn record_event(&self, event: SimEvent) {
        if let Ok(mut events) = self.events.lock() {
            events.push(event.clone());
        }
        if let Ok(mut pending) = self.relation_events.lock() {
            pending.push(event);
        }
    }

    /// # Take Relation Events
    ///
    /// Hands over every action relations has not applied yet and leaves
    /// [`Self::relation_events`] empty, so the next call returns only
    /// actions recorded after this one.
    ///
    /// Returns the actions in the order they were recorded.
    pub fn take_relation_events(&self) -> Vec<SimEvent> {
        self.relation_events
            .lock()
            .map(|mut pending| std::mem::take(&mut *pending))
            .unwrap_or_default()
    }

    /// # Start Event Day
    ///
    /// Drops the previous day's actions from [`Self::events`] when no
    /// reader took them, so the log holds at most one day's actions.
    ///
    /// [`Self::relation_events`] is left alone: actions recorded after the
    /// relations step wait there for the next step.
    pub fn start_event_day(&mut self) {
        if let Ok(mut events) = self.events.lock() {
            events.clear();
        }
    }

    /// # New
    ///
    /// Empty market with this id.
    ///
    /// `id` is the market id. Members, goods, abstract values, ownership, and
    /// the tender list start empty. Friction starts at 0 and time is worth
    /// 1. Returns that market.
    pub fn new(id: usize) -> Self {
        Self {
            id,
            day_seed: 0,
            day_rng: std::sync::Arc::new(std::sync::Mutex::new(rand::rngs::StdRng::from_seed([0; 32]))),
            pops: HashSet::default(),
            firms: HashSet::default(),
            goods: HashMap::default(),
            amv: HashMap::default(),
            time_price: 1.0,
            friction: 0.0,
            currencies: Vec::new(),
            pop_removals: Vec::new(),
            ownership: Vec::new(),
            ownership_graph: crate::game::ownership_graph::OwnershipGraph::default(),
            target_profiles: std::collections::BTreeMap::new(),
            subfirm_stats: crate::game::subfirm::SubfirmDayStats::default(),
            active_partnerships: std::collections::BTreeSet::new(),
            association_cofound_last_day: std::collections::BTreeMap::new(),
            mutual_stats: crate::game::coordination::MutualDayStats::default(),
            relations: crate::game::relations::RelationsStore::default(),
            player_banking: crate::game::player_banking::PlayerBanking::default(),
            special_offer_tilt: std::collections::BTreeMap::new(),
            highest_pop_id: 0,
            last_fiduciary_flows: crate::game::ledger::FiduciaryFlows::default(),
            countercyclical_buffer: 0.0,
            retained_closed_checking_banks: Vec::new(),
            money_supply_history: std::collections::VecDeque::new(),
            trade_value_history: std::collections::VecDeque::new(),
            events: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            relation_events: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            auction_records: crate::game::util::HashMap::default(),
            foundings: Vec::new(),
            tech: crate::game::techtree::TechState::default(),
            tech_spread: std::collections::BTreeMap::new(),
            tech_unlocks: Vec::new(),
            desire_techs: std::collections::BTreeSet::new(),
            reinvestments: Vec::new(),
            labor_splits: Vec::new(),
            craft_drops: Vec::new(),
            idle_owners: HashMap::default(),
            soft_days: HashMap::default(),
            deal_asks: HashMap::default(),
            deal_mean_coin: 0.0,
            deal_stats: crate::game::deal::DealStats::default(),
            sold: HashMap::default(),
            deal_pairs: HashMap::default(),
            external: None,
        }
    }

    /// # Issue Ownership
    ///
    /// Adds `fraction` of `subject` to pop `pop`.
    ///
    /// A pop already holding `subject` keeps one row, and `fraction` is
    /// added to that row. `pop` is not 0. `fraction` is above 0 and at most
    /// 1. The issued total for `subject` stays within 1.
    pub fn with_friction(mut self, friction: f64) -> Self {
        debug_assert!(friction >= 0.0, "friction must be >= 0.0");
        self.friction = friction;
        self
    }

    /// # Pop Removals
    ///
    /// Pops removed today, in the order they were recorded.
    pub fn pop_removals(&self) -> &[PopRemoval] {
        &self.pop_removals
    }

    /// # Currencies
    ///
    /// Tender good ids on this market, in list order.
    pub fn currencies(&self) -> &[usize] {
        &self.currencies
    }

    /// # Stored Amv
    ///
    /// The abstract market value of one unit of `good`, when one is stored.
    ///
    /// A stored value must be finite and above 0. Returns that value, or
    /// `None` when `good` has none.

    /// # Feature Holders
    ///
    /// The tech states that count for `actor` under the upward-flow rules.
    ///
    /// Always includes this market's tech, so once the market knows a tech
    /// everyone has its features. A firm also includes its own tech, so the
    /// discoverer has the feature immediately. A nation includes the tech of
    /// every firm it owns. An institution includes the tech of every firm it
    /// owns. Knowledge does not flow down. Returns the list.
    pub fn feature_holders<'a>(
        &'a self,
        actor: Actor,
        firms: &'a HashMap<usize, Firm>,
    ) -> Vec<&'a TechState> {
        let mut out = vec![&self.tech];
        match actor {
            Actor::Firm(id) => {
                if let Some(firm) = firms.get(&id) {
                    out.push(&firm.tech);
                }
            }
            Actor::Nation(id) => {
                for right in &self.ownership {
                    if let (OwnershipSubject::Firm(fid), Actor::Nation(nid)) = (right.subject, right.holder) {
                        if nid == id {
                            if let Some(firm) = firms.get(&fid) {
                                out.push(&firm.tech);
                            }
                        }
                    }
                }
            }
            Actor::Institution(id) => {
                for right in &self.ownership {
                    if let (OwnershipSubject::Firm(fid), Actor::Institution(iid)) = (right.subject, right.holder) {
                        if iid == id {
                            if let Some(firm) = firms.get(&fid) {
                                out.push(&firm.tech);
                            }
                        }
                    }
                }
            }
            Actor::Pop(_) => {}
        }
        out
    }

    /// # Pay Owners
    ///
    /// Pays each live firm's holders their daily owner wage, profit dividend
    /// and excess dividend. A firm with a Share Registry scales all three by
    /// the registry's clerical fulfillment; the unpaid remainder stays with
    /// the firm as cash. Unlisted firms pay in full. Returns the paid units.
    pub fn pay_owners(
        &self, factuals: &Factuals, pops: &mut [Pop], firms: &mut [Firm],
    ) -> HashMap<usize, f64> {
        let tender = self.payment_tender(factuals);
        let wage_days = factuals.config.firm.owner_wage_basic_days;
        let margin_days = factuals.config.firm.owner_wage_margin_days as usize;
        let profit_share = factuals.config.firm.owner_profit_share;
        let buffer_days = factuals.config.firm.dividend_buffer_days;
        let profit_multiple = factuals.config.firm.excess_profit_multiple;
        let floor_days = factuals.config.firm.reserve_floor_days;
        let cost_days = factuals.config.firm.dividend_cost_days as usize;
        let min_line = factuals.config.firm.found_target;
        let hold_days = factuals.config.firm.found_hold_days;
        let mut paid = HashMap::default();
        for pop in pops.iter_mut() {
            pop.records.owner_pay = 0.0;
        }
        // No firm's buffer holds more than its share of the coin on the
        // market, so the buffers together never ask for more coin than exists.
        let live = firms.iter().filter(|firm| !firm.is_dead() && !firm.is_foreign_trader()).count().max(1);
        let reserve_cap = factuals.config.firm.reserve_coin_share * coin_total(pops, firms, &tender) / live as f64;
        // Collect live share-unit holders (pops + live firms) for each firm,
        // falling back to market.ownership pop rows only when no share units exist.
        let bills: Vec<(usize, f64, Vec<(Actor, f64)>)> = firms
            .iter()
            .filter(|firm| !firm.is_foreign_trader())
            .map(|firm| {
                let profit = firm_profit(firm);
                let share_good = crate::game::share::share_id(firm.id);
                let mut raw: Vec<(Actor, f64)> = Vec::new();
                for pop in pops.iter() {
                    let held = pop.holding(share_good);
                    if held > 1e-9 {
                        raw.push((Actor::Pop(pop.id), held));
                    }
                }
                for other in firms.iter() {
                    if other.id != firm.id && !other.is_dead() && !other.is_foreign_trader() {
                        let held = other.holding(share_good);
                        if held > 1e-9 {
                            raw.push((Actor::Firm(other.id), held));
                        }
                    }
                }
                let holders: Vec<(Actor, f64)> = if !raw.is_empty() {
                    let total: f64 = raw.iter().map(|(_, n)| *n).sum();
                    raw.into_iter().map(|(a, n)| (a, n / total)).collect()
                } else {
                    let subject = OwnershipSubject::Firm(firm.id);
                    self.ownership
                        .iter()
                        .filter_map(|row| match row.holder {
                            Actor::Pop(pop) if row.subject == subject && pop != 0 && row.fraction > 0.0 => {
                                Some((Actor::Pop(pop), row.fraction))
                            }
                            _ => None,
                        })
                        .collect()
                };
                (firm.id, profit, holders)
            })
            .collect();
        let mut div_income_received: HashMap<usize, f64> = HashMap::default();
        for (firm_id, profit, holders) in bills {
            let Some(firm_at) = firms.iter().position(|firm| firm.id == firm_id) else {
                continue;
            };
            if firms[firm_at].is_dead() {
                firms[firm_at].budget = FirmBudget::default();
                continue;
            }
            if firms[firm_at].starting_capital.is_none() {
                firms[firm_at].starting_capital = Some(tender_value(&firms[firm_at], &tender));
                firms[firm_at].held_days = hold_days;
            }
            firms[firm_at].record_margin(margin_days);
            firms[firm_at].record_cost(cost_days);
            let cap = firms[firm_at].wage_cap(&factuals.config.firm);
            // The profit dividend waits for a positive recent margin.
            let profit = if firms[firm_at].average_margin().is_none_or(|margin| margin > 0.0) {
                profit
            } else {
                0.0
            };
            firms[firm_at].last_budget = firms[firm_at].budget;
            firms[firm_at].budget = FirmBudget::default();
            let firm_wage_days = firms[firm_at].owner_pay_multiple.map(|m| m.max(0.0)).unwrap_or(wage_days);
            let skip_wage_cap = firms[firm_at].owner_pay_multiple.is_some();
            let firm_profit_share = firms[firm_at].profit_payout_share.map(|s| s.clamp(0.0, 1.0)).unwrap_or(profit_share);
            let firm_buffer_days = firms[firm_at].reserve_days.map(|d| d.max(0.0)).unwrap_or(buffer_days);
            let firm_excess_override = firms[firm_at].excess_payout_share.map(|s| s.clamp(0.0, 1.0));
            let mut full_wage = 0.0;
            let mut owner_basic_needs = 0.0;
            let mut owner_wage_paid = 0.0;
            // An under-staffed share register slows every payout to holders.
            let payout_scale = firms[firm_at]
                .share_registry()
                .map_or(1.0, |reg| reg.payout_scale());
            let mut withheld = 0.0;
            for &(holder, share_frac) in &holders {
                match holder {
                    Actor::Pop(pop) => {
                        let Some(pop_at) = pops.iter().position(|pop_row| pop_row.id == pop) else {
                            continue;
                        };
                        // The wage is paid before any share of profit.
                        let basic_share = share_frac * pops[pop_at].day_savings(self);
                        owner_basic_needs += basic_share;
                        let mut wage_bill = firm_wage_days * basic_share;
                        full_wage += wage_bill;
                        if !skip_wage_cap {
                            if let Some(cap) = cap {
                                wage_bill = wage_bill.min(share_frac * cap);
                            }
                        }
                        let paid_wage_bill = crate::game::market::deals::scale_registry_bill(wage_bill, payout_scale, false, &mut withheld);
                        let wage = crate::game::market::deals::pay_owner_bill(
                            self,
                            pops,
                            firms,
                            firm_at,
                            Actor::Pop(pop),
                            &tender,
                            paid_wage_bill,
                            &mut paid,
                            true,
                        );
                        owner_wage_paid += wage;
                        firms[firm_at].budget.wage += wage;
                        pops[pop_at].records.owner_pay += wage;
                        if wage > 0.0 {
                            self.record_event(SimEvent::Dividend { firm: firms[firm_at].id, pop, amount: wage });
                        }
                        let dividend_bill = crate::game::market::deals::scale_registry_bill(share_frac * profit * firm_profit_share, payout_scale, true, &mut withheld);
                        let dividend = crate::game::market::deals::pay_owner_bill(
                            self,
                            pops,
                            firms,
                            firm_at,
                            Actor::Pop(pop),
                            &tender,
                            dividend_bill,
                            &mut paid,
                            true,
                        );
                        firms[firm_at].budget.dividend += dividend;
                        pops[pop_at].records.owner_pay += dividend;
                    }
                    Actor::Firm(owner_fid) => {
                        let Some(owner_at) = firms.iter().position(|f| f.id == owner_fid) else {
                            continue;
                        };
                        if owner_at == firm_at || !firms[owner_at].draw_subfirm_dividends {
                            continue;
                        }
                        let bill = crate::game::market::deals::scale_registry_bill(share_frac * profit * firm_profit_share, payout_scale, true, &mut withheld);
                        let dividend = crate::game::market::deals::pay_owner_bill(
                            self, pops, firms, firm_at, Actor::Firm(owner_fid), &tender, bill, &mut paid, false,
                        );
                        firms[firm_at].budget.dividend += dividend;
                        if dividend > 0.0 {
                            *div_income_received.entry(owner_fid).or_insert(0.0) += dividend;
                        }
                    }
                    _ => {}
                }
            }
            // Coin above the buffer goes out after the wage and profit dividend.
            // The buffer is days of the firm's own running cost, the higher of
            // its recent cost and its planned runs at its own paid prices with
            // the wage, plus the capital its runs still lack. The cost rises at
            // once and falls a tenth of the way, so a cut in iterations does
            // not empty the purse the same day.
            let planned = reserve_day_cost(&firms[firm_at], factuals, self, min_line) + full_wage;
            let day_cost = firms[firm_at].day_cost().unwrap_or(0.0).max(planned);
            let buffer_cost = lag_buffer(firms[firm_at].buffer_cost, day_cost);
            firms[firm_at].buffer_cost = buffer_cost;
            let capital = capital_gap_cost(&firms[firm_at], factuals, self, min_line);
            let purse = tender_value(&firms[firm_at], &tender);
            // Starting capital is released an even share a day over the hold.
            let held = if hold_days > 0 {
                let start = firms[firm_at].starting_capital.unwrap_or(0.0);
                start * firms[firm_at].held_days.min(hold_days) as f64 / hold_days as f64
            } else {
                0.0
            };
            // Any starting capital still held today.
            let holding = firms[firm_at].held_days > 0 && hold_days > 0;
            firms[firm_at].held_days = firms[firm_at].held_days.saturating_sub(1);
            // High owner pay above basic needs builds prestige for controlled firms (0..=100).
            if firms[firm_at].controlled && owner_basic_needs > 1e-9 {
                let excess_mult = (owner_wage_paid / owner_basic_needs - 1.0).max(0.0);
                let target = (100.0 * (1.0 - (-excess_mult / 2.0).exp())).clamp(0.0, 100.0);
                firms[firm_at].prestige = (firms[firm_at].prestige * 0.95 + target * 0.05).clamp(0.0, 100.0);
            }
            let realized = firms[firm_at].day_cost().unwrap_or(0.0);
            let reserve = buffer_reserve(firm_buffer_days * buffer_cost + capital, reserve_cap, floor_days * realized);
            firms[firm_at].reserve_target = reserve + held;
            // Coin an owner paid in for new lines stays for them, and so does
            // coin the firm set aside for its goal, see
            // [`crate::game::firm::Firm::fund_goal`].
            let kept = firms[firm_at].line_fund + firms[firm_at].plan.fund;
            let margin = firms[firm_at].average_margin();
            // Working capital the firm's economic modules need stays too.
            let econ_reserve = firms[firm_at].econ_reserve_need(self, factuals);
            let keep = held + reserve + kept + econ_reserve;
            // Cash withheld by the registry is not paid out again as excess
            // on the same day.
            let excess_purse = if withheld > 0.0 { (purse - withheld).max(0.0) } else { purse };
            let ratio = if keep > 1e-9 {
                excess_purse / keep
            } else if excess_purse > 1e-9 {
                f64::INFINITY
            } else {
                0.0
            };
            let firm_config = &factuals.config.firm;
            firms[firm_at].days_over =
                if ratio > firm_config.excess_over_ratio { firms[firm_at].days_over.saturating_add(1) } else { 0 };
            let mut share = excess_share(ratio, firms[firm_at].days_over, firm_config);
            // While its starting capital is held the firm pays no excess
            // share, or the part of it that `firm.found_hold_excess_share` lets.
            if holding {
                share *= firm_config.found_hold_excess_share.clamp(0.0, 1.0);
            }
            let smooth = firms[firm_at].average_dividend();
            let excess = match firm_excess_override {
                Some(s) => ((excess_purse - keep).max(0.0) * s).max(0.0),
                None => excess_payout(excess_purse, keep, margin, profit_multiple, share, smooth),
            };
            for &(holder, share_frac) in holders.iter().filter(|_| excess > 0.0) {
                match holder {
                    Actor::Pop(pop) => {
                        let Some(pop_at) = pops.iter().position(|pop_row| pop_row.id == pop) else {
                            continue;
                        };
                        let dividend = crate::game::market::deals::pay_owner_bill(
                            self,
                            pops,
                            firms,
                            firm_at,
                            Actor::Pop(pop),
                            &tender,
                            crate::game::market::deals::scale_registry_bill(share_frac * excess, payout_scale, true, &mut withheld),
                            &mut paid,
                            false,
                        );
                        firms[firm_at].budget.dividend += dividend;
                        pops[pop_at].records.owner_pay += dividend;
                    }
                    Actor::Firm(owner_fid) => {
                        let Some(owner_at) = firms.iter().position(|f| f.id == owner_fid) else {
                            continue;
                        };
                        if owner_at == firm_at || !firms[owner_at].draw_subfirm_dividends {
                            continue;
                        }
                        let bill = crate::game::market::deals::scale_registry_bill(share_frac * excess, payout_scale, true, &mut withheld);
                        let dividend = crate::game::market::deals::pay_owner_bill(
                            self, pops, firms, firm_at, Actor::Firm(owner_fid), &tender, bill, &mut paid, false,
                        );
                        firms[firm_at].budget.dividend += dividend;
                        if dividend > 0.0 {
                            *div_income_received.entry(owner_fid).or_insert(0.0) += dividend;
                        }
                    }
                    _ => {}
                }
            }
            let smooth_days = factuals.config.firm.dividend_smooth_days as usize;
            firms[firm_at].record_dividend(smooth_days);
        }
        for (owner_fid, amount) in div_income_received {
            if let Some(firm) = firms.iter_mut().find(|f| f.id == owner_fid) {
                firm.budget.dividend_income += amount;
            }
        }
        for pop in pops.iter_mut() {
            let hours = pop.time_grant(factuals).max(1.0);
            let today = pop.records.owner_pay / hours;
            let rate = pop.records.leisure_rate;
            pop.records.leisure_rate = if rate <= 0.0 { today } else { rate + (today - rate) / 5.0 };
        }
        paid
    }

    /// # Payment Tender
    ///
    /// This market's currencies, least durable first.
    ///
    /// `factuals` supplies durability. A missing good has durability 0.
    /// Equal durability keeps currency-list order. Returns each good and
    /// [`Self::price`].
    fn payment_tender(&self, factuals: &Factuals) -> Vec<(usize, f64)> {
        let mut tender: Vec<(usize, usize)> = self
            .currencies
            .iter()
            .copied()
            .enumerate()
            .map(|(index, good)| (good, index))
            .collect();
        tender.sort_by(|(left, left_at), (right, right_at)| {
            let durability = factuals
                .durability(*left)
                .partial_cmp(&factuals.durability(*right))
                .unwrap_or(std::cmp::Ordering::Equal);
            durability.then(left_at.cmp(right_at))
        });
        tender
            .into_iter()
            .map(|(good, _)| (good, self.price(good)))
            .collect()
    }

    /// # Market Day
    ///
    /// Runs this market's day.
    ///
    /// Pops review and clear yesterday's sales, run subsistence, and post
    /// sell offers at this market's prices, see [`Pop::split_priced_goods`],
    /// scaled by [`Pop::scale_offers`]. Currencies, time, and goods with a
    /// decay rate of 1 or more are never scaled, since a good gone by night
    /// is worth nothing held back. Owners are paid from firm stock, then firms clear yesterday's sales
    /// and post sell offers. That posted book is what consolidation records.
    /// Then firms and pops trade.
    /// Prices move in record keeping, after the rest of the day.
    ///
    /// `factuals` supplies the world. `pops` and `firms` are the members
    /// handed to this market. Firms shop in an order `rng` shuffles each
    /// day, through [`Firm::market_day`]. Pops then shop through
    /// [`buy_from_offers`], also in a shuffled order. `rng` picks the
    /// sellers too.
    /// Offers, bids, completed exchanges, and currency paid, owner pay
    /// included, are written after the shops.
    ///
    /// With `deal.enabled` on, each seller asks from its own differential
    /// once the offers are posted, see [`Self::post_asks`], every meeting
    /// is a bid against an ask, see [`crate::game::deal`], and after the
    /// shops each buyer and seller moves its differential, see
    /// [`Self::settle_deals`]. The pooled ledger is written as before.
    pub fn market_day(
        &mut self,
        factuals: &Factuals,
        pops: &mut [Pop],
        firms: &mut [Firm],
        rng: &mut dyn RngCore,
        banned: &crate::game::util::HashSet<usize>,
        mut nation: Option<&mut crate::game::nation::Nation>,
    ) -> crate::game::nation::BorrowOutcome {
        // Refresh ownership graph from live share units before the day's phases.
        self.ownership_graph = crate::game::ownership_graph::OwnershipGraph::build_from_slices(self, pops, firms);
        // Pop owners spend some of their morning time managing the firms they
        // own, before any of it is traded or worked, see
        // [`crate::game::econ_module::run_owner_management_labor`].
        crate::game::econ_module::run_owner_management_labor(self, factuals, pops, firms);
        // Yesterday's sales have already been planned. Review and clear them before the new day.
        for pop in pops.iter_mut() {
            pop.review_offers(&factuals.config.pop);
            pop.clear_sold();
        }
        // Each pop sorts its property into reserves and sell offers, then
        // scales back goods that have not been selling. Coin, time, and any
        // good that is gone by night are always offered whole.
        let mut exempt = self.currencies.clone();
        exempt.push(TIME);
        for (&id, good) in &factuals.goods {
            if good.decay_rate >= 1.0 && !exempt.contains(&id) {
                exempt.push(id);
            }
        }
        let mut offers = Vec::new();
        for pop in pops.iter_mut() {
            let mut pop_offers = pop.split_priced_goods(factuals, Some(self));
            pop.scale_offers(&mut pop_offers, &exempt);
            offers.extend(pop_offers);
        }
        // Owners are paid from opening stock, before the firm reserves or sells.
        let owner_paid = self.pay_owners(factuals, pops, firms);
        // Firms list what they will sell the same morning.
        for firm in firms.iter_mut() {
            firm.clear_sold();
            offers.extend(firm.post_sale_offers(factuals));
        }
        if let Some(coin) = self.principal() {
            for firm in firms.iter_mut() {
                let Some(bank) = firm.bank() else { continue };
                let cash = firm.holding(coin);
                let shield = bank.reserve_need(cash);
                if let Some(row) = firm.property.get_mut(&coin) {
                    row.reserve = row.reserve.max(shield).min(row.quantity.max(0.0));
                }
            }
        }
        // An auctioned good never reaches the open market, and neither does an
        // untradeable good, such as a skill: its holders keep it, and it has no
        // offer, row or hard share in the book.
        offers.retain(|offer| {
            !factuals.is_auctioned(offer.good)
                && !factuals.is_untradeable(offer.good)
                && !banned.contains(&offer.good)
        });
        // Off-market internal transfers (highly integrated) and first-dibs supply
        // (moderate ties) between parents and subsidiaries, before open shopping.
        let mut extra_ties: Vec<(usize, usize)> = self.active_partnerships.iter().copied().collect();
        extra_ties.extend(crate::game::mutual::group_first_dibs_ties(self, factuals, firms));
        let it = crate::game::internal_trade::run_off_market_supply_with_ties(self, factuals, firms, &mut offers, banned, &extra_ties);
        self.subfirm_stats.internal_transfers += it.internal_transfers;
        self.subfirm_stats.first_dibs_trades += it.first_dibs_trades;
        if let Some(coin) = self.principal() {
            let scale_k = factuals.config.relations.trade_relation_scale;
            for (buyer_id, seller_id, amt) in &it.pairs {
                let b_actor = Actor::Firm(*buyer_id);
                let s_actor = Actor::Firm(*seller_id);
                let b_scale = crate::game::relations::actor_scale_from_slices(b_actor, coin, self, pops, firms, *amt);
                let s_scale = crate::game::relations::actor_scale_from_slices(s_actor, coin, self, pops, firms, *amt);
                let db = crate::game::relations::relative_size(*amt, b_scale) * scale_k;
                let ds = crate::game::relations::relative_size(*amt, s_scale) * scale_k;
                self.relations.add_relation(b_actor, s_actor, db);
                self.relations.add_relation(s_actor, b_actor, ds);
            }
        }
        self.subfirm_stats.internal_trade_units += it.units_moved;
        self.subfirm_stats.internal_trade_coin += it.coin_moved;
        let mut nation_minted = crate::game::nation::BorrowOutcome::default();
        let mut early_sales: HashMap<(Actor, usize), (f64, f64)> = HashMap::default();
        // The day's book starts before the nation's early buys, so those
        // buys log their sought and unmet units like any other buyer.
        let mut book = ShopBook::default();
        // Units the nation took off the posted offers without re-listing
        // them (admin and military goods), added back to `offered` below.
        let mut nation_kept: HashMap<usize, f64> = HashMap::default();
        if let Some(nation) = nation.as_mut() {
            // Feature gate for this market day. Firms are a slice here, so
            // build the holders from the map the caller would use; for the
            // market-day path the nation uses the market tech plus any
            // owned firm tech we can see in the slice.
            let mut holders = vec![&self.tech];
            for firm in firms.iter() {
                if self.ownership.iter().any(|r| {
                    matches!(r.subject, OwnershipSubject::Firm(fid) if fid == firm.id)
                        && r.holder == Actor::Nation(nation.id)
                }) {
                    holders.push(&firm.tech);
                }
            }
            nation.foreign_borrow_open = factuals.tech_tree.is_feature_open(
                "gov:foreign_borrow",
                &holders,
            );
            // Drop offers the seller is not chartered to sell.
            offers.retain(|offer| {
                let categories = factuals
                    .goods
                    .get(&offer.good)
                    .map(|g| g.categories.as_slice())
                    .unwrap_or(&[]);
                nation.may_sell_with_ownership(offer.seller, offer.good, categories, Some(&self.ownership_graph))
            });
            // Asks for the day, so the nation's buys meet asks like other buyers.
            self.post_asks(factuals, pops, firms, &offers);
            nation_minted.add(nation.early_market_day_booked(self, factuals, &mut offers, pops, firms, &mut early_sales, Some(&mut book)));
            let households: f64 = pops.iter().map(|p| p.demographics.household.count).sum();
            let sold_units = |sales: &HashMap<(Actor, usize), (f64, f64)>| -> HashMap<usize, f64> {
                let mut by_good: HashMap<usize, f64> = HashMap::default();
                for (&(_, good), &(units, _)) in sales {
                    *by_good.entry(good).or_insert(0.0) += units;
                }
                by_good
            };
            let before_kept = sold_units(&early_sales);
            nation_minted.add(nation.buy_admin_goods_booked(self, factuals, &mut offers, pops, firms, households, &mut early_sales, Some(&mut book)));
            nation_minted.add(nation.buy_military_goods_booked(self, factuals, &mut offers, pops, firms, &mut early_sales, Some(&mut book)));
            for (good, units) in sold_units(&early_sales) {
                let kept = units - before_kept.get(&good).copied().unwrap_or(0.0);
                if kept > 0.0 {
                    *nation_kept.entry(good).or_insert(0.0) += kept;
                }
            }
        }
        // Economic modules post what they sell and buy what is cheap, before
        // trade across the border so its exports can meet their asks.
        crate::game::econ_module::run_market_phase(
            self,
            factuals,
            pops,
            firms,
            &mut offers,
            nation.as_deref(),
            banned,
            &mut early_sales,
            &mut book,
        );
        // Firms with managerial overhead buy and use their
        // managerial work, off the same offers.
        crate::game::econ_module::run_management_phase(
            self,
            factuals,
            pops,
            firms,
            &mut offers,
            banned,
            &mut early_sales,
            &mut book,
        );
        // Banking phase: withdrawals, deposits, loan repayments & defaults,
        // new loans, deposit interest, and rate adjustment — before border
        // trade and open-market shopping so borrowers have cash on hand.
        self.last_fiduciary_flows = crate::game::econ_module::run_bank_phase(self, factuals, pops, firms, nation.as_deref());
        // Trade across the border: merchants and foreign traders buy port
        // handling and goods off the posted offers and post their imports.
        if self.external.is_some() {
            crate::game::trade::run_trade_phase(
                self,
                factuals,
                pops,
                firms,
                &mut offers,
                nation.as_deref_mut(),
                banned,
                &mut early_sales,
                &mut book,
            );
        }
        // Only whole buy steps exist to the market: a fraction stays with its
        // holder.
        let mut raw_offered = posted_offers(&offers);
        for (&good, &units) in &nation_kept {
            *raw_offered.entry(good).or_insert(0.0) += units;
        }
        self.whole_offers(factuals, &mut offers);
        // Group price drift pressure (Associations, Guilds, Trusts) before asks are posted.
        let price_nudges = crate::game::coordination::run_group_price_coordination(self, factuals, firms);
        self.mutual_stats.price_nudges += price_nudges;
        // Each seller's ask for the day, from its own differential.
        self.post_asks(factuals, pops, firms, &offers);
        // Nation resale asks from PublicProvision pricing.
        if let Some(nation) = nation.as_mut() {
            let tick = factuals.config.market.price_tick;
            // Household-weighted average of one day's needs across pops (sorted by id).
            let days_needs = {
                let mut weighted = 0.0;
                let mut total_h = 0.0;
                for pop in pops.iter() {
                    let h = pop.demographics.household.count.max(0.0);
                    if h > 0.0 {
                        weighted += pop.day_savings(self) * h;
                        total_h += h;
                    }
                }
                if total_h > 0.0 {
                    weighted / total_h
                } else {
                    pops.first().map_or(1.0, |p| p.day_savings(self))
                }
            };
            for offer in &offers {
                if !matches!(offer.seller, crate::game::actor::Actor::Nation(_)) {
                    continue;
                }
                let pricing = nation.modules.iter().find_map(|m| {
                    m.public_provision().filter(|(g, _, _, _, _)| *g == offer.good).map(|(_, _, p, _, _)| p)
                });
                let Some(pricing) = pricing else { continue; };
                let market_price = self.price(offer.good);
                let ask = match pricing {
                    crate::game::module::PublicPricing::Free => 0.0,
                    crate::game::module::PublicPricing::Fixed(p) => p.resolve(days_needs).unwrap_or(market_price),
                    crate::game::module::PublicPricing::Margin(m) => market_price * (1.0 + m),
                    crate::game::module::PublicPricing::Competitive => market_price,
                };
                self.deal_asks.insert((offer.seller, offer.good), crate::game::deal::on_grid(ask, tick, false));
            }
        }
        // The book is the offers as posted. Later takes reduce what is left.
        let mut offered = posted_offers(&offers);
        // Goods the nation bought and kept were posted this morning too.
        for (&good, &units) in &nation_kept {
            *offered.entry(good).or_insert(0.0) += units;
        }
        // Each seller's need splits its offers into hard and soft.
        let hard = self.hard_offers(factuals, pops, firms, &offers);
        let mut soft_offered: HashMap<usize, f64> = HashMap::default();
        let mut posted: HashMap<(Actor, usize), f64> = HashMap::default();
        for (offer, hard) in offers.iter().zip(&hard) {
            *soft_offered.entry(offer.good).or_insert(0.0) += (offer.amount - hard).max(0.0);
            *posted.entry((offer.seller, offer.good)).or_insert(0.0) += offer.amount;
        }
        let mut pop_offered: HashMap<usize, f64> = HashMap::default();
        let mut firm_offered: HashMap<usize, f64> = HashMap::default();
        for offer in &offers {
            let side = if offer.seller.is_firm() { &mut firm_offered } else { &mut pop_offered };
            *side.entry(offer.good).or_insert(0.0) += offer.amount;
        }
        for (&(seller, good), &(units, _)) in &early_sales {
            if units > 0.0 && nation_kept.contains_key(&good) {
                let side = if seller.is_firm() { &mut firm_offered } else { &mut pop_offered };
                *side.entry(good).or_insert(0.0) += units;
            }
        }
        // Offers the nation bought from this morning were posted too, even
        // when it took the whole offer and `whole_offers` dropped it.
        for (&(seller, good), &(units, _)) in &early_sales {
            if units > 0.0 {
                *posted.entry((seller, good)).or_insert(0.0) += units;
            }
        }
        // Firms shop in an order drawn from the day's rng, so no id goes first every day.
        // Provision units the nation bought and re-listed are listed again
        // after the morning post, so the nation's own purchase of them
        // counts as a later listing, not as more of the morning offer.
        // Summed per good, so the nation's kept units are taken off the
        // good's total once, not decided by whether the nation kept any of it.
        let mut early_by_good: HashMap<usize, f64> = HashMap::default();
        for (&(_, good), &(units, _)) in &early_sales {
            if units > 0.0 {
                *early_by_good.entry(good).or_insert(0.0) += units;
            }
        }
        for (good, units) in early_by_good {
            let relisted = units - nation_kept.get(&good).copied().unwrap_or(0.0);
            if relisted > 0.0 {
                *book.raised.entry(good).or_insert(0.0) += relisted;
            }
        }
        // A good has buyable supply when some seller posted it. Every posted
        // offer holds a whole buy step. Price damping on a no-trade day reads
        // this.
        if factuals.config.deal.enabled {
            for (&(_, good), &amount) in &posted {
                if amount > 0.0 {
                    book.deal.buyable.insert(good);
                }
            }
        }
        for (good, units) in owner_paid {
            book.note_paid(good, units);
        }
        for ((seller, good), (units, value)) in early_sales {
            let entry = book.deal.sold.entry((seller, good)).or_insert((0.0, 0.0));
            entry.0 += units;
            entry.1 += value;
            if let Some(coin) = self.principal() {
                book.note_paid(coin, value);
            }
        }
        self.special_offer_tilt = crate::game::relations::compute_special_offer_tilts(firms, &factuals.config.relations);
        let mut firm_order: Vec<usize> = (0..firms.len()).collect();
        firm_order.shuffle(rng);
        // One index of the offers for every shop of the day, so each meeting
        // reads only its good's offers.
        let mut offer_index = crate::game::pop::OfferIndex::default();
        for index in firm_order {
            let (before, rest) = firms.split_at_mut(index);
            let (firm, after) = rest.split_first_mut().expect("firm index is in range");
            book.absorb(firm.market_day_with(
                self,
                factuals,
                &mut offers,
                &mut offer_index,
                pops,
                before,
                after,
                nation.as_deref_mut(),
                rng,
            ));
        }
        // Pops shop the offers. A buy takes another actor's goods.
        book.absorb(crate::game::pop::buy_from_offers_with(
            pops,
            firms,
            nation.as_deref_mut(),
            self,
            factuals,
            &mut offers,
            &mut offer_index,
            rng,
        ));
        if let Some(coin) = self.principal() {
            let mut rel = std::mem::take(&mut self.relations);
            crate::game::relations::apply_special_offer_goodwill(
                &mut rel,
                &factuals.config.relations,
                &book.special_offers,
                coin,
                self,
                pops,
                firms,
            );
            self.relations = rel;
        }
        // Each buyer and seller moves its differential on how the day went.
        self.settle_deals(factuals, pops, firms, &posted, &offers, &book.deal);
        // Economic modules settle the day on what their firms sold.
        crate::game::econ_module::settle_market_day(self, factuals, firms, &book.deal.sold);
        // Auctioned goods clear once at the end of the day.
        day::run_day_phase(self, factuals, pops, firms, rng);
        // Refresh ownership graph after share auctions clear.
        self.ownership_graph = crate::game::ownership_graph::OwnershipGraph::build_from_slices(self, pops, firms);
        // Keep auction volume across consolidate, which resets the row.
        // Only auctioned goods. A regular good still holds yesterday's
        // volume here, and saving that would overwrite today's trades.
        let auction_volume: crate::game::util::HashMap<usize, f64> = self.goods.iter()
            .filter(|(id, row)| row.volume > 0.0 && factuals.is_auctioned(**id))
            .map(|(&id, row)| (id, row.volume))
            .collect();
        // Write the offers, the bids, and the completed exchanges.
        let market_config = &factuals.config.market;
        self.consolidate(
            &offered, &pop_offered, &firm_offered, &book, market_config.unmet_window_days,
            (market_config.pressure_decay, market_config.chronic_pressure_per_firm),
        );
        for (good, vol) in auction_volume {
            self.goods.entry(good).or_default().volume = vol;
        }
        for (good, row) in self.goods.iter_mut() {
            row.soft_offered = soft_offered.get(good).copied().unwrap_or(0.0).min(row.offered);
            row.raw_offered = raw_offered.get(good).copied().unwrap_or(0.0).max(row.offered);
        }
        self.age_soft_offers(factuals, &posted, &offers);
        // Last, the day's trades recenter the core price and the differentials.
        self.recenter(factuals, pops, firms, &book.deal);
        nation_minted
    }

    /// # Recenter
    ///
    /// Moves the day's average trade premium into each good's core price, and
    /// every differential with it, so no effective price jumps.
    ///
    /// Does nothing with `deal.enabled` off or `deal.recenter_rate` at 0. For
    /// each good in `day` that traded at least one unit with a trade price,
    /// other than the principal currency, time and an auctioned good, and that
    /// has a stored value, the premium is
    /// `traded_value / (traded_units * price) - 1`, with `price` the core price
    /// the day traded at. Every trade of a good counts at its trade price, so
    /// the average is weighted by value. A good with no trade has no premium
    /// and is not recentered. The core price becomes
    /// `price * (1 + deal.recenter_rate * premium)`, put on the nearest
    /// multiple of `market.price_tick`, at least one tick and at least
    /// [`MIN_PRICE`]. Rounding to the nearest tick, not away from the old
    /// price as [`Self::move_prices`] does, keeps a sub-tick premium from
    /// moving the price a whole tick. With `shift` the share the price
    /// actually moved, every bid and ask differential of the good on every pop
    /// and firm becomes `(1 + d) / (1 + shift) - 1`, then is held within
    /// `deal.band`, see [`crate::game::deal::clamp_diff`]. An effective price
    /// `price * (1 + d)` therefore stays put, to the float, unless the hard band
    /// clamps the new differential. The wealth bonus is added to a pop's bid
    /// outside the differential and is not rescaled. The shift is written on the
    /// good's [`DealGood::recentered`], and the premium on
    /// [`DealGood::premium`].
    ///
    /// The order is today's trades first: [`Self::market_day`]
    /// calls this last, after the trades and [`Self::settle_deals`], and
    /// [`Self::move_prices`] runs later in the day on the recentered price. So
    /// the core sought-and-offered move starts from the price the trades
    /// centered, and `deal.recenter_rate` and `market.core_weight` split the
    /// day's price change between the two. Each good is recentered alone, and
    /// the premium of one does not feed another.
    fn recenter(&mut self, factuals: &Factuals, pops: &mut [Pop], firms: &mut [Firm], day: &DealDay) {
        let config = &factuals.config.deal;
        if !config.enabled || config.recenter_rate <= 0.0 {
            return;
        }
        let tick = factuals.config.market.price_tick;
        let mut goods: Vec<usize> = day.traded_value.keys().copied().collect();
        goods.sort_unstable();
        for good in goods {
            if self.principal() == Some(good) || good == TIME || factuals.is_auctioned(good) {
                continue;
            }
            let Some(price) = self.stored_amv(good) else {
                continue;
            };
            let value = day.traded_value.get(&good).copied().unwrap_or(0.0);
            let units = day.traded_units.get(&good).copied().unwrap_or(0.0);
            if !(price > 0.0 && value > 0.0 && units > 0.0) {
                continue;
            }
            let premium = value / (units * price) - 1.0;
            let target = price * (1.0 + config.recenter_rate * premium);
            let snapped = if tick > 0.0 { (target / tick).round().max(1.0) * tick } else { target };
            let next = snapped.max(MIN_PRICE);
            self.goods.entry(good).or_default().deal.premium = premium;
            if !next.is_finite() || (next - price).abs() <= price * 1e-12 {
                continue;
            }
            let factor = next / price;
            self.amv.insert(good, next);
            self.goods.entry(good).or_default().deal.recentered = factor - 1.0;
            let shift = |book: &mut deal::DealBook| {
                for diff in book.bid.get_mut(&good).into_iter().chain(book.ask.get_mut(&good)) {
                    *diff = deal::clamp_diff((1.0 + *diff) / factor - 1.0, config.band);
                }
            };
            for pop in pops.iter_mut() {
                shift(&mut pop.deal);
            }
            for firm in firms.iter_mut() {
                shift(&mut firm.deal);
            }
        }
    }

    /// # Whole Offers
    ///
    /// Cuts every offer in `offers` to the whole buy steps it holds.
    ///
    /// `factuals` supplies the goods. An offer is its amount cut down to a
    /// multiple of its good's buy step, see [`buy_step`], and an offer left
    /// with none is dropped. A fraction of a step is not a unit anyone can
    /// buy, so it does not exist to the market: it is not offered, not
    /// counted as supply, and gets no ask. It stays in its holder's stock.
    /// The market counts its supply from these offers alone.
    ///
    /// A good tagged [`crate::game::good::GoodTag::Untradeable`], such as a
    /// skill, is left as listed: nobody can buy it, so a fraction of it is
    /// no less a unit than a whole one, and it keeps its raw offer and its
    /// row in the book. [`Self::market_day`] drops an untradeable good's
    /// offers before this runs, so none reaches it there. An auctioned good
    /// is cut like any other.
    pub fn whole_offers(&self, factuals: &Factuals, offers: &mut Vec<SellOffer>) {
        for offer in offers.iter_mut() {
            if factuals.get_good(offer.good).is_some_and(|good| good.is_untradeable()) {
                continue;
            }
            offer.amount = grid_down(offer.amount, buy_step(self, factuals, offer.good));
        }
        offers.retain(|offer| offer.amount > 0.0);
    }

    /// # Post Asks
    ///
    /// Sets each seller's ask for the day in [`Self::deal_asks`].
    ///
    /// With `deal.enabled` off the asks are cleared and nothing else is
    /// done. Otherwise [`Self::deal_mean_coin`] is set to the mean coin of
    /// `pops` in the principal currency, and each offer in `offers` of a good
    /// that is not a currency or time asks
    /// [`crate::game::deal::ask_price`] from its seller's ask differential.
    /// A seller with no differential for the good draws one from minus
    /// `deal.ask_start_max` to 0, see [`crate::game::deal::start_draw`].
    /// `factuals` supplies the keys and `firms` the firm sellers. A seller
    /// in neither slice keeps the market price. A pop's ask for labor posts
    /// no lower than its floor, [`deal::DealBook::ask_floor`].
    pub fn post_asks(&mut self, factuals: &Factuals, pops: &mut [Pop], firms: &mut [Firm], offers: &[SellOffer]) {
        self.deal_asks.clear();
        let config = &factuals.config.deal;
        if !config.enabled {
            return;
        }
        let tick = factuals.config.market.price_tick;
        self.deal_mean_coin = match self.principal() {
            Some(principal) if !pops.is_empty() => {
                pops.iter().map(|pop| pop.holding(principal)).sum::<f64>() / pops.len() as f64
            }
            _ => 0.0,
        };
        let pop_at: HashMap<usize, usize> = pops.iter().enumerate().map(|(at, pop)| (pop.id, at)).collect();
        let firm_at: HashMap<usize, usize> = firms.iter().enumerate().map(|(at, firm)| (firm.id, at)).collect();
        for offer in offers {
            if offer.good == TIME || self.is_currency(factuals, offer.good) {
                continue;
            }
            let book = match offer.seller {
                Actor::Pop(id) => pop_at.get(&id).map(|&at| &mut pops[at].deal),
                Actor::Firm(id) => firm_at.get(&id).map(|&at| &mut firms[at].deal),
                _ => None,
            };
            let Some(book) = book else {
                continue;
            };
            let price = self.price(offer.good);
            let abs = *book.ask_abs.entry(offer.good).or_insert_with(|| {
                let diff = *book
                    .ask
                    .entry(offer.good)
                    .or_insert_with(|| -deal::start_draw(offer.seller, offer.good, false, config.ask_start_max));
                deal::ask_price(price, diff, tick)
            });
            let abs = abs.max(book.ask_floor.get(&offer.good).copied().unwrap_or(0.0));
            self.deal_asks.insert((offer.seller, offer.good), deal::on_grid(abs, tick, false));
        }
    }

    /// # Settle Deals
    ///
    /// Moves each seller's ask and each buyer's bid on how the day went,
    /// with the producer pressures on top.
    ///
    /// Does nothing with `deal.enabled` off. First each buyer's and seller's
    /// average deal price of the day in `day` folds into its recent paid and
    /// sale prices, see [`crate::game::deal::fold_price`]. A seller with an
    /// ask in [`Self::deal_asks`] that makes the good by a recipe has a
    /// break-even at those prices, see [`break_even`], and aims its ask at
    /// break-even times one plus its margin, see
    /// [`crate::game::deal::quote_margin`]. A day its recent sale price sits
    /// under break-even counts toward [`Firm::margin_cut`].
    ///
    /// A pop's ask for labor, the output of a labor process, never goes under
    /// `deal.labor_ask_floor` times its break-even, through every cut and the
    /// market pull. The floor is kept in [`deal::DealBook::ask_floor`] for
    /// [`Self::post_asks`].
    ///
    /// Each quote takes two terms a day, an outcome term and a producer
    /// term, as shares of the quote. They are summed and the sum is held
    /// within `deal.step_max` either way, see
    /// [`crate::game::deal::combine_steps`].
    ///
    /// A seller's fill is the share of its `posted` offer sold, read from
    /// what `offers` has left, and a sell-out, less than one buy step left
    /// after a sale, counts as full. It folds into a recent fill, see
    /// [`crate::game::deal::fold_share`], so a seller of whole lots reads
    /// how often it fills. Under `deal.fill_balance`, on a day it did not
    /// sell out, its ask falls by [`crate::game::deal::fill_push`], at most
    /// [`crate::game::deal::fail_step`] of the smallest gap a buyer's bid
    /// was under it, times [`crate::game::deal::ask_taper`] of its
    /// break-even. A fire sale, a firm that could not fund a run today, and a
    /// seller with no break-even take the whole cut, and so does a seller
    /// whose offer of the good has sold nothing for `deal.zero_sale_days` days
    /// in a row, see [`crate::game::deal::DealBook::unsold_days`], through the
    /// first day it sells again. Over the balance, on a
    /// day it sold and was not turned down, the ask rises by
    /// [`crate::game::deal::fill_pull`] to test how much more buyers pay,
    /// with no stop at its aim or the market price. A sell-out rises at
    /// least `deal.step`. The producer term raises an ask under
    /// break-even that sold some by the pressure step toward its aim, see
    /// [`crate::game::deal::pressure_step`], but never a fire sale, and not
    /// while the recent fill is under `deal.fill_balance`: a seller that is
    /// still mostly unsold does not raise its ask after a single sale.
    ///
    /// A buyer's fill is the share of the units its takes in `day` sought
    /// that it bought, folded the same way. A buyer whose take failed, when
    /// it could pay its bid, raises its bid by the fill push, at least
    /// `deal.step`, at most the same gap cap for a refusal or
    /// `deal.step_max` when it found no seller, times
    /// [`crate::game::deal::bid_taper`] under its ceiling. Any other buyer
    /// over the balance lowers its bid by the fill pull to test how much less
    /// sellers take, with no stop at the market price, and one that struck a
    /// meeting far under its bid lowers it `deal.overbid_step` more. A buyer
    /// that needs the good for a recipe has a soft ceiling, see
    /// [`input_ceiling`]. A firm with coin over its reserve and a recent fill
    /// under the balance raises by its [`Producer::reserve_boost`] times the
    /// raise, and its ceiling for the good lifts by the same factor. A firm
    /// chronically short of the good as an input, see
    /// [`Firm::chronic_inputs`], multiplies its raise by
    /// `firm.chronic_bid_boost`. The ceiling each firm ends with is kept in
    /// [`deal::DealBook::ceiling`]. The
    /// producer term lowers a bid over it by the pressure step toward it,
    /// whatever the day was, and otherwise lowers the bid of a producer that
    /// bought and did not raise by `deal.probe_step`.
    ///
    /// Last, every bid and ask in every book, whether or not it traded today,
    /// is pulled toward its market price by its distance, see
    /// [`crate::game::deal::market_pull`]. Auctioned goods and the principal
    /// currency are left alone.
    /// `factuals` supplies the keys, `pops` and `firms` the agents.
    fn settle_deals(
        &self, factuals: &Factuals, pops: &mut [Pop], firms: &mut [Firm], posted: &HashMap<(Actor, usize), f64>,
        offers: &[SellOffer], day: &DealDay,
    ) {
        let config = &factuals.config.deal;
        if !config.enabled {
            return;
        }
        let pop_at: HashMap<usize, usize> = pops.iter().enumerate().map(|(at, pop)| (pop.id, at)).collect();
        let firm_at: HashMap<usize, usize> = firms.iter().enumerate().map(|(at, firm)| (firm.id, at)).collect();
        // Each side's realized deal prices fold into its recent prices first,
        // so today's deals count toward break-even and the bid ceilings.
        for (prices, sold) in [(&day.paid, false), (&day.sold, true)] {
            for (&(actor, good), &(units, value)) in prices {
                let Some(book) = deal_book(pops, firms, &pop_at, &firm_at, actor) else {
                    continue;
                };
                let recent = if sold { &mut book.sale_price } else { &mut book.paid_price };
                if let Some(price) = deal::fold_price(recent.get(&good).copied(), value / units.max(1e-12), config.realized_rate) {
                    recent.insert(good, price);
                }
            }
        }
        // Each producer is read once, the first time it settles a quote.
        let mut producers: HashMap<Actor, Option<Producer>> = HashMap::default();
        // Goods a labor process makes. A pop's ask for one keeps its floor.
        let labor_goods: HashSet<usize> = factuals
            .processes
            .values()
            .filter(|process| process.is_labor())
            .flat_map(|process| process.outputs.iter().map(|output| output.good))
            .collect();
        let step_abs = |abs: f64, up: bool, amount: f64| -> f64 {
            let next = if up { abs * (1.0 + amount) } else { abs * (1.0 - amount) };
            next.max(1e-9)
        };
        // Bids a buyer short of a durable input may hold over the market,
        // with the fill and ceiling that allow it, see
        // [`deal::keeps_short_durable_bid`].
        let mut short_durable: HashMap<(Actor, usize), (f64, f64)> = HashMap::default();
        let mut left: HashMap<(Actor, usize), f64> = HashMap::default();
        for offer in offers {
            *left.entry((offer.seller, offer.good)).or_insert(0.0) += offer.amount.max(0.0);
        }
        for (&(seller, good), &amount) in posted {
            if amount <= 0.0 || !self.deal_asks.contains_key(&(seller, good)) {
                continue;
            }
            let remaining = left.get(&(seller, good)).copied().unwrap_or(0.0);
            let step = buy_step(self, factuals, good).max(1e-9);
            let producer = producers.entry(seller).or_insert_with(|| producer_of(pops, firms, &pop_at, &firm_at, seller, self, factuals));
            let Some(producer) = producer.as_ref() else {
                continue;
            };
            let Some(book) = deal_book(pops, firms, &pop_at, &firm_at, seller) else {
                continue;
            };
            // Sold out needs a sale and leaves no whole step. An offer that
            // sold nothing is unsold.
            let sold = amount - remaining > 1e-9;
            let sold_out = deal::sold_out(amount, remaining, step);
            // Days in a row the offer sold nothing, counting today when it sold
            // none. At `deal.zero_sale_days` the ask is cut as in a fire sale,
            // and the first day it sells again is still cut that way. A sale
            // then ends the run.
            let before = book.unsold_days.get(&good).copied().unwrap_or(0);
            let streak = if sold {
                book.unsold_days.remove(&good);
                before
            } else {
                let days = book.unsold_days.entry(good).or_insert(0);
                *days = days.saturating_add(1);
                *days
            };
            let stuck = config.zero_sale_days > 0 && streak >= config.zero_sale_days;
            let fire_sale = producer.fire_sale || stuck;
            let break_even = break_even(producer, good, book, self, factuals);
            // A recent sale price under break-even counts a day toward the
            // firm's line cut, see [`Firm::margin_cut`].
            match (break_even, book.sale_price.get(&good)) {
                (Some(cost), Some(&sale)) if sale < cost => {
                    *book.under_cost_days.entry(good).or_insert(0) += 1;
                }
                _ => {
                    book.under_cost_days.remove(&good);
                }
            }
            // The day's fill folds into the recent fill. Sold out counts as
            // full, since less than a whole lot was left.
            let today = if sold_out { 1.0 } else { (amount - remaining).max(0.0) / amount };
            let fill = deal::fold_share(book.ask_fill.get(&good).copied(), today, config.fill_rate);
            book.ask_fill.insert(good, fill);
            // A pop's labor never asks under its floor, a share of its time at
            // its time price, through any cut. A pop with no break-even has
            // no floor.
            let floor = match (seller, break_even) {
                (Actor::Pop(_), Some(cost)) if labor_goods.contains(&good) && config.labor_ask_floor > 0.0 => {
                    Some(config.labor_ask_floor * cost)
                }
                _ => None,
            };
            match floor {
                Some(floor) => book.ask_floor.insert(good, floor),
                None => book.ask_floor.remove(&good),
            };
            let Some(abs) = book.ask_abs.get_mut(&good) else {
                continue;
            };
            let aim = break_even.map(|cost| cost * (1.0 + deal::quote_margin(config.quote_margin, producer.aggression)));
            let refused = day.refused.contains(&(seller, good));
            let push = deal::fill_push(fill, config.fill_balance, config.step_max);
            // The outcome term: a short fill pushes the ask down, sized by the
            // fill and capped by the gap a buyer was under it, tapered near
            // break-even unless a fire sale. A fill over the balance raises
            // the ask to test the market, and a sell-out rises at least a step.
            let outcome = if !sold_out && push > 0.0 {
                let gap = day.seller_gaps.get(&(seller, good)).copied();
                let cap = if gap.is_some() { deal::fail_step(gap, config) } else { config.step_max };
                let taper = match break_even {
                    Some(cost) if !fire_sale => deal::ask_taper(*abs, cost, config.taper_span, config.taper_floor),
                    _ => 1.0,
                };
                -push.min(cap) * taper
            } else if sold && !refused {
                let pull = deal::fill_pull(fill, config.fill_balance, config.fill_pull_max);
                pull.max(if sold_out { config.step } else { 0.0 })
            } else {
                0.0
            };
            // The producer term: an ask under break-even that sold some climbs
            // toward the aim. A fire sale does not climb.
            let bounce = match (aim, break_even) {
                (Some(aim), Some(cost)) if sold && *abs < cost && !fire_sale && fill + 1e-12 >= config.fill_balance => {
                    deal::pressure_step(*abs, aim, config.producer_pull, config)
                }
                _ => 0.0,
            };
            let total = deal::combine_steps(outcome, bounce, config.step_max);
            if total != 0.0 {
                *abs = step_abs(*abs, total > 0.0, total.abs());
            }
            if let Some(floor) = floor {
                *abs = abs.max(floor);
            }
        }
        // A day with no offer of a good ends its zero-sale run.
        let offered_today: HashSet<(Actor, usize)> = posted.iter().filter(|(_, amount)| **amount > 0.0).map(|(&key, _)| key).collect();
        for pop in pops.iter_mut() {
            let id = Actor::Pop(pop.id);
            pop.deal.unsold_days.retain(|good, _| offered_today.contains(&(id, *good)));
        }
        for firm in firms.iter_mut() {
            let id = Actor::Firm(firm.id);
            firm.deal.unsold_days.retain(|good, _| offered_today.contains(&(id, *good)));
        }
        for (&(buyer, good), outcome) in &day.outcomes {
            let producer = producers.entry(buyer).or_insert_with(|| producer_of(pops, firms, &pop_at, &firm_at, buyer, self, factuals));
            let Some(producer) = producer.as_ref() else {
                continue;
            };
            let Some(book) = deal_book(pops, firms, &pop_at, &firm_at, buyer) else {
                continue;
            };
            let ceiling = input_ceiling(producer, good, book, self, factuals);
            // A chronic shortage of the input raises the bid faster.
            let chronic = if producer.chronic.contains(&good) { factuals.config.firm.chronic_bid_boost.max(1.0) } else { 1.0 };
            // A day the buyer sought units folds its fill into the recent fill.
            let fill = if outcome.wanted > 1e-12 {
                let fill = deal::fold_share(book.bid_fill.get(&good).copied(), outcome.got / outcome.wanted, config.fill_rate);
                book.bid_fill.insert(good, fill);
                fill
            } else {
                book.bid_fill.get(&good).copied().unwrap_or(if outcome.bought { 1.0 } else { 0.0 })
            };
            let Some(abs) = book.bid_abs.get_mut(&good) else {
                continue;
            };
            // A firm with coin over its reserve that is short of the good
            // raises harder, and its ceiling lifts by the same factor so the
            // producer term does not pull the raise straight back.
            let boost = if fill < config.fill_balance { producer.reserve_boost } else { 1.0 };
            let ceiling = ceiling.map(|ceiling| if ceiling > 0.0 { ceiling * boost } else { ceiling });
            match ceiling {
                Some(ceiling) => book.ceiling.insert(good, ceiling),
                None => book.ceiling.remove(&good),
            };
            // The outcome term: a failed take under the balance raises the bid
            // by the fill push, boosted, capped by the gap when it was refused,
            // tapered under the ceiling. A fill over the balance lowers the bid
            // to test the market. A far overbid lowers it more.
            let push = deal::fill_push(fill, config.fill_balance, config.step_max);
            let outcome_step = if outcome.raises() {
                let cap = if outcome.finds_no_seller() { config.step_max } else { deal::fail_step(outcome.gap, config) };
                let taper = ceiling.map_or(1.0, |ceiling| deal::bid_taper(*abs, ceiling, config.taper_span));
                (push.max(config.step) * boost * chronic).min(cap) * taper
            } else {
                let pull = deal::fill_pull(fill, config.fill_balance, config.fill_pull_max);
                -pull - if outcome.overbid { config.overbid_step } else { 0.0 }
            };
            // The producer term: an input bid over its ceiling steps down
            // toward it, whatever the day was. A producer that bought all it
            // wanted probes its input bid down.
            let producer_step = match ceiling {
                Some(ceiling) if *abs > ceiling => -deal::pressure_step(*abs, ceiling, config.producer_pull, config),
                Some(_) if outcome.bought && !outcome.raises() => -config.probe_step,
                _ => 0.0,
            };
            let total = deal::combine_steps(outcome_step, producer_step, config.step_max);
            if total != 0.0 {
                *abs = step_abs(*abs, total > 0.0, total.abs());
            }
            if let Some(ceiling) = ceiling {
                if fill < config.fill_balance && durable_input(producer, good, factuals) {
                    short_durable.insert((buyer, good), (fill, ceiling));
                }
            }
        }
        // Last, every bid and ask, traded today or not, is pulled toward its
        // market price by its distance, see [`deal::market_pull`]. A short
        // durable input's bid over the market and under its ceiling is spared.
        if config.quote_pull_strength > 0.0 {
            let pull = |actor: Actor, book: &mut deal::DealBook| {
                for (good, abs) in book.bid_abs.iter_mut() {
                    if factuals.is_auctioned(*good) || self.principal() == Some(*good) {
                        continue;
                    }
                    let price = self.price(*good);
                    if let Some(&(fill, ceiling)) = short_durable.get(&(actor, *good)) {
                        if deal::keeps_short_durable_bid(*abs, price, ceiling, fill, config.fill_balance) {
                            continue;
                        }
                    }
                    *abs = deal::market_pull(*abs, price, config.quote_pull_strength, config.quote_pull_scale).max(1e-9);
                }
                for (good, abs) in book.ask_abs.iter_mut() {
                    if factuals.is_auctioned(*good) || self.principal() == Some(*good) {
                        continue;
                    }
                    let floor = book.ask_floor.get(good).copied().unwrap_or(0.0);
                    *abs = deal::market_pull(*abs, self.price(*good), config.quote_pull_strength, config.quote_pull_scale)
                        .max(1e-9)
                        .max(floor);
                }
            };
            for pop in pops.iter_mut() {
                pull(Actor::Pop(pop.id), &mut pop.deal);
            }
            for firm in firms.iter_mut() {
                pull(Actor::Firm(firm.id), &mut firm.deal);
            }
        }
    }

    /// # Write Deal Day
    ///
    /// Writes `day`'s trade values, priced-out units, would-pay bids and
    /// stand-in bids onto each good's [`MarketGood::deal`], and its meeting
    /// counts onto [`Self::deal_stats`]. The rows were already cleared.
    fn write_deal_day(&mut self, day: &DealDay) {
        for (&good, &value) in &day.traded_value {
            self.goods.entry(good).or_default().deal.traded_value = value;
        }
        for (&good, &units) in &day.traded_units {
            self.goods.entry(good).or_default().deal.traded_units = units;
        }
        for &good in &day.buyable {
            self.goods.entry(good).or_default().deal.buyable = true;
        }
        for (&good, &(units, bids, count)) in &day.priced_out {
            if count > 0 {
                let row = &mut self.goods.entry(good).or_default().deal;
                row.priced_out = units;
                row.would_pay = Some(bids / count as f64);
            }
        }
        for (&good, &(bids, count)) in &day.stand_in {
            if count > 0 {
                self.goods.entry(good).or_default().deal.stand_in_bid = Some(bids / count as f64);
            }
        }
        self.sold = day.sold.clone();
        self.deal_pairs = day.pairs.clone();
        self.deal_stats = DealStats {
            tries: day.tries.clone(),
            misses: day.misses.clone(),
            priced_out: day.priced_out_takes,
            stand_in_goods: 0,
        };
    }

}

mod day;
mod deals;
#[allow(unused_imports)]
pub(crate) use deals::{stability, on_tick};
mod ownership;
mod prices;

#[cfg(test)]
mod tests;
use crate::game::pop::{ShopBook, buy_step, grid_down};
use deals::{
    capital_gap_cost,
    coin_total,
    deal_book,
    durable_input,
    lag_buffer,
    producer_of,
    reserve_day_cost,
    tender_value,
};
#[cfg(test)]
pub(crate) use deals::pay_owner_bill;
pub(crate) use deals::{
    Producer,
    SelectTerms,
    break_even,
    buffer_reserve,
    excess_payout,
    excess_share,
    firm_profit,
    input_ceiling,
    pressure_factor,
    selection_scores,
    selection_weight,
};
