#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

use rand::seq::SliceRandom;
use rand::RngCore;

use crate::game::actor::Actor;
use crate::game::firm::{buffer_days, Firm, FirmBudget};
use crate::game::good::TIME;
use crate::game::deal::{self, DealDay, DealGood, DealStats};
use crate::game::pop::{buy_from_offers, buy_step, grid_down, Pop, SellOffer, ShopBook};
use crate::game::process::InputType;
use crate::game::config::{
    CURRENCY_STEP, MIN_PRICE, MarketConfig,
};
use crate::game::factuals::Factuals;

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
/// pop split off to own it, `founder` the pop that paid for it, and `good`
/// the short good it makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmFounding {
    pub turn: u64,
    pub firm: usize,
    pub owner: usize,
    pub founder: usize,
    pub good: usize,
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
    ownership: Vec<OwnershipRight>,
    /// Actions this day, for the visualizer. Cleared by the reader.
    pub events: std::sync::Arc<std::sync::Mutex<Vec<SimEvent>>>,
    /// Firms founded here, oldest first.
    pub foundings: Vec<FirmFounding>,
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
}

/// A special good whose holders this market records.
///
/// `Firm` is the share of that firm. A holder is a pop. These rights are
/// not bought or sold here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OwnershipSubject {
    Firm(usize),
}

/// One pop's part of a special good.
#[derive(Debug, Clone, Copy, PartialEq)]
struct OwnershipRight {
    subject: OwnershipSubject,
    holder: Actor,
    /// Part of `subject`, above 0 and at most 1.
    fraction: f64,
}

/// Stored price and quantity for one good in a market.
#[derive(Debug, Clone)]
pub struct MarketGood {
    /// Percent share of the good that successfully sold on the market.
    pub salability: f64,
    /// Percent share of goods that were purchased on the market.
    pub availability: f64,

    // Market Records
    /// Units offered in trade today.
    pub offered: f64,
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
            pops: HashSet::new(),
            firms: HashSet::new(),
            goods: HashMap::new(),
            amv: HashMap::new(),
            time_price: 1.0,
            friction: 0.0,
            currencies: Vec::new(),
            pop_removals: Vec::new(),
            ownership: Vec::new(),
            events: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            foundings: Vec::new(),
            reinvestments: Vec::new(),
            labor_splits: Vec::new(),
            craft_drops: Vec::new(),
            idle_owners: HashMap::new(),
            soft_days: HashMap::new(),
            deal_asks: HashMap::new(),
            deal_mean_coin: 0.0,
            deal_stats: crate::game::deal::DealStats::default(),
        }
    }

    /// # Issue Ownership
    ///
    /// Adds `fraction` of `subject` to pop `pop`.
    ///
    /// A pop already holding `subject` keeps one row, and `fraction` is
    /// added to that row. `pop` is not 0. `fraction` is above 0 and at most
    /// 1. The issued total for `subject` stays within 1.
    pub fn issue_ownership(&mut self, subject: OwnershipSubject, pop: usize, fraction: f64) {
        debug_assert!(
            fraction.is_finite() && fraction > 0.0 && fraction <= 1.0,
            "fraction must be above 0 and at most 1, got {fraction}"
        );
        self.add_right(subject, pop, fraction);
    }

    /// # Transfer Ownership
    ///
    /// Moves `fraction` of `subject` from pop `from` to pop `to`.
    ///
    /// Both pops are not 0, and they are not the same pop. `from` holds at
    /// least `fraction`. A pop who already holds `subject` keeps one row.
    /// A remainder at or below `1e-9` drops that row. The move has no price.
    pub fn transfer_ownership(&mut self, subject: OwnershipSubject, from: usize, to: usize, fraction: f64) {
        debug_assert!(from != 0 && to != 0, "owner pop must not be 0");
        debug_assert!(from != to, "transfer needs two pops");
        debug_assert!(
            fraction.is_finite() && fraction > 0.0,
            "fraction must be above 0, got {fraction}"
        );
        let held = self.ownership_of(subject, Actor::Pop(from));
        debug_assert!(
            held + 1e-9 >= fraction,
            "pop {from} holds {held} and the transfer is {fraction}"
        );
        if let Some(row) = self
            .ownership
            .iter_mut()
            .find(|row| row.subject == subject && row.holder == Actor::Pop(from))
        {
            row.fraction -= fraction;
        }
        // A spent row is no longer a holder.
        self.ownership.retain(|row| {
            !(row.subject == subject && row.holder == Actor::Pop(from) && row.fraction <= 1e-9)
        });
        self.add_right(subject, to, fraction);
    }

    /// # Pass Ownership
    ///
    /// Moves every share pop `from` holds to pop `to`.
    ///
    /// Each subject moves in full through [`Self::transfer_ownership`].
    /// A pop with no shares moves nothing.
    pub fn pass_ownership(&mut self, from: usize, to: usize) {
        let held: Vec<(OwnershipSubject, f64)> = self
            .ownership
            .iter()
            .filter(|row| row.holder == Actor::Pop(from) && row.fraction > 0.0)
            .map(|row| (row.subject, row.fraction))
            .collect();
        for (subject, fraction) in held {
            self.transfer_ownership(subject, from, to, fraction);
        }
    }

    /// # Is Owned
    ///
    /// Whether at least one pop holds `subject`.
    ///
    /// No row for `subject` is unowned. Returns that answer.
    pub fn is_owned(&self, subject: OwnershipSubject) -> bool {
        self.ownership
            .iter()
            .any(|row| row.subject == subject && row.fraction > 0.0)
    }

    /// # Release Ownership
    ///
    /// Drops every share pop `pop` holds in the firms in `firms`.
    ///
    /// A share in any other subject stays. The firms' shares are no longer
    /// on issue. A pop with none of them changes nothing.
    pub fn release_ownership(&mut self, pop: usize, firms: &[usize]) {
        self.ownership.retain(|row| {
            let OwnershipSubject::Firm(id) = row.subject;
            !(row.holder == Actor::Pop(pop) && firms.contains(&id))
        });
    }

    /// # Holds Shares
    ///
    /// Whether pop `pop` owns part of any firm on this market.
    ///
    /// Returns true when it holds a fraction above 0 of some subject.
    pub fn holds_shares(&self, pop: usize) -> bool {
        self.ownership
            .iter()
            .any(|row| row.holder == Actor::Pop(pop) && row.fraction > 0.0)
    }

    /// # Firms Held By
    ///
    /// The firms pop `pop` owns part of on this market.
    ///
    /// Returns the ids of the firms it holds a fraction above 0 of, in
    /// ownership order.
    pub fn firms_held_by(&self, pop: usize) -> Vec<usize> {
        self.ownership
            .iter()
            .filter(|row| row.holder == Actor::Pop(pop) && row.fraction > 0.0)
            .map(|row| match row.subject {
                OwnershipSubject::Firm(id) => id,
            })
            .collect()
    }

    /// # Ownership Of
    ///
    /// The fraction of `subject` that `holder` owns.
    ///
    /// A holder with no row owns nothing. Returns that fraction.
    pub fn ownership_of(&self, subject: OwnershipSubject, holder: Actor) -> f64 {
        self.ownership
            .iter()
            .find(|row| row.subject == subject && row.holder == holder)
            .map(|row| row.fraction)
            .unwrap_or(0.0)
    }

    /// # Owners Of
    ///
    /// The pops holding a fraction of `subject`, largest share first.
    pub fn owners_of(&self, subject: OwnershipSubject) -> Vec<usize> {
        let mut holders: Vec<(usize, f64)> = self
            .ownership
            .iter()
            .filter_map(|row| match row.holder {
                Actor::Pop(pop) if row.subject == subject && row.fraction > 0.0 => Some((pop, row.fraction)),
                _ => None,
            })
            .collect();
        holders.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        holders.into_iter().map(|(pop, _)| pop).collect()
    }

    /// # Issued Ownership
    ///
    /// The fractions of `subject`, added up.
    ///
    /// No rows for `subject` is 0. Returns that total.
    pub fn issued_ownership(&self, subject: OwnershipSubject) -> f64 {
        self.ownership
            .iter()
            .filter(|row| row.subject == subject)
            .map(|row| row.fraction)
            .sum()
    }

    /// # Add Right
    ///
    /// Adds `fraction` of `subject` to pop `pop`.
    ///
    /// A pop already holding `subject` keeps one row. `pop` is not 0.
    /// The issued total for `subject` stays within 1.
    fn add_right(&mut self, subject: OwnershipSubject, pop: usize, fraction: f64) {
        debug_assert!(pop != 0, "owner pop must not be 0");
        let holder = Actor::Pop(pop);
        // One holder is one row for this good.
        if let Some(row) = self
            .ownership
            .iter_mut()
            .find(|row| row.subject == subject && row.holder == holder)
        {
            row.fraction += fraction;
        } else {
            self.ownership.push(OwnershipRight {
                subject,
                holder,
                fraction,
            });
        }
        debug_assert!(
            self.issued_ownership(subject) <= 1.0 + 1e-9,
            "issued ownership must stay within 1, got {}",
            self.issued_ownership(subject)
        );
    }

    /// # With Friction
    ///
    /// Sets the market friction factor. Must be `>= 0.0`.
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
    pub fn stored_amv(&self, good: usize) -> Option<f64> {
        let amv = self.amv.get(&good).copied()?;
        debug_assert!(amv.is_finite() && amv > 0.0, "amv must be > 0");
        Some(amv)
    }

    /// # Set Amv
    ///
    /// Stores `amv` as the abstract market value of one unit of `good`.
    ///
    /// `amv` must be finite and above 0.
    pub fn set_amv(&mut self, good: usize, amv: f64) {
        debug_assert!(amv.is_finite() && amv > 0.0, "amv must be > 0");
        self.amv.insert(good, amv);
    }

    /// # Priced Goods
    ///
    /// Goods with a stored abstract market value, lowest id first.
    ///
    /// Returns those ids.
    pub fn priced_goods(&self) -> Vec<usize> {
        let mut ids: Vec<usize> = self.amv.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// # Is Currency
    ///
    /// Whether `good` is a currency here.
    ///
    /// A currency is tagged money in `factuals` and is on this market's
    /// currency list. A money good the market does not take is traded like
    /// any other good. Returns that check.
    pub fn is_currency(&self, factuals: &Factuals, good: usize) -> bool {
        factuals.is_money(good) && self.currencies.contains(&good)
    }

    /// # Price
    ///
    /// The abstract market value of one unit of `good`.
    ///
    /// The principal currency costs 1. Time costs [`Self::time_price`]. A
    /// stored value is that value. Any other good costs one unit of time.
    /// Returns that value.
    pub fn price(&self, good: usize) -> f64 {
        if self.principal() == Some(good) {
            return 1.0;
        }
        if good == TIME {
            return self.time_price;
        }
        self.stored_amv(good).unwrap_or(self.time_price)
    }

    /// # Reference Price
    ///
    /// The value to budget a good's purchases at.
    ///
    /// The higher of [`Self::price`] and the good's
    /// [`MarketGood::recent_price`], so a price that is falling does not
    /// shrink a budget at once. The principal currency, time, and a good with
    /// no recent price read [`Self::price`]. Returns that value.
    pub fn reference_price(&self, good: usize) -> f64 {
        let price = self.price(good);
        if self.principal() == Some(good) || good == TIME {
            return price;
        }
        self.goods.get(&good).map_or(price, |row| price.max(row.recent_price))
    }

    /// # Principal
    ///
    /// The currency every price on this market is counted in.
    ///
    /// The first tender good is the principal. Its value is fixed at 1.
    /// Returns that good, or `None` when the market has no tender.
    pub fn principal(&self) -> Option<usize> {
        self.currencies.first().copied()
    }

    /// # Anchor Prices
    ///
    /// Counts this market's prices in its principal currency, once.
    ///
    /// `factuals` supplies the processes. A market with no principal, or
    /// whose principal already has a stored value, is left as it is. The
    /// principal's cost in time is [`time_cost`], and its value in time is
    /// [`opening_price`] of that cost. [`Self::time_price`] becomes 1 over
    /// that value, and every stored value is multiplied by it. A principal
    /// that no process makes leaves time at 1. The principal's stored value
    /// becomes 1.
    pub fn anchor_prices(&mut self, factuals: &Factuals) {
        let Some(principal) = self.principal() else {
            return;
        };
        if self.stored_amv(principal).is_some() {
            return;
        }
        let mut visiting = Vec::new();
        let worth = opening_price(
            time_cost(self, factuals, principal, &mut visiting),
            1.0,
            factuals.config.market.cost_margin,
        );
        debug_assert!(worth.is_finite() && worth > 0.0);
        self.time_price = 1.0 / worth;
        for amv in self.amv.values_mut() {
            *amv = (*amv * self.time_price).max(MIN_PRICE);
        }
        self.amv.insert(principal, 1.0);
    }

    /// # Pay Owners
    ///
    /// Pays each pop who holds a firm share on this market.
    ///
    /// `factuals` orders tender by durability and supplies
    /// [`crate::game::config::FirmConfig`]. `pops` receive the payment.
    /// `firms` pay it. A holder's wage is that fraction of
    /// `owner_wage_basic_days` times the holder's basic day,
    /// [`Pop::day_savings`]. That day covers every household in the holder,
    /// so the wage grows with them. Before its budget is cleared, each
    /// living firm records the day's margin with [`Firm::record_margin`],
    /// keeping `owner_wage_margin_days` days, and a holder's wage is at most
    /// that fraction of [`Firm::wage_cap`]. A holder's dividend is that fraction of
    /// `owner_profit_share` times the firm's profit. Profit is the budget
    /// the firm closed yesterday: sold value less input cost, rot,
    /// depreciation and the owner wage, and not below 0. A firm that did not profit, or whose
    /// [`Firm::average_margin`] is 0 or below, pays no profit dividend.
    /// The wage is paid first. The firm also records the day's input cost
    /// and wage with [`Firm::record_cost`], keeping `dividend_cost_days`
    /// days. After the wage and that dividend, the firm values its tender at
    /// [`Self::price`] and keeps back `dividend_buffer_days` of its running
    /// cost a day. That cost is the larger of [`Firm::day_cost`] and its
    /// planned runs, [`Firm::planned_input_cost`] with the first line at
    /// least `found_target`, plus the holders' wages before the cap, so
    /// a new or idle firm keeps what it needs to run. It keeps back at
    /// least [`Firm::input_reserve`] too, `dividend_buffer_days` days of the
    /// inputs its runs spend, priced at [`Self::reference_price`] with its
    /// stock counted, plus the wages, so a price that falls does not
    /// shrink what it holds for inputs at once. A firm without
    /// [`Firm::starting_capital`] first sets it to its tender, valued the
    /// same way, and [`Firm::held_days`] to `found_hold_days`. It also
    /// keeps back that capital times [`Firm::held_days`] over
    /// `found_hold_days`, and the day counts down by one, so the capital is
    /// released evenly over the hold. Its [`Firm::line_fund`] is kept back
    /// too. It pays
    /// `dividend_excess_share` of the rest as a further dividend, each
    /// holder its fraction, whatever its margin. Tender is spent least durable first, in
    /// [`CURRENCY_STEP`] units, and only up to the units on hand. Each
    /// firm's budget is cleared, then the wage and dividend that left are
    /// stored on it.
    /// A holder who is not in `pops` is skipped.
    /// A dead firm pays nothing. Each pop's
    /// [`crate::game::pop::PopRecords::owner_pay`] is set to the value it
    /// received. Returns the currency units paid, by good.
    pub fn pay_owners(
        &self, factuals: &Factuals, pops: &mut [Pop], firms: &mut [Firm],
    ) -> HashMap<usize, f64> {
        let tender = self.payment_tender(factuals);
        let wage_days = factuals.config.firm.owner_wage_basic_days;
        let margin_days = factuals.config.firm.owner_wage_margin_days as usize;
        let profit_share = factuals.config.firm.owner_profit_share;
        let buffer_days = factuals.config.firm.dividend_buffer_days;
        let excess_share = factuals.config.firm.dividend_excess_share;
        let cost_days = factuals.config.firm.dividend_cost_days as usize;
        let min_line = factuals.config.firm.found_target;
        let hold_days = factuals.config.firm.found_hold_days;
        let mut paid = HashMap::new();
        for pop in pops.iter_mut() {
            pop.records.owner_pay = 0.0;
        }
        let bills: Vec<(usize, f64, Vec<(usize, f64)>)> = firms
            .iter()
            .map(|firm| {
                let subject = OwnershipSubject::Firm(firm.id);
                let profit = firm_profit(firm);
                let holders = self
                    .ownership
                    .iter()
                    .filter_map(|row| match row.holder {
                        Actor::Pop(pop) if row.subject == subject && pop != 0 && row.fraction > 0.0 => {
                            Some((pop, row.fraction))
                        }
                        _ => None,
                    })
                    .collect();
                (firm.id, profit, holders)
            })
            .collect();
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
            let cap = firms[firm_at].wage_cap();
            // The profit dividend waits for a positive recent margin.
            let profit = if firms[firm_at].average_margin().is_none_or(|margin| margin > 0.0) {
                profit
            } else {
                0.0
            };
            firms[firm_at].budget = FirmBudget::default();
            let mut full_wage = 0.0;
            for &(pop, fraction) in &holders {
                let Some(pop_at) = pops.iter().position(|pop_row| pop_row.id == pop) else {
                    continue;
                };
                // The wage is paid before any share of profit.
                let mut wage_bill = fraction * wage_days * pops[pop_at].day_savings(self);
                full_wage += wage_bill;
                if let Some(cap) = cap {
                    wage_bill = wage_bill.min(fraction * cap);
                }
                let wage = pay_tender(
                    &mut firms[firm_at],
                    &mut pops[pop_at],
                    &tender,
                    wage_bill,
                    &mut paid,
                );
                firms[firm_at].budget.wage += wage;
                pops[pop_at].records.owner_pay += wage;
                if wage > 0.0 {
                    self.events.lock().unwrap().push(SimEvent::Dividend { firm: firms[firm_at].id, pop, amount: wage });
                }
                let dividend = pay_tender(
                    &mut firms[firm_at],
                    &mut pops[pop_at],
                    &tender,
                    fraction * profit * profit_share,
                    &mut paid,
                );
                firms[firm_at].budget.dividend += dividend;
                pops[pop_at].records.owner_pay += dividend;
            }
            // Coin above the buffer goes out after the wage and profit dividend.
            // The buffer cost rises at once and falls a tenth of the way, so a cut in
            // iterations does not empty the purse the same day.
            let planned = firms[firm_at].planned_input_cost(factuals, self, min_line) + full_wage;
            let day_cost = firms[firm_at].day_cost().unwrap_or(0.0).max(planned);
            let buffer_cost = lag_buffer(firms[firm_at].buffer_cost, day_cost);
            firms[firm_at].buffer_cost = buffer_cost;
            // The same days are also held in inputs: the coin to buy what the
            // firm's runs spend and it does not hold, at the higher of today's
            // price and its recent price, plus the wage.
            let input_reserve = firms[firm_at].input_reserve(factuals, self, min_line, buffer_days) + buffer_days * full_wage;
            let purse = tender_value(&firms[firm_at], &tender);
            // Starting capital is released an even share a day over the hold.
            let held = if hold_days > 0 {
                let start = firms[firm_at].starting_capital.unwrap_or(0.0);
                start * firms[firm_at].held_days.min(hold_days) as f64 / hold_days as f64
            } else {
                0.0
            };
            firms[firm_at].held_days = firms[firm_at].held_days.saturating_sub(1);
            let reserve = (buffer_days * buffer_cost).max(input_reserve);
            firms[firm_at].reserve_target = reserve + held;
            // Coin an owner paid in for new lines stays for them.
            let excess = (purse - held - reserve - firms[firm_at].line_fund).max(0.0) * excess_share;
            if excess <= 0.0 {
                continue;
            }
            for &(pop, fraction) in &holders {
                let Some(pop_at) = pops.iter().position(|pop_row| pop_row.id == pop) else {
                    continue;
                };
                let dividend = pay_tender(
                    &mut firms[firm_at],
                    &mut pops[pop_at],
                    &tender,
                    fraction * excess,
                    &mut paid,
                );
                firms[firm_at].budget.dividend += dividend;
                pops[pop_at].records.owner_pay += dividend;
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
    ) {
        // Yesterday's sales have already been planned. Review and clear them before the new day.
        for pop in pops.iter_mut() {
            pop.review_offers(&factuals.config.pop);
            pop.clear_sold();
            pop.run_subsistence(factuals);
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
        // An auctioned good never reaches the open market.
        offers.retain(|offer| !factuals.is_auctioned(offer.good));
        // Each seller's ask for the day, from its own differential.
        self.post_asks(factuals, pops, firms, &offers);
        // The book is the offers as posted. Later takes reduce what is left.
        let offered = posted_offers(&offers);
        // Each seller's need splits its offers into hard and soft.
        let hard = self.hard_offers(factuals, pops, firms, &offers);
        let mut soft_offered: HashMap<usize, f64> = HashMap::new();
        let mut posted: HashMap<(Actor, usize), f64> = HashMap::new();
        for (offer, hard) in offers.iter().zip(&hard) {
            *soft_offered.entry(offer.good).or_insert(0.0) += (offer.amount - hard).max(0.0);
            *posted.entry((offer.seller, offer.good)).or_insert(0.0) += offer.amount;
        }
        let mut pop_offered: HashMap<usize, f64> = HashMap::new();
        let mut firm_offered: HashMap<usize, f64> = HashMap::new();
        for offer in &offers {
            let side = if offer.seller.is_firm() { &mut firm_offered } else { &mut pop_offered };
            *side.entry(offer.good).or_insert(0.0) += offer.amount;
        }
        // Firms shop in an order drawn from the day's rng, so no id goes first every day.
        let mut book = ShopBook::default();
        // A good has buyable supply when some seller posted at least one buy
        // step of it. Price damping on a no-trade day reads this.
        if factuals.config.deal.enabled {
            for (&(_, good), &amount) in &posted {
                let step = buy_step(self, factuals, good).max(1e-9);
                if grid_down(amount, step) + 1e-12 >= step {
                    book.deal.buyable.insert(good);
                }
            }
        }
        for (good, units) in owner_paid {
            book.note_paid(good, units);
        }
        let mut firm_order: Vec<usize> = (0..firms.len()).collect();
        firm_order.shuffle(rng);
        for index in firm_order {
            let (before, rest) = firms.split_at_mut(index);
            let (firm, after) = rest.split_first_mut().expect("firm index is in range");
            book.absorb(firm.market_day(self, factuals, &mut offers, pops, before, after, rng));
        }
        // Pops shop the offers. A buy takes another actor's goods.
        book.absorb(buy_from_offers(pops, firms, self, factuals, &mut offers, rng));
        // Each buyer and seller moves its differential on how the day went.
        book.deal.margin = self.settle_deals(factuals, pops, firms, &posted, &offers, &book.deal);
        // Write the offers, the bids, and the completed exchanges.
        self.consolidate(&offered, &pop_offered, &firm_offered, &book, factuals.config.market.unmet_window_days);
        for (good, row) in self.goods.iter_mut() {
            row.soft_offered = soft_offered.get(good).copied().unwrap_or(0.0).min(row.offered);
        }
        self.age_soft_offers(factuals, &posted, &offers);
        // Last, the day's trades recenter the core price and the differentials.
        self.recenter(factuals, pops, firms, &book.deal);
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
    /// in neither slice keeps the market price.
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
            let diff = *book
                .ask
                .entry(offer.good)
                .or_insert_with(|| -deal::start_draw(offer.seller, offer.good, false, config.ask_start_max));
            self.deal_asks.insert((offer.seller, offer.good), deal::ask_price(self.price(offer.good), diff, tick));
        }
    }

    /// # Settle Deals
    ///
    /// Moves each seller's ask differential and each buyer's bid
    /// differential on how the day went.
    ///
    /// Does nothing with `deal.enabled` off. A seller with an ask in
    /// [`Self::deal_asks`] whose `posted` offer is left with less than one
    /// buy step in `offers` after selling some of it sold out, and raises
    /// its ask `deal.step_max`, the most a failed meeting moves, the mirror of
    /// the fall of a turned-down ask. Any other
    /// seller has unsold surplus. When the unit cost of its own recipe for
    /// the good, see [`seller_unit_cost`], is over the market price, the
    /// ask rises one step while it is under that cost and holds once it
    /// reaches it. That resists the price but is no floor, since a meeting
    /// still clears under it. Otherwise the ask falls one step when the
    /// surplus is the ask's doing: a buyer in `day` turned it down, or it
    /// sold none while the good traded. A seller that sold part of its
    /// offer and was never turned down, or whose good found no buyer at
    /// all, holds its ask. A turned-down ask falls by [`crate::game::deal::fail_step`]
    /// of the smallest gap a buyer's bid was under it: the gap and a step, at
    /// most `deal.step_max`. Each buyer in `day`'s outcomes whose take failed
    /// raises its bid, when it could pay its bid: by the same step for a
    /// refusal, by `deal.step_max` when it found no seller, see
    /// [`crate::game::deal::raise_step`]. A buyer that did not raise and
    /// struck a meeting far under its bid lowers its bid by the gap, at most
    /// `deal.step_max`, see [`crate::game::deal::cut_step`]. A filled buyer
    /// that did not strike one takes nothing off its bid.
    ///
    /// A firm's raise for an input of a line with room in its margin is lifted
    /// and capped, see [`crate::game::deal::line_margin`] and
    /// [`firm_line_margin`]. Returns how often that was used.
    /// Last, every differential in the
    /// books falls `deal.reversion_rate` of the way to 0 and is held within
    /// `deal.band`, see [`crate::game::deal::revert`]. By default that is
    /// off: nothing falls back and the band stays soft.
    /// `factuals` supplies the keys, `pops` and `firms` the agents.
    fn settle_deals(
        &self, factuals: &Factuals, pops: &mut [Pop], firms: &mut [Firm], posted: &HashMap<(Actor, usize), f64>,
        offers: &[SellOffer], day: &DealDay,
    ) -> deal::MarginStats {
        let config = &factuals.config.deal;
        let mut stats = deal::MarginStats::default();
        if !config.enabled {
            return stats;
        }
        let pop_at: HashMap<usize, usize> = pops.iter().enumerate().map(|(at, pop)| (pop.id, at)).collect();
        let firm_at: HashMap<usize, usize> = firms.iter().enumerate().map(|(at, firm)| (firm.id, at)).collect();
        let mut left: HashMap<(Actor, usize), f64> = HashMap::new();
        for offer in offers {
            *left.entry((offer.seller, offer.good)).or_insert(0.0) += offer.amount.max(0.0);
        }
        for (&(seller, good), &amount) in posted {
            if amount <= 0.0 || !self.deal_asks.contains_key(&(seller, good)) {
                continue;
            }
            let remaining = left.get(&(seller, good)).copied().unwrap_or(0.0);
            let step = buy_step(self, factuals, good).max(1e-9);
            let price = self.price(good);
            let (book, processes): (&mut deal::DealBook, Vec<usize>) = match seller {
                Actor::Pop(id) => match pop_at.get(&id) {
                    Some(&at) => {
                        let processes = pops[at].job.lines.iter().map(|line| line.process).collect();
                        (&mut pops[at].deal, processes)
                    }
                    None => continue,
                },
                Actor::Firm(id) => match firm_at.get(&id) {
                    Some(&at) => {
                        let processes = firms[at].production_line.iter().map(|line| line.process).collect();
                        (&mut firms[at].deal, processes)
                    }
                    None => continue,
                },
                _ => continue,
            };
            // Sold out needs a sale, and leaves under one step: a crumb no
            // buyer can take. An offer posted under one step that sold
            // nothing is unsold.
            let sold = amount - remaining > 1e-9;
            let sold_out = deal::sold_out(amount, remaining, step);
            let ask = self.deal_asks[&(seller, good)];
            let Some(diff) = book.ask.get_mut(&good) else {
                continue;
            };
            if sold_out {
                // The rise mirrors the fall of a turned-down ask: the most a
                // failed meeting moves, `deal.step_max`, not one `deal.step`.
                *diff = deal::step_by(*diff, true, config.step_max, config);
                continue;
            }
            // Unsold. A recipe cost over the market price resists the fall:
            // the ask rises while it is under that cost and holds once it is
            // there. That is no floor, since a meeting can still clear under
            // the cost at the midpoint.
            match seller_unit_cost(&processes, good, self, factuals) {
                Some(cost) if cost > price && ask < cost => *diff = deal::step_diff(*diff, true, config),
                Some(cost) if cost > price => {}
                _ => {
                    // The surplus is the ask's fault only when a buyer turned
                    // it down, or when others sold the good and it sold none.
                    let lost = day.refused.contains(&(seller, good))
                        || (!sold && day.traded_value.get(&good).is_some_and(|value| *value > 0.0));
                    if lost {
                        // A small gap to a buyer that turned it down closes by
                        // half, at least a step.
                        let gap = day.seller_gaps.get(&(seller, good)).copied();
                        *diff = deal::step_by(*diff, false, deal::fail_step(gap, config), config);
                    }
                }
            }
        }
        for (&(buyer, good), outcome) in &day.outcomes {
            let margin = match buyer {
                Actor::Firm(id) if outcome.raises() => {
                    firm_at.get(&id).and_then(|&at| firm_line_margin(&firms[at], good, self, factuals))
                }
                _ => None,
            };
            let book = match buyer {
                Actor::Pop(id) => pop_at.get(&id).map(|&at| &mut pops[at].deal),
                Actor::Firm(id) => firm_at.get(&id).map(|&at| &mut firms[at].deal),
                _ => None,
            };
            let Some(diff) = book.and_then(|book| book.bid.get_mut(&good)) else {
                continue;
            };
            if outcome.raises() {
                let plain = deal::raise_step(outcome, config);
                if matches!(buyer, Actor::Firm(_)) {
                    stats.firm_raises += 1;
                }
                let step = margin.map_or(plain, |line| deal::margin_raise_step(outcome, &line, config));
                let mut next = deal::step_by(*diff, true, step, config);
                if let Some(line) = margin {
                    stats.margined += 1;
                    if step > plain + 1e-12 {
                        stats.boosted += 1;
                    }
                    // A bid already past the cap holds and is not pushed down.
                    let top = line.cap.max(*diff);
                    if next > top {
                        stats.capped += 1;
                        next = top;
                    }
                }
                *diff = next;
            } else if let Some(gap) = outcome.overbid {
                *diff = deal::step_by(*diff, false, deal::cut_step(gap, config), config);
            }
        }
        // Every differential falls back toward 0 by the reversion rate, and
        // none is left past the band. At 0, the default, nothing falls back
        // and the band stays soft.
        if config.reversion_rate > 0.0 {
            let revert = |book: &mut deal::DealBook| {
                for diff in book.bid.values_mut().chain(book.ask.values_mut()) {
                    *diff = deal::revert(*diff, config.reversion_rate, config.band);
                }
            };
            for pop in pops.iter_mut() {
                revert(&mut pop.deal);
            }
            for firm in firms.iter_mut() {
                revert(&mut firm.deal);
            }
        }
        stats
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
        self.deal_stats = DealStats {
            tries: day.tries.clone(),
            misses: day.misses.clone(),
            priced_out: day.priced_out_takes,
            stand_in_goods: 0,
            margin: day.margin,
        };
    }

    /// # Hard Offers
    ///
    /// The units of each offer in `offers` its seller needs to sell today.
    ///
    /// A seller's need is coin. A firm needs the cost of its next planned
    /// runs, [`Firm::planned_input_cost`] with the first line at least
    /// `firm.min_line_target`, less the tender it holds. A pop needs one
    /// day of its basic desires,
    /// [`Pop::day_savings`], less the tender it holds. A dead firm needs
    /// nothing. That coin over the value of what the seller holds of the
    /// goods it offers at [`Self::price`], at most 1, is the share of each
    /// offer that is hard. A pop holds what it posts. A firm holds its whole
    /// unreserved stock of each good, posted and held back, so a falling
    /// price does not turn every posted unit hard while the firm still has
    /// stock to cover its need. A good's `decay_rate` is the share that
    /// would rot by night, and that is hard too. What is left is soft. For
    /// each day in [`Self::soft_days`] one part in the aging period, see
    /// [`Self::soft_age_period`], of the soft units also counts as hard.
    /// Of a firm's stock, `firm.stock_buffer_days` of its average sales, held
    /// to the days the good keeps, see [`crate::game::firm::buffer_days`],
    /// is never hard: the offer's hard units are held to the rest of the
    /// stock's share of the offer. `factuals` supplies the goods and config,
    /// `pops` and `firms` the sellers. A seller missing from both needs
    /// nothing. Returns the hard units, one per offer, each at most its
    /// amount.
    pub fn hard_offers(
        &self, factuals: &Factuals, pops: &[Pop], firms: &[Firm], offers: &[SellOffer],
    ) -> Vec<f64> {
        let firm_config = &factuals.config.firm;
        // The units a seller holds of an offered good: a firm's whole open stock, a pop's posting.
        let held = |offer: &SellOffer| -> f64 {
            let posted = offer.amount.max(0.0);
            match offer.seller {
                Actor::Firm(id) => firms
                    .iter()
                    .find(|firm| firm.id == id)
                    .and_then(|firm| firm.property.get(&offer.good))
                    .map_or(posted, |row| row.available().max(posted)),
                _ => posted,
            }
        };
        let mut value: HashMap<Actor, f64> = HashMap::new();
        for offer in offers {
            *value.entry(offer.seller).or_insert(0.0) += held(offer) * self.price(offer.good);
        }
        let need: HashMap<Actor, f64> = value
            .keys()
            .map(|&seller| (seller, self.seller_need(factuals, pops, firms, seller)))
            .collect();
        offers
            .iter()
            .map(|offer| {
                let amount = offer.amount.max(0.0);
                let stock = held(offer);
                let worth = value.get(&offer.seller).copied().unwrap_or(0.0);
                let share = if worth > 0.0 {
                    (need.get(&offer.seller).copied().unwrap_or(0.0) / worth).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let rot = factuals.get_good(offer.good).map_or(0.0, |good| good.decay_rate.clamp(0.0, 1.0));
                // A firm's average sales set the stock it keeps off the hard side.
                let sold_avg = match offer.seller {
                    Actor::Firm(id) => firms
                        .iter()
                        .find(|firm| firm.id == id)
                        .and_then(|firm| firm.property.get(&offer.good))
                        .and_then(|row| row.sold_avg),
                    _ => None,
                };
                let keep_days = buffer_days(rot, firm_config.stock_keep_share, firm_config.stock_buffer_days);
                let buffer = sold_avg.map_or(0.0, |avg| (avg * keep_days).min(stock));
                let open_share = if stock > 0.0 { ((stock - buffer) / stock).clamp(0.0, 1.0) } else { 1.0 };
                let open = amount * open_share;
                let base = (amount * (1.0 - (1.0 - share) * (1.0 - rot))).min(open);
                let days = self.soft_days.get(&(offer.seller, offer.good)).copied().unwrap_or(0.0);
                let period = self.soft_age_period(factuals, rot, stock, sold_avg);
                let aged = (open - base).max(0.0) * (days / period).min(1.0);
                (base + aged).min(amount)
            })
            .collect()
    }

    /// # Soft Age Period
    ///
    /// Days unsold soft stock of a good takes to count fully as hard.
    ///
    /// `rot` is the good's `decay_rate`, `stock` the seller's units of it,
    /// and `sold_avg` the seller's average daily sales of it, or `None` when
    /// it has no record. The seller's hold is the smaller of the good's shelf
    /// life, one over `rot`, and its days of cover, `stock` over `sold_avg`.
    /// A good that does not rot or has no sales to cover has no limit on that
    /// side. The period is `market.soft_age_days` times the hold over
    /// `market.soft_age_ref_days`, kept from `market.soft_age_min_scale` to
    /// `market.soft_age_max_scale`. Returns those days, at least 1.
    pub(crate) fn soft_age_period(
        &self, factuals: &Factuals, rot: f64, stock: f64, sold_avg: Option<f64>,
    ) -> f64 {
        let config = &factuals.config.market;
        let shelf = if rot > 0.0 { 1.0 / rot } else { f64::INFINITY };
        let cover = match sold_avg {
            Some(avg) if avg > 1e-9 => stock / avg,
            _ => f64::INFINITY,
        };
        let hold = shelf.min(cover);
        let scale = (hold / config.soft_age_ref_days.max(1e-9))
            .clamp(config.soft_age_min_scale, config.soft_age_max_scale.max(config.soft_age_min_scale));
        (config.soft_age_days * scale).max(1.0)
    }

    /// # Seller Need
    ///
    /// The coin `seller` needs from today's sales, see [`Self::hard_offers`].
    ///
    /// Returns that coin, at least 0.
    fn seller_need(&self, factuals: &Factuals, pops: &[Pop], firms: &[Firm], seller: Actor) -> f64 {
        let tender = |held: &dyn Fn(usize) -> f64| -> f64 {
            self.currencies.iter().map(|&good| held(good) * self.price(good)).sum()
        };
        match seller {
            Actor::Firm(id) => {
                let Some(firm) = firms.iter().find(|firm| firm.id == id) else {
                    return 0.0;
                };
                if firm.is_dead() {
                    return 0.0;
                }
                let floor = factuals.config.firm.min_line_target;
                let runs = firm.planned_input_cost(factuals, self, floor);
                let purse = tender(&|good| firm.property.get(&good).map_or(0.0, |row| row.quantity));
                (runs - purse).max(0.0)
            }
            Actor::Pop(id) => {
                let Some(pop) = pops.iter().find(|pop| pop.id == id) else {
                    return 0.0;
                };
                let purse = tender(&|good| pop.property.get(&good).map_or(0.0, |row| row.quantity));
                (pop.day_savings(self) - purse).max(0.0)
            }
            _ => 0.0,
        }
    }

    /// # Age Soft Offers
    ///
    /// Counts the days each offer has been left with units unsold.
    ///
    /// `posted` is the units each seller posted of each good this morning,
    /// and `left` the offers after the day's takes, `factuals` supplies
    /// `market.soft_age_sale_weight`. A posted offer with units left adds
    /// one day to its row in [`Self::soft_days`], less the share of its
    /// posted units that sold times that weight, so a partial sale slows
    /// the count. One that sold out, and any row not posted today, is
    /// dropped.
    fn age_soft_offers(
        &mut self, factuals: &Factuals, posted: &HashMap<(Actor, usize), f64>, left: &[SellOffer],
    ) {
        let weight = factuals.config.market.soft_age_sale_weight;
        let mut unsold: HashMap<(Actor, usize), f64> = HashMap::new();
        for offer in left {
            *unsold.entry((offer.seller, offer.good)).or_insert(0.0) += offer.amount.max(0.0);
        }
        let mut next = HashMap::new();
        for (&key, &units) in posted {
            let rest = unsold.get(&key).copied().unwrap_or(0.0);
            if units > 0.0 && rest > 1e-9 {
                let sold_share = (1.0 - rest / units).clamp(0.0, 1.0);
                let day = 1.0 - weight * sold_share;
                next.insert(key, self.soft_days.get(&key).copied().unwrap_or(0.0) + day);
            }
        }
        self.soft_days = next;
    }

    /// # Consolidate
    ///
    /// Writes today's offers, bids, exchanges, and payments onto this market.
    ///
    /// `offered` is the units posted for sale, by good. `book` is the units
    /// bid, the units exchanged, the units listed after the morning post,
    /// and the currency paid. Yesterday's offers, bids, volume, and
    /// payments are replaced.
    /// A good offered today replaces its salability with the average of
    /// that share and today's volume over the units offered, posted plus
    /// listed later. A good not offered today keeps its salability. A good
    /// with more sought than offered adds one to its short days. Any other
    /// good's short days return to 0. Each good's average unmet demand
    /// moves one part in `window` toward what was sought less what traded,
    /// at least 0.
    fn consolidate(
        &mut self, offered: &HashMap<usize, f64>, pop_offered: &HashMap<usize, f64>,
        firm_offered: &HashMap<usize, f64>, book: &ShopBook, window: f64,
    ) {
        for row in self.goods.values_mut() {
            row.offered = 0.0;
            row.pop_offered = 0.0;
            row.firm_offered = 0.0;
            row.sought = 0.0;
            row.pop_sought = 0.0;
            row.firm_sought = 0.0;
            row.pop_bought = 0.0;
            row.firm_bought = 0.0;
            row.pop_sold = 0.0;
            row.firm_sold = 0.0;
            row.volume = 0.0;
            row.paid = 0.0;
            row.deal = DealGood::default();
        }
        self.write_deal_day(&book.deal);
        for (&good, &amount) in offered {
            if amount > 0.0 {
                self.goods.entry(good).or_default().offered = amount;
            }
        }
        for (&good, &amount) in pop_offered {
            if amount > 0.0 {
                self.goods.entry(good).or_default().pop_offered = amount;
            }
        }
        for (&good, &amount) in firm_offered {
            if amount > 0.0 {
                self.goods.entry(good).or_default().firm_offered = amount;
            }
        }
        for (&good, &amount) in &book.sought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().sought = amount;
            }
        }
        for (&good, &amount) in &book.pop_sought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().pop_sought = amount;
            }
        }
        for (&good, &amount) in &book.firm_sought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().firm_sought = amount;
            }
        }
        for (&good, &amount) in &book.pop_bought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().pop_bought = amount;
            }
        }
        for (&good, &amount) in &book.firm_bought {
            if amount > 0.0 {
                self.goods.entry(good).or_default().firm_bought = amount;
            }
        }
        for (&good, &amount) in &book.pop_sold {
            if amount > 0.0 {
                self.goods.entry(good).or_default().pop_sold = amount;
            }
        }
        for (&good, &amount) in &book.firm_sold {
            if amount > 0.0 {
                self.goods.entry(good).or_default().firm_sold = amount;
            }
        }
        for (&good, &amount) in &book.volume {
            if amount > 0.0 {
                self.goods.entry(good).or_default().volume = amount;
            }
        }
        for (&good, &amount) in &book.paid {
            if amount > 0.0 {
                self.goods.entry(good).or_default().paid = amount;
            }
        }
        // Supply offered today averages the stored share with today's sell-through.
        for (good, row) in self.goods.iter_mut() {
            let listed = row.offered + book.raised.get(good).copied().unwrap_or(0.0);
            if listed > 0.0 {
                row.salability = (row.salability + row.volume / listed) / 2.0;
                debug_assert!(row.salability.is_finite() && row.salability <= 1.0 + 1e-9);
            }
            row.short_days = if row.sought > row.offered + 1e-9 {
                row.short_days + 1
            } else {
                0
            };
            row.trade_days = if row.volume > 0.0 { row.trade_days + 1 } else { 0 };
            let unmet = (row.sought - row.volume).max(0.0);
            row.unmet += (unmet - row.unmet) / window.max(1.0);
        }
    }

    /// # Record Keeping
    ///
    /// Rolls member output, consumption, and rot into this market's goods.
    ///
    /// `pops` and `firms` are the world's actors. Only members listed on
    /// this market are counted, pops then firms, each lowest id first, so
    /// the same day always gives the same sums. Production, consumption,
    /// and decay are replaced by today's sums, and so are what pops made by
    /// subsistence and what they consumed for desires. Stock, offers, and prices are
    /// left to their own writers. [`Self::move_prices`] runs after the
    /// rollup.
    pub fn record_keeping(
        &mut self,
        factuals: &Factuals,
        pops: &HashMap<usize, Pop>,
        firms: &HashMap<usize, Firm>,
    ) {
        for row in self.goods.values_mut() {
            row.production = 0.0;
            row.pop_production = 0.0;
            row.firm_production = 0.0;
            row.consumption = 0.0;
            row.pop_consumption = 0.0;
            row.firm_consumption = 0.0;
            row.pop_decayed = 0.0;
            row.firm_decayed = 0.0;
            row.decayed = 0.0;
            row.subsisted = 0.0;
            row.eaten = 0.0;
        }
        let mut pop_ids: Vec<usize> = self.pops.iter().copied().collect();
        pop_ids.sort_unstable();
        let mut firm_ids: Vec<usize> = self.firms.iter().copied().collect();
        firm_ids.sort_unstable();
        for id in pop_ids {
            let pop = pops
                .get(&id)
                .unwrap_or_else(|| panic!("pop {id} is not in the record set"));
            for (&good_id, row) in &pop.property {
                debug_assert!(row.produced.is_finite() && row.produced >= 0.0);
                debug_assert!(row.consumed.is_finite() && row.consumed >= 0.0);
                debug_assert!(row.spent.is_finite() && row.spent >= 0.0);
                debug_assert!(row.lost.is_finite() && row.lost >= 0.0);
                let market_row = self.goods.entry(good_id).or_default();
                // Decay stays on `decayed`. The ledger destroys `consumption`
                // and `decayed` separately, so lost units must not be in both.
                let used = row.consumed + row.spent;
                market_row.production += row.produced;
                market_row.pop_production += row.produced;
                market_row.consumption += used;
                market_row.pop_consumption += used;
                market_row.decayed += row.lost;
                market_row.pop_decayed += row.lost;
                market_row.subsisted += row.subsisted;
                market_row.eaten += row.consumed;
            }
        }
        for id in firm_ids {
            let firm = firms
                .get(&id)
                .unwrap_or_else(|| panic!("firm {id} is not in the record set"));
            for (&good_id, row) in &firm.property {
                debug_assert!(row.produced.is_finite() && row.produced >= 0.0);
                debug_assert!(row.consumed.is_finite() && row.consumed >= 0.0);
                debug_assert!(row.spent.is_finite() && row.spent >= 0.0);
                debug_assert!(row.lost.is_finite() && row.lost >= 0.0);
                let market_row = self.goods.entry(good_id).or_default();
                let used = row.consumed + row.spent;
                market_row.production += row.produced;
                market_row.firm_production += row.produced;
                market_row.consumption += used;
                market_row.firm_consumption += used;
                market_row.decayed += row.lost;
                market_row.firm_decayed += row.lost;
            }
        }
        self.move_prices(factuals);
    }

    /// # Move Prices
    ///
    /// Moves one abstract value per good.
    ///
    /// `factuals` supplies the processes and the `market.*` keys. First each
    /// good's [`MarketGood::cap_lift`] moves. On a day with more sought than
    /// offered it rises `market.cap_lift_step` times the unmet share of
    /// what was sought, up to `market.cap_lift_max`. On any other day it
    /// falls `market.cap_lift_fall`, down to 0. A good with volume above 0,
    /// or with a stored value and more sought than offered, is priced by
    /// [`banded_price`], so a price rises only when more is sought than
    /// all that was offered and falls only when less is sought than the
    /// hard offers plus `market.soft_fall_share` of the soft part, see
    /// [`MarketGood::soft_offered`]. A rise
    /// stops at its cost, see [`capped_rise`], only while nothing has sold.
    /// A good that traded is free of that cap. A good with a stored value,
    /// volume 0 and sought under that same floor is priced by
    /// [`unsold_price`] against the floor. Any other good with a stored
    /// value keeps its morning value. A good with volume 0,
    /// posted supply or demand and no value opens at [`opening_price`]. The
    /// principal currency is not moved, and neither is an auctioned good,
    /// which keeps whatever value it has, [`Self::price`] reads one unit of
    /// time when it has none. A value this pass writes is at least
    /// [`MIN_PRICE`]. Every value is read before any is written, so one
    /// good's new value does not feed the next.
    ///
    /// With `deal.enabled`, a good with a stored value is then pulled, see
    /// [`crate::game::deal::pull`], toward its effective price. On a day that
    /// traded that is the volume-weighted trade price, and the pull adds to
    /// the move above. On a day with no trade it is the middle of the mean
    /// bid of affordable unmet buyers, see [`DealGood::stand_in_bid`], and
    /// the lowest ask standing, or the market price when none stands, and
    /// the larger of the core move and the pull moves the price, never
    /// both. With no such bid the pull is 0.
    fn move_prices(&mut self, factuals: &Factuals) {
        let gain = factuals.config.market.price_gain;
        let cap = factuals.config.market.price_cap;
        let margin = factuals.config.market.cost_margin;
        let fall = factuals.config.market.unsold_fall;
        let soft_fall_share = factuals.config.market.soft_fall_share;
        let stab_weight = factuals.config.market.price_stab_weight;
        let tick = factuals.config.market.price_tick;
        let deal_on = factuals.config.deal.enabled;
        let (pull_rate, pull_cap) = (factuals.config.deal.pull_rate, factuals.config.deal.pull_cap);
        let damp = factuals.config.market.no_trade_damp;
        let core_weight = factuals.config.market.core_weight;
        let mut moves: Vec<(usize, f64, f64, bool)> = Vec::new();
        let mut damped: Vec<usize> = Vec::new();
        // The lowest ask standing for each good this morning.
        let mut lowest_ask: HashMap<usize, f64> = HashMap::new();
        for (&(_, good), &ask) in &self.deal_asks {
            let row = lowest_ask.entry(good).or_insert(ask);
            *row = row.min(ask);
        }
        debug_assert!(gain.is_finite() && gain > 0.0);
        debug_assert!(cap.is_finite() && cap > 0.0 && cap <= 1.0);
        let step = factuals.config.market.cap_lift_step;
        let lift_fall = factuals.config.market.cap_lift_fall;
        let lift_max = factuals.config.market.cap_lift_max;
        for row in self.goods.values_mut() {
            row.cap_lift = if row.sought > row.offered + 1e-9 {
                let unmet = (row.sought - row.offered) / row.sought;
                (row.cap_lift + step * unmet).min(lift_max)
            } else {
                (row.cap_lift - lift_fall).max(0.0)
            };
        }
        let mut priced = Vec::new();
        for good in self.goods_to_price() {
            if self.principal() == Some(good) || factuals.is_auctioned(good) {
                continue;
            }
            let Some(row) = self.goods.get(&good) else {
                continue;
            };
            debug_assert!(row.sought.is_finite() && row.sought >= 0.0);
            debug_assert!(row.offered.is_finite() && row.offered >= 0.0);
            debug_assert!(row.volume.is_finite() && row.volume >= 0.0);
            let cost = self.dearest_unit_cost(factuals, good);
            // A good nobody sold rises while it is short and falls slowly while it is offered.
            let opening = row.volume == 0.0 && self.stored_amv(good).is_none();
            let next = if opening {
                row.is_active().then(|| opening_price(cost, self.time_price, margin))
            } else {
                let morning = self.price(good);
                let hard = (row.offered - row.soft_offered).max(0.0);
                let floor = hard + soft_fall_share * (row.offered - hard).max(0.0);
                let next = if row.volume > 0.0 || row.sought > row.offered {
                    let stab = stability(row.sought, row.offered, row.volume, stab_weight);
                    banded_price(morning, row.sought, row.offered, hard, gain * stab, cap, soft_fall_share)
                } else if row.sought < floor {
                    unsold_price(morning, row.sought, floor, fall)
                } else {
                    morning
                };
                // The core step is weighted: 0 turns the core move off.
                let next = morning + (next - morning) * core_weight;
                // A day with buyable supply posted, buyers who sought it, and no
                // trade keeps a share of the core move, so bids and asks that
                // did not meet have time to overlap. A day with nothing
                // buyable, or with no buyer, keeps it whole.
                let next = if deal_on && row.deal.buyable && row.volume <= 0.0 && row.sought > 0.0 && next != morning {
                    damped.push(good);
                    morning + (next - morning) * damp
                } else {
                    next
                };
                // The cost cap only holds a price that is not trading. Once
                // something sold, the traded step is free to go where the
                // ledger says, including below cost. It may be safe to drop
                // the cap entirely once trade is in.
                if row.volume > 0.0 {
                    Some(next)
                } else {
                    Some(capped_rise(morning, next, cost, margin + row.cap_lift))
                }
            };
            if let Some(amv) = next {
                let morning = if opening { amv } else { self.price(good) };
                // The day's trades pull the price toward what they paid.
                let amv = if deal_on && !opening && morning > 0.0 {
                    let traded = (row.volume > 0.0 && row.deal.traded_value > 0.0)
                        .then(|| row.deal.traded_value / row.volume);
                    // With no trade, the price a buyer would pay and the
                    // lowest ask standing, or the market price when none
                    // stands, meet in the middle.
                    let stand_in = row.deal.stand_in_bid.map(|bid| {
                        let ask = lowest_ask.get(&good).copied().unwrap_or(morning);
                        (bid + ask) / 2.0
                    });
                    let eff = traded.or(stand_in);
                    let pulled = eff.map_or(0.0, |eff| deal::pull(morning, eff, pull_rate, pull_cap));
                    moves.push((good, (amv - morning) / morning, pulled / morning, traded.is_none() && eff.is_some()));
                    if traded.is_some() {
                        amv + pulled
                    } else if pulled.abs() > (amv - morning).abs() {
                        // No trade: the larger of the core move and the
                        // pull moves the price, never both.
                        morning + pulled
                    } else {
                        amv
                    }
                } else {
                    amv
                };
                priced.push((good, on_tick(morning, amv, tick)));
            }
        }
        for good in damped {
            if let Some(row) = self.goods.get_mut(&good) {
                row.deal.damped = true;
            }
        }
        for (good, core, pulled, stand_in) in moves {
            if let Some(row) = self.goods.get_mut(&good) {
                row.deal.core_move = core;
                row.deal.pull_move = pulled;
                row.deal.stand_in_used = stand_in;
            }
            if stand_in {
                self.deal_stats.stand_in_goods += 1;
            }
        }
        let window = factuals.config.market.unmet_window_days.max(1.0);
        let memory = factuals.config.market.price_memory_days.max(1.0);
        for (good, amv) in priced {
            let morning = self.price(good);
            let change = if morning > 1e-12 { (amv - morning) / morning } else { 0.0 };
            if let Some(row) = self.goods.get_mut(&good) {
                row.price_trend += (change - row.price_trend) / window;
            }
            let amv = amv.max(MIN_PRICE);
            debug_assert!(amv.is_finite() && amv >= MIN_PRICE);
            self.amv.insert(good, amv);
            if let Some(row) = self.goods.get_mut(&good) {
                row.recent_price = if row.recent_price > 0.0 {
                    row.recent_price + (amv - row.recent_price) / memory
                } else {
                    amv
                };
            }
        }
    }

    /// # Goods To Price
    ///
    /// Goods [`Self::move_prices`] reprices.
    ///
    /// A good with a stored abstract value comes first. A good that
    /// [`MarketGood::is_active`] follows. Time is left out. A good is listed
    /// once. Returns that list.
    fn goods_to_price(&self) -> Vec<usize> {
        let mut goods = Vec::new();
        let mut push = |id: usize| {
            if id != TIME && !goods.contains(&id) {
                goods.push(id);
            }
        };
        for &good in self.amv.keys() {
            push(good);
        }
        for (&good, row) in &self.goods {
            if row.is_active() {
                push(good);
            }
        }
        goods
    }

    /// # Dearest Unit Cost
    ///
    /// The highest input cost of one unit of `good`, in abstract value.
    ///
    /// Each process that outputs `good` costs the inputs that are not
    /// optional and not factors, at [`Self::price`], divided by how much
    /// of `good` one iteration makes.
    /// Other outputs are not credited. A method with no such cost is left
    /// out. An auctioned input is never priced on the open market, so it
    /// reads [`Self::price`] as one unit of time, [`Self::time_price`], and
    /// its cost stays fixed. Returns that cost, or `None` when every method
    /// is free or none make the good.
    fn dearest_unit_cost(&self, factuals: &Factuals, good: usize) -> Option<f64> {
        let mut dearest = None;
        for process in factuals.each_process() {
            let made: f64 = process
                .outputs
                .iter()
                .filter(|row| row.good == good)
                .map(|row| row.amount)
                .sum();
            if made <= 0.0 {
                continue;
            }
            let mut cost = 0.0;
            for input in &process.inputs {
                if input.is_optional() || matches!(input.input_type, InputType::Factor) {
                    continue;
                }
                debug_assert!(input.amount.is_finite() && input.amount > 0.0);
                cost += input.amount * self.price(input.good);
            }
            if cost <= 0.0 {
                continue;
            }
            let unit = cost / made;
            debug_assert!(unit.is_finite() && unit > 0.0);
            dearest = Some(dearest.map_or(unit, |best: f64| best.max(unit)));
        }
        dearest
    }

    /// # Rebalance Capped
    ///
    /// Scales capped pops so their people sum to the market ceiling.
    ///
    /// `pops` are the world's pops. A pop with no [`Pop::population_cap`]
    /// is left out. The ceiling is the sum of the caps that remain, in
    /// people. When the people in those pops are above that sum, every
    /// capped household count is multiplied by the same factor. A slower
    /// pop then holds a smaller share than a faster one. A total at or
    /// under the ceiling is left as it is.
    pub fn rebalance_capped(&self, pops: &mut HashMap<usize, Pop>) {
        let mut ceiling = 0.0;
        let mut people = 0.0;
        let mut capped = Vec::new();
        for &id in &self.pops {
            let pop = pops
                .get(&id)
                .unwrap_or_else(|| panic!("pop {id} is not in the rebalance set"));
            let Some(cap) = pop.population_cap else {
                continue;
            };
            debug_assert!(
                cap.is_finite() && cap >= 0.0,
                "population cap must be finite and >= 0, got {cap}"
            );
            let headcount = pop.demographics.total_population();
            debug_assert!(headcount.is_finite() && headcount >= 0.0);
            ceiling += cap;
            people += headcount;
            capped.push(id);
        }
        if people <= ceiling {
            return;
        }
        let factor = ceiling / people;
        for id in capped {
            let pop = pops
                .get_mut(&id)
                .unwrap_or_else(|| panic!("pop {id} is not in the rebalance set"));
            pop.demographics.household.count *= factor;
        }
    }

    /// # Prune Under One
    ///
    /// Unlists member pops whose household count is under 1.
    ///
    /// `pops` are the world's pops. Each removal is
    /// [`PopExit::UnderOneHousehold`]. The pop stays in `pops`. The caller
    /// drops the actor.
    pub fn prune_under_one(&mut self, pops: &HashMap<usize, Pop>) {
        let gone: Vec<usize> = self
            .pops
            .iter()
            .copied()
            .filter(|&id| {
                pops.get(&id)
                    .is_some_and(|pop| pop.demographics.household.count < 1.0)
            })
            .collect();
        for id in gone {
            self.pops.remove(&id);
            self.pop_removals.push(PopRemoval {
                id,
                why: PopExit::UnderOneHousehold,
            });
        }
    }

    /// # Unlist Merged
    ///
    /// Unlists member pop `id`, which merged into pop `into`.
    ///
    /// The removal is [`PopExit::Merged`]. A pop that is not a member is
    /// left alone. The caller drops the actor.
    pub fn unlist_merged(&mut self, id: usize, into: usize) {
        if self.pops.remove(&id) {
            self.pop_removals.push(PopRemoval {
                id,
                why: PopExit::Merged { into },
            });
        }
    }

    /// # Record Supply
    ///
    /// Adds `amount` to the market's supply of `good_id`.
    pub(crate) fn record_supply(&mut self, good_id: usize, amount: f64) {
        let row = self
            .goods
            .entry(good_id)
            .or_insert(MarketGood::new());
        row.stock += amount;
    }
}

/// # Tender Value
///
/// The value of the tender `firm` holds.
///
/// `tender` is each currency and its price, from
/// [`Market::payment_tender`]. Each currency's quantity on the firm, 0 when
/// it holds none, times its price. Returns the sum.
/// # Firm Line Margin
///
/// The room a firm's line leaves it to pay more for `good`.
///
/// Of the firm's lines that use `good` as an input, other than time, the one
/// with the largest margin share counts. A line's expected revenue is its
/// process's outputs, and its expected cost its inputs that are used up
/// (destroyed or consumed, required, other than time), both for one run at the
/// current market prices. Capital and factors are not in the cost, so they do
/// not take up the margin. See [`deal::line_margin`] for what the revenue and
/// cost give. Returns nothing when no such line has room.
fn firm_line_margin(firm: &Firm, good: usize, market: &Market, factuals: &Factuals) -> Option<deal::LineMargin> {
    if good == TIME {
        return None;
    }
    let mut best: Option<deal::LineMargin> = None;
    for line in &firm.production_line {
        let Some(process) = factuals.get_process(line.process) else {
            continue;
        };
        if !process.inputs.iter().any(|input| input.good == good && !input.is_optional()) {
            continue;
        }
        let revenue: f64 =
            process.outputs.iter().filter(|row| row.good != TIME).map(|row| row.amount * market.price(row.good)).sum();
        let cost: f64 = process
            .inputs
            .iter()
            .filter(|input| {
                input.good != TIME
                    && !input.is_optional()
                    && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
            })
            .map(|input| input.amount * market.price(input.good))
            .sum();
        if let Some(found) = deal::line_margin(revenue, cost, &factuals.config.deal) {
            if best.is_none_or(|held| found.share > held.share) {
                best = Some(found);
            }
        }
    }
    best
}

/// # Seller Unit Cost
///
/// What one unit of `good` costs a seller to make by its own recipes.
///
/// `processes` are the seller's lines. For each that puts out `good`, the
/// cost is its required inputs that are used up, at `market` prices, over
/// the units of `good` it makes. Time, capital, factors and optional inputs
/// are left out. `factuals` supplies the processes. Returns the lowest such
/// cost, or nothing when no line makes the good.
fn seller_unit_cost(processes: &[usize], good: usize, market: &Market, factuals: &Factuals) -> Option<f64> {
    let mut best: Option<f64> = None;
    for &id in processes {
        let Some(process) = factuals.get_process(id) else {
            continue;
        };
        let made: f64 = process.outputs.iter().filter(|row| row.good == good).map(|row| row.amount).sum();
        if made <= 0.0 {
            continue;
        }
        let cost: f64 = process
            .inputs
            .iter()
            .filter(|input| {
                input.good != TIME
                    && !input.is_optional()
                    && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
            })
            .map(|input| input.amount * market.price(input.good))
            .sum();
        let unit = cost / made;
        best = Some(best.map_or(unit, |low: f64| low.min(unit)));
    }
    best
}

fn tender_value(firm: &Firm, tender: &[(usize, f64)]) -> f64 {
    tender
        .iter()
        .map(|(good, price)| firm.property.get(good).map_or(0.0, |row| row.quantity) * price)
        .sum()
}

/// # Firm Profit
///
/// What `firm` earned on the day its budget closed.
///
/// Sold value less input cost, rot, depreciation, and the owner wage, from
/// [`Firm::budget`]. A loss is 0. Returns that profit.
fn firm_profit(firm: &Firm) -> f64 {
    let budget = &firm.budget;
    (budget.sold_value - budget.input_cost - budget.rot_cost - budget.depreciation - budget.wage)
        .max(0.0)
}

/// # Pay Tender
///
/// Pays up to `bill` abstract value from `firm` to `pop`.
///
/// `tender` is each good and its price, least durable first. A take is
/// truncated with [`grid_down`] to [`CURRENCY_STEP`] and not above the
/// units on hand. A bill that truncates to 0 pays nothing. The units
/// leave the firm, are added to the pop, and are added to `paid` by good.
/// The unpaid part of `bill` is not carried past this call. Returns the
/// abstract value that left.

/// # Lag Buffer
///
/// The excess buffer's cost, stepped toward `current`.
///
/// A rise is taken in full, so dearer inputs raise the reserve at once. A
/// fall closes a tenth of the gap, so a cut in iterations barely releases
/// the reserve. Returns that cost.
fn lag_buffer(buffer: f64, current: f64) -> f64 {
    if current >= buffer {
        current
    } else {
        buffer - 0.1 * (buffer - current)
    }
}

fn pay_tender(
    firm: &mut Firm, pop: &mut Pop, tender: &[(usize, f64)], bill: f64,
    paid_units: &mut HashMap<usize, f64>,
) -> f64 {
    if !(bill.is_finite() && bill > 0.0) {
        return 0.0;
    }
    let mut owed = bill;
    let mut paid = 0.0;
    for (good, price) in tender {
        if owed <= 1e-9 {
            break;
        }
        if !(price.is_finite() && *price > 0.0) {
            continue;
        }
        let open = firm
            .property
            .get(good)
            .map(|row| row.quantity)
            .unwrap_or(0.0);
        let units = grid_down((owed / price).min(open), CURRENCY_STEP);
        if units <= 0.0 {
            continue;
        }
        let taken = firm.release_good(*good, units);
        if taken <= 0.0 {
            continue;
        }
        pop.receive_payment(*good, taken);
        *paid_units.entry(*good).or_insert(0.0) += taken;
        let value = taken * price;
        owed -= value;
        paid += value;
    }
    paid
}

/// # Opening Price
///
/// The first abstract value of a good that has supply or demand and no value.
///
/// `cost` is [`Market::dearest_unit_cost`], or `None` when no method charges for the
/// good. `margin` is `market.cost_margin`. A method opens at that cost times
/// `1 + margin`, and not under [`MIN_PRICE`]. No method opens at `unit`, the
/// value of one unit of time. Returns that price.
fn opening_price(cost: Option<f64>, unit: f64, margin: f64) -> f64 {
    match cost {
        Some(cost) => {
            debug_assert!(cost.is_finite() && cost > 0.0);
            (cost * (1.0 + margin)).max(MIN_PRICE)
        }
        None => unit,
    }
}

/// # Time Cost
///
/// The highest cost of one unit of `good`, counted in time.
///
/// `market` holds the stored values and `factuals` the processes. Each
/// process that outputs `good` costs its inputs that are not optional and
/// not factors, divided by how much of `good` one iteration makes. Time is
/// 1. A stored value is that value over [`Market::time_price`]. Any other
/// input is [`opening_price`] of its own time cost. `visiting` holds the
/// goods already being costed, and one of those is worth 1, so a loop ends.
/// A method with no cost is left out. Returns that cost, or `None` when no
/// method charges for the good.
fn time_cost(
    market: &Market, factuals: &Factuals, good: usize, visiting: &mut Vec<usize>,
) -> Option<f64> {
    visiting.push(good);
    let mut dearest = None;
    for process in factuals.each_process() {
        let made: f64 = process
            .outputs
            .iter()
            .filter(|row| row.good == good)
            .map(|row| row.amount)
            .sum();
        if made <= 0.0 {
            continue;
        }
        let mut cost = 0.0;
        for input in &process.inputs {
            if input.is_optional() || matches!(input.input_type, InputType::Factor) {
                continue;
            }
            debug_assert!(input.amount.is_finite() && input.amount > 0.0);
            let worth = if input.good == TIME || visiting.contains(&input.good) {
                1.0
            } else if let Some(amv) = market.stored_amv(input.good) {
                amv / market.time_price
            } else {
                opening_price(
                    time_cost(market, factuals, input.good, visiting),
                    1.0,
                    factuals.config.market.cost_margin,
                )
            };
            cost += input.amount * worth;
        }
        if cost <= 0.0 {
            continue;
        }
        let unit = cost / made;
        debug_assert!(unit.is_finite() && unit > 0.0);
        dearest = Some(dearest.map_or(unit, |best: f64| best.max(unit)));
    }
    visiting.pop();
    dearest
}

/// # Unsold Price
///
/// The next abstract value of a good that was offered and did not trade.
///
/// `price` is the abstract value before this step. `sought` and `offered`
/// are the good's own ledger, with `offered` above `sought`. `fall` is
/// `market.unsold_fall`. The value is multiplied by
/// `1 - fall * (offered - sought) / offered`, so it falls by at most `fall`.
/// Returns that value.
fn unsold_price(price: f64, sought: f64, offered: f64, fall: f64) -> f64 {
    debug_assert!(price.is_finite() && price > 0.0);
    debug_assert!(sought.is_finite() && sought >= 0.0);
    debug_assert!(offered.is_finite() && offered > sought);
    debug_assert!(fall.is_finite() && (0.0..=1.0).contains(&fall));
    price * (1.0 - fall * (offered - sought) / offered)
}

/// # Capped Rise
///
/// `next` held to the dearest cost of the good plus its margin, when it rises.
///
/// `morning` is the value before this step and `next` the traded value.
/// `cost` is [`Market::dearest_unit_cost`], or `None` when no method
/// charges for the good. `margin` is `market.cost_margin`. A rise stops at
/// that cost times `1 + margin`, or at `morning` when `morning` is already
/// above it, so a cap never lowers a price. A fall and a good with no cost
/// are left as they are. Returns that value.
fn capped_rise(morning: f64, next: f64, cost: Option<f64>, margin: f64) -> f64 {
    debug_assert!(morning.is_finite() && morning > 0.0);
    debug_assert!(next.is_finite() && next > 0.0);
    let Some(cost) = cost else {
        return next;
    };
    debug_assert!(cost.is_finite() && cost > 0.0);
    if next <= morning {
        return next;
    }
    next.min((cost * (1.0 + margin)).max(morning))
}

/// # Stability
///
/// The share of a traded price step that is kept.
///
/// `sought`, `offered` and `traded` are the good's ledger for the day.
/// What was left over is the unmet bids, `max(sought - traded, 0)`, plus
/// the unsold offers, `max(offered - traded, 0)`. The share is that over
/// `weight` times `traded`, at most 1. A day that traded nothing, or a
/// weight of 0, keeps the whole step. A good that cleared leaves little
/// over, so its price barely moves, and thin trade never moves a price
/// faster than the whole step. Returns that share.
fn stability(sought: f64, offered: f64, traded: f64, weight: f64) -> f64 {
    debug_assert!(sought.is_finite() && offered.is_finite() && traded.is_finite());
    let scale = weight * traded;
    if scale <= 0.0 {
        return 1.0;
    }
    let left = (sought - traded).max(0.0) + (offered - traded).max(0.0);
    (left / scale).min(1.0)
}

/// # On Tick
///
/// Puts the price `next` on the grid of `tick`.
///
/// `morning` is the price before the step. A price that rose rounds up to
/// the next multiple of `tick`, and one that fell rounds down, so any move
/// changes the price by at least one tick. A price that did not move is
/// set to the nearest multiple, which leaves one already on the grid where
/// it is. No result is under `tick`, and a `tick` of 0 or less leaves
/// `next` as it is. Returns that price.
fn on_tick(morning: f64, next: f64, tick: f64) -> f64 {
    if tick <= 0.0 || !next.is_finite() {
        return next;
    }
    let steps = next / tick;
    let moved = (next - morning).abs() > morning.abs() * 1e-12;
    let snapped = if !moved {
        steps.round()
    } else if next > morning {
        (steps - 1e-9).ceil()
    } else {
        (steps + 1e-9).floor()
    };
    snapped.max(1.0) * tick
}

/// # Banded Price
///
/// The next abstract value of a good whose offers split into hard and soft.
///
/// `price` is the value before this step. `sought` is what buyers bid,
/// `offered` every unit posted, and `hard` the posted units the sellers
/// needed to sell, at most `offered`. `soft_fall_share` is
/// `market.soft_fall_share`. More sought than offered rises by
/// [`traded_price`] against `offered`, with `gain` the step already scaled
/// by [`stability`]. Less sought than the hard units
/// plus that share of the soft units, `(offered - hard)`, falls by
/// [`traded_price`] against that floor. Anything between holds. Returns
/// that value.
fn banded_price(
    price: f64, sought: f64, offered: f64, hard: f64, gain: f64, cap: f64, soft_fall_share: f64,
) -> f64 {
    debug_assert!(hard.is_finite() && hard >= 0.0 && hard <= offered + 1e-9);
    debug_assert!(soft_fall_share.is_finite() && (0.0..=1.0).contains(&soft_fall_share));
    let floor = hard + soft_fall_share * (offered - hard).max(0.0);
    if sought > offered {
        traded_price(price, sought, offered, gain, cap)
    } else if sought < floor {
        traded_price(price, sought, floor, gain, cap)
    } else {
        price
    }
}

/// # Traded Price
///
/// The next abstract value of a good that traded.
///
/// `price` is the abstract value before this step. `sought` and `offered`
/// are the good's own ledger. The value is multiplied by
/// `1 + gain * clamp((sought - offered) / max(sought, offered), cap, -cap)`.
/// A ledger with both sides at 0 leaves the value where it is. Returns that
/// value.
fn traded_price(price: f64, sought: f64, offered: f64, gain: f64, cap: f64) -> f64 {
    debug_assert!(price.is_finite() && price > 0.0);
    debug_assert!(sought.is_finite() && sought >= 0.0);
    debug_assert!(offered.is_finite() && offered >= 0.0);
    let scale = sought.max(offered);
    let step = if scale == 0.0 {
        0.0
    } else {
        ((sought - offered) / scale).clamp(-cap, cap)
    };
    let next = price * (1.0 + gain * step);
    debug_assert!(next.is_finite() && next > 0.0);
    next
}

/// # Bounce Away From Zero
///
/// If `new` is inside `(-epsilon, epsilon)`, return `epsilon` with the
/// opposite sign from `old`. Otherwise return `new`.
///
/// `old` is the previous AMV. `new` is the candidate. `epsilon` is
/// [`MarketConfig::amv_epsilon`].
fn bounce_away_from_zero(old: f64, new: f64, epsilon: f64) -> f64 {
    debug_assert!(new.is_finite(), "new AMV must be finite");
    debug_assert!(epsilon > 0.0 && epsilon.is_finite(), "epsilon must be > 0");
    if new.abs() >= epsilon {
        new
    } else if old >= 0.0 {
        -epsilon
    } else {
        epsilon
    }
}

impl Default for MarketGood {
    /// # Default
    ///
    /// Salability starts at the market config default. The quantity ledgers
    /// start at 0.
    fn default() -> Self {
        Self {
            salability: MarketConfig::default().salability_default,
            stock: 0.0,
            decayed: 0.0,
            volume: 0.0,
            availability: 0.0,
            offered: 0.0,
            pop_offered: 0.0,
            firm_offered: 0.0,
            sought: 0.0,
            pop_sought: 0.0,
            firm_sought: 0.0,
            pop_bought: 0.0,
            firm_bought: 0.0,
            pop_sold: 0.0,
            firm_sold: 0.0,
            production: 0.0,
            pop_production: 0.0,
            firm_production: 0.0,
            consumption: 0.0,
            pop_consumption: 0.0,
            firm_consumption: 0.0,
            pop_decayed: 0.0,
            firm_decayed: 0.0,
            paid: 0.0,
            subsisted: 0.0,
            eaten: 0.0,
            short_days: 0,
            trade_days: 0,
            cap_lift: 0.0,
            unmet: 0.0,
            makers: 0,
            price_trend: 0.0,
            recent_price: 0.0,
            soft_offered: 0.0,
            deal: crate::game::deal::DealGood::default(),
        }
    }
}

impl MarketGood {
    /// # New
    ///
    /// Same value as [`Self::default`].
    pub fn new() -> Self {
        Self::default()
    }
    
    /// # With Salability
    ///
    /// Stores `salability` on this good. Returns the good.
    pub fn with_salability(mut self, salability: f64) -> Self {
        self.salability = salability;
        self
    }

    /// # Is Active
    ///
    /// Whether this good traded, or had posted supply or demand, today.
    ///
    /// Returns whether volume, units offered, or units sought is above 0.
    pub fn is_active(&self) -> bool {
        self.volume > 0.0 || self.offered > 0.0 || self.sought > 0.0
    }

    /// # Set Production
    ///
    /// Stores `production` on this good.
    ///
    /// `production` must be `>= 0`.
    pub fn set_production(&mut self, production: f64) {
        debug_assert!(production >= 0.0, "production must be >= 0");
        self.production = production;
    }

    /// # Set Consumption
    ///
    /// Stores `consumption` on this good.
    ///
    /// `consumption` must be `>= 0`.
    pub fn set_consumption(&mut self, consumption: f64) {
        debug_assert!(consumption >= 0.0, "consumption must be >= 0");
        self.consumption = consumption;
    }

    /// # Set Stock
    ///
    /// Stores `stock` on this good.
    ///
    /// `stock` must be `>= 0`.
    pub fn set_stock(&mut self, stock: f64) {
        debug_assert!(stock >= 0.0, "stock must be >= 0");
        self.stock = stock;
    }
}

#[cfg(test)]
mod growth_should {
    use std::collections::HashMap;

    use super::{Market, PopExit};
    use crate::game::household::Household;
    use crate::game::pop::Pop;

    fn member(id: usize, count: f64, cap: Option<f64>) -> Pop {
        let mut pop = Pop::new(id);
        pop.demographics.household = Household::with_count(count);
        pop.population_cap = cap;
        pop
    }

    #[test]
    fn over_the_ceiling_scales_capped_pops_by_one_factor() {
        let mut market = Market::new(1);
        market.pops.insert(1);
        market.pops.insert(2);
        market.pops.insert(3);
        let mut pops = HashMap::from([
            (1, member(1, 12.0, Some(30.0))),
            (2, member(2, 8.0, Some(50.0))),
            (3, member(3, 4.0, None)),
        ]);
        market.rebalance_capped(&mut pops);
        assert!((pops[&1].demographics.household.count - 9.6).abs() < 1e-12);
        assert!((pops[&2].demographics.household.count - 6.4).abs() < 1e-12);
        assert!((pops[&3].demographics.household.count - 4.0).abs() < 1e-12);
        let people = pops[&1].demographics.total_population() + pops[&2].demographics.total_population();
        assert!((people - 80.0).abs() < 1e-9);
    }

    #[test]
    fn under_the_ceiling_leaves_counts_alone() {
        let mut market = Market::new(1);
        market.pops.insert(1);
        let mut pops = HashMap::from([(1, member(1, 2.0, Some(40.0)))]);
        market.rebalance_capped(&mut pops);
        assert_eq!(pops[&1].demographics.household.count, 2.0);
    }

    #[test]
    fn under_one_household_is_recorded_and_unlisted() {
        let mut market = Market::new(1);
        market.pops.insert(1);
        market.pops.insert(2);
        let pops = HashMap::from([
            (1, member(1, 0.4, None)),
            (2, member(2, 1.0, None)),
        ]);
        market.prune_under_one(&pops);
        assert!(!market.pops.contains(&1));
        assert!(market.pops.contains(&2));
        assert_eq!(market.pop_removals().len(), 1);
        assert_eq!(market.pop_removals()[0].id, 1);
        assert_eq!(market.pop_removals()[0].why, PopExit::UnderOneHousehold);
        assert!(pops.contains_key(&1));
    }
}

#[cfg(test)]
mod orders_should {
    use std::collections::{HashMap, HashSet};

    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use super::{Market, MarketGood};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow, ProductionLine};
    use crate::game::good::{Good, GoodTag};
    use crate::game::pop::{Pop, ShopBook};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    const GRAIN: usize = 1;
    const BREAD: usize = 3;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn plain(id: usize) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 0.0,
            tags: HashSet::new(),
            categories: vec![],
        }
    }

    fn bread_desire(amount: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(BREAD, DesireTargetType::Consume, 1.0)],
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 1.0,
        }
    }

    #[test]
    fn bids_offers_and_trades_replace_yesterday() {
        // Four satisfaction rounds up by 2%, so the bid is five loaves.
        // Six were posted. Yesterday's book, including its volume, is replaced
        // by today's bid, the posted offer, and the five loaves exchanged.
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(BREAD, plain(BREAD));
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market.goods.insert(
            BREAD,
            MarketGood {
                volume: 2.0,
                sought: 9.0,
                offered: 9.0,
                salability: 0.25,
                ..MarketGood::new()
            },
        );
        market.goods.insert(8, MarketGood::new().with_salability(0.7));
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(10.0));
        buyer.desires[0].push(bread_desire(4.0));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut firms: Vec<Firm> = Vec::new();
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(
            &factuals,
            &mut pops,
            &mut firms,
            &mut rng,
        );
        near(market.goods[&BREAD].sought, 5.0);
        near(market.goods[&BREAD].offered, 6.0);
        near(market.goods[&BREAD].volume, 5.0);
        // Six posted and five sold. The stored 0.25 averages with that sell-through.
        near(market.goods[&BREAD].salability, (0.25 + 5.0 / 6.0) / 2.0);
        near(market.goods[&GRAIN].offered, 10.0);
        near(market.goods[&GRAIN].sought, 0.0);
        near(market.goods[&GRAIN].volume, 0.0);
        // Grain was posted and none sold. A new row starts at 1, then averages with 0.
        near(market.goods[&GRAIN].salability, 0.5);
        // Nobody posted good 8, so its salability stays.
        near(market.goods[&8].offered, 0.0);
        near(market.goods[&8].salability, 0.7);
    }

    #[test]
    fn average_unmet_demand_over_the_window() {
        // Over a window of 4, a day with 8 sought past what traded moves the
        // average a quarter of the way, and a met day moves it back a quarter.
        let mut market = Market::new(1);
        let offered = HashMap::from([(GRAIN, 2.0)]);
        let mut book = ShopBook::default();
        book.sought.insert(GRAIN, 10.0);
        book.volume.insert(GRAIN, 2.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 4.0);
        near(market.goods[&GRAIN].unmet, 2.0);
        book.sought.insert(GRAIN, 2.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 4.0);
        near(market.goods[&GRAIN].unmet, 1.5);
    }

    #[test]
    fn count_short_days_and_reset_them_on_a_day_that_is_not_short() {
        let mut market = Market::new(1);
        let offered = HashMap::from([(GRAIN, 2.0)]);
        let mut book = ShopBook::default();
        book.sought.insert(GRAIN, 5.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 1.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 1.0);
        assert_eq!(market.goods[&GRAIN].short_days, 2);
        // Sought equal to offered is not short.
        book.sought.insert(GRAIN, 2.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 1.0);
        assert_eq!(market.goods[&GRAIN].short_days, 0);
    }

    #[test]
    fn salability_counts_coins_listed_after_the_post() {
        // Ten grain were posted. Coins paid in listed six more on the sellers,
        // and twelve were bought. The share is 12 over the 16 offered.
        let mut market = Market::new(1);
        market.goods.insert(GRAIN, MarketGood::new().with_salability(0.5));
        let offered = HashMap::from([(GRAIN, 10.0)]);
        let mut book = ShopBook::default();
        book.volume.insert(GRAIN, 12.0);
        book.raised.insert(GRAIN, 6.0);
        market.consolidate(&offered, &HashMap::new(), &HashMap::new(), &book, 1.0);
        near(market.goods[&GRAIN].offered, 10.0);
        near(market.goods[&GRAIN].volume, 12.0);
        near(market.goods[&GRAIN].salability, (0.5 + 12.0 / 16.0) / 2.0);
    }

    #[test]
    fn a_firm_buys_the_gap_and_then_runs_it() {
        // No transport good, so the haul is free. The firm holds five grain
        // and asks for two runs. The pop holds five of the input. The firm
        // buys the two it needs, then one more from the buy pad, pays three
        // grain, and the run turns two of them into eight output.
        const INPUT: usize = 4;
        const OUTPUT: usize = 5;
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(INPUT, plain(INPUT));
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 4.0, true)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        let mut seller = Pop::new(2);
        seller.property.insert(INPUT, PopPRow::new(5.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(5.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(2.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(
            &factuals,
            &mut pops,
            &mut firms,
            &mut rng,
        );
        near(firms[0].property[&INPUT].quantity, 3.0);
        near(firms[0].property[&INPUT].reserve, 3.0);
        near(firms[0].property[&GRAIN].quantity, 2.0);
        near(pops[0].property[&INPUT].quantity, 2.0);
        near(pops[0].property[&INPUT].sold, 3.0);
        near(pops[0].property[&GRAIN].quantity, 3.0);
        near(market.goods[&INPUT].offered, 5.0);
        near(market.goods[&INPUT].sought, 3.0);
        near(market.goods[&INPUT].volume, 3.0);
        assert_eq!(market.goods.get(&GRAIN).map(|row| row.offered).unwrap_or(0.0), 0.0);
        firms[0].produce(&factuals, Some(&market));
        near(firms[0].budget.input_cost, 2.0);
        near(firms[0].budget.output_value, 8.0);
        near(firms[0].production_line[0].attempted, 2.0);
        near(firms[0].production_line[0].completed, 2.0);
        near(firms[0].property[&INPUT].quantity, 1.0);
        near(firms[0].property[&INPUT].consumed, 2.0);
        near(firms[0].property[&OUTPUT].quantity, 8.0);
        near(firms[0].property[&OUTPUT].produced, 8.0);
        near(firms[0].property[&OUTPUT].fresh, 8.0);
    }

    #[test]
    fn a_firm_bids_only_what_its_coins_pay_for() {
        // The firm asks for two runs and the pad, three of the input at one
        // grain each, but holds one grain. Its bid is the one it can pay.
        const INPUT: usize = 4;
        const OUTPUT: usize = 5;
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(INPUT, plain(INPUT));
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 4.0, true)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        let mut seller = Pop::new(2);
        seller.property.insert(INPUT, PopPRow::new(5.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(1.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(2.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        near(market.goods[&INPUT].sought, 1.0);
        near(market.goods[&INPUT].volume, 1.0);
        near(firms[0].property[&INPUT].quantity, 1.0);
        assert_eq!(market.goods[&INPUT].short_days, 0);
    }

    /// # Haul Market
    ///
    /// A firm that needs 20 of a cheap, heavy input bought on the coin grid.
    ///
    /// Grain is the weightless tender. The input weighs 1 and costs 0.1.
    /// Cargo covers 1 bulk a unit and costs 0.1. The seller holds 30 of the
    /// input and `cargo` cargo. The firm holds 100 grain. Returns the
    /// factuals, market, seller, and firm.
    fn haul_market(cargo: f64) -> (Factuals, Market, Pop, Firm) {
        const INPUT: usize = 4;
        const OUTPUT: usize = 5;
        const CARGO: usize = 6;
        let mut factuals = Factuals::new();
        let mut coin = plain(GRAIN);
        coin.mass = 0.0;
        factuals.goods.insert(GRAIN, coin);
        let mut input = plain(INPUT);
        input.tags.insert(GoodTag::Money);
        factuals.goods.insert(INPUT, input);
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        let mut haul = plain(CARGO);
        haul.mass = 0.0;
        haul.decay_rate = 1.0;
        haul.tags.insert(GoodTag::Transport(1.0));
        factuals.goods.insert(CARGO, haul);
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 20.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 5.0, false)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market.set_amv(INPUT, 0.1);
        market.set_amv(CARGO, 0.1);
        let mut seller = Pop::new(2);
        seller.property.insert(INPUT, PopPRow::new(30.0));
        if cargo > 0.0 {
            seller.property.insert(CARGO, PopPRow::new(cargo));
        }
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(100.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        (factuals, market, seller, firm)
    }

    #[test]
    fn a_firm_buys_transport_to_haul_a_cheap_input_on_the_coin_grid() {
        // One coin-grid step of the input bills under a coin step, so the
        // haul, not the purse, is what stops the first meeting.
        let (factuals, mut market, seller, firm) = haul_market(30.0);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        assert!(firms[0].property[&4].quantity + 1e-9 >= 20.0, "{}", firms[0].property[&4].quantity);
        assert!(market.goods[&6].volume > 0.0);
    }

    #[test]
    fn a_firm_short_of_haul_seeks_transport_nobody_offers() {
        let (factuals, mut market, seller, firm) = haul_market(0.0);
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut firms, &mut rng);
        assert!(market.goods[&6].sought > 0.0);
        assert_eq!(market.goods[&6].offered, 0.0);
    }

    #[test]
    fn a_buy_pad_does_not_spend_the_next_inputs_coin() {
        // Two required inputs cost one grain each. The purse holds two.
        // The pad asks for a spare unit only after both needs are covered.
        const INPUT_A: usize = 4;
        const INPUT_B: usize = 6;
        const OUTPUT: usize = 5;
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(INPUT_A, plain(INPUT_A));
        factuals.goods.insert(INPUT_B, plain(INPUT_B));
        factuals.goods.insert(OUTPUT, plain(OUTPUT));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT_A, 1.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(INPUT_B, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 1.0, true)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        let mut seller = Pop::new(2);
        seller.property.insert(INPUT_A, PopPRow::new(5.0));
        seller.property.insert(INPUT_B, PopPRow::new(5.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(2.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut pops = [seller];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(
            &factuals,
            &mut pops,
            &mut firms,
            &mut rng,
        );
        near(firms[0].property[&INPUT_A].quantity, 1.0);
        near(firms[0].property[&INPUT_B].quantity, 1.0);
        near(firms[0].property[&GRAIN].quantity, 0.0);
    }

    #[test]
    fn a_firm_sale_records_the_price_it_sold_at() {
        // Bread is 3. The firm made six yesterday, lists them, and the
        // buyer takes some. The budget is the units sold times that price.
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(BREAD, plain(BREAD));
        factuals.processes.insert(
            1,
            Process::new(1, "bake", 0).with_output(ProcessOutput::new(BREAD, 1.0, true)),
        );
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market.set_amv(BREAD, 3.0);
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(20.0));
        buyer.desires[0].push(bread_desire(4.0));
        let mut firm = Firm::new(1, "bakery".into());
        firm.property.insert(
            BREAD,
            FirmPRow {
                quantity: 6.0,
                made: 6.0,
                ..FirmPRow::default()
            },
        );
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(0.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut pops = [buyer];
        let mut firms = [firm];
        let mut rng = StdRng::seed_from_u64(1);
        market.market_day(
            &factuals,
            &mut pops,
            &mut firms,
            &mut rng,
        );
        let sold = firms[0].property[&BREAD].sold;
        assert!(sold > 0.0);
        near(firms[0].budget.sold_value, sold * 3.0);
        near(firms[0].budget.wage, 0.0);
        near(firms[0].budget.dividend, 0.0);
    }
}

#[cfg(test)]
mod record_keeping_should {
    use std::collections::HashMap;

    use super::Market;
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow};
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    #[test]
    fn member_flows_replace_the_day_and_skip_non_members() {
        let mut market = Market::new(1);
        market.pops.insert(1);
        market.firms.insert(3);
        market.goods.insert(
            1,
            super::MarketGood {
                salability: 0.25,
                availability: 0.0,
                offered: 6.0,
                sought: 0.0,
                production: 99.0,
                consumption: 99.0,
                stock: 4.0,
                volume: 2.0,
                decayed: 99.0,
                paid: 0.0,
                ..super::MarketGood::new()
            },
        );
        market.goods.insert(9, super::MarketGood {
            production: 3.0,
            stock: 2.0,
            ..super::MarketGood::new()
        });


        let mut pop = Pop::new(1);
        pop.property.insert(
            1,
            PopPRow::new(7.0)
                .with_produced(4.0)
                .with_consumed(1.0)
                .with_spent(2.0)
                .with_lost(0.5),
        );
        pop.property.get_mut(&1).unwrap().subsisted = 3.0;
        pop.property.insert(2, PopPRow::new(5.0).with_produced(5.0));
        let mut other = Pop::new(2);
        other.property.insert(1, PopPRow::new(1.0).with_produced(9.0));
        let mut firm = Firm::new(3, "shop".into());
        firm.property.insert(
            1,
            FirmPRow {
                produced: 8.0,
                consumed: 1.5,
                spent: 0.25,
                lost: 0.25,
                quantity: 3.0,
                ..FirmPRow::default()
            },
        );
        let mut elsewhere = Firm::new(4, "other".into());
        elsewhere.property.insert(
            1,
            FirmPRow {
                produced: 100.0,
                consumed: 100.0,
                ..FirmPRow::default()
            },
        );
        let pops = HashMap::from([(1, pop), (2, other)]);
        let firms = HashMap::from([(3, firm), (4, elsewhere)]);
        market.record_keeping(&Factuals::new(), &pops, &firms);

        let good = &market.goods[&1];
        near(good.production, 12.0);
        near(good.consumption, 4.75);
        near(good.decayed, 0.75);
        near(good.stock, 4.0);
        near(good.offered, 6.0);
        near(good.volume, 2.0);
        near(good.salability, 0.25);
        near(market.goods[&2].production, 5.0);
        near(market.goods[&2].consumption, 0.0);
        near(market.goods[&9].production, 0.0);
        near(market.goods[&9].stock, 2.0);
        // Only pops count here: pop 1 made three by subsistence and ate one.
        near(good.subsisted, 3.0);
        near(good.eaten, 1.0);
        // Offered six, sought none. The morning value of 1 falls by the capped step.
        near(market.stored_amv(1).unwrap(), 0.95);
        assert!(market.stored_amv(2).is_none());
    }
}

#[cfg(test)]
mod move_prices_should {
    use super::Market;
    use crate::game::factuals::Factuals;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    /// Factuals with a price tick of 0.001, so a test reads a one-thousandth grid.
    fn cent_tick() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.market.price_tick = 0.001;
        factuals
    }

    /// Factuals whose price step is never slowed and not rounded, so a test reads the full step.
    fn flat() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.market.price_stab_weight = 0.0;
        factuals.config.market.price_tick = 0.0;
        factuals
    }

    fn method(id: usize, inputs: Vec<ProcessInput>, output: usize, amount: f64) -> Process {
        let mut process = Process::new(id, format!("p{id}"), 0);
        for input in inputs {
            process = process.with_input(input);
        }
        process.with_output(ProcessOutput::new(output, amount, false))
    }

    fn input(good: usize, amount: f64, optional: bool) -> ProcessInput {
        ProcessInput::new(good, amount, false, InputType::Destroyed, optional)
    }

    #[test]
    fn a_cleared_good_moves_one_tick_in_the_direction_of_its_gap() {
        // Everything traded leaves almost nothing over: 100 sought against
        // 101 offered, 100 traded leaves 1 of 100, a share of 0.01. The
        // move is far under a tick, and rounds to one tick down.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            super::MarketGood { sought: 100.0, offered: 101.0, volume: 100.0, ..super::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        near(market.stored_amv(5).unwrap(), 0.999);
        // The same gap the other way rises one tick.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            super::MarketGood { sought: 101.0, offered: 100.0, volume: 100.0, ..super::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        near(market.stored_amv(5).unwrap(), 1.001);
        // Perfectly balanced holds where it is.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            super::MarketGood { sought: 100.0, offered: 100.0, volume: 100.0, ..super::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        near(market.stored_amv(5).unwrap(), 1.0);
    }

    /// [`flat`] with bids and asks on.
    fn dealing() -> Factuals {
        let mut factuals = flat();
        factuals.config.deal.enabled = true;
        factuals
    }

    #[test]
    fn damp_the_core_move_on_a_day_with_buyable_supply_and_no_trade() {
        // Short, 10 sought of 5 offered, nothing traded: the core rises 5%.
        // With buyable supply posted a quarter of that is kept: 1.0125.
        let short = |buyable: bool| {
            let mut market = Market::new(1);
            market.set_amv(5, 1.0);
            let mut row = super::MarketGood { sought: 10.0, offered: 5.0, ..super::MarketGood::new() };
            row.deal.buyable = buyable;
            market.goods.insert(5, row);
            market
        };
        let mut whole = short(false);
        whole.move_prices(&dealing());
        near(whole.stored_amv(5).unwrap(), 1.05);
        assert!(!whole.goods[&5].deal.damped);
        let mut damped = short(true);
        damped.move_prices(&dealing());
        near(damped.stored_amv(5).unwrap(), 1.0125);
        assert!(damped.goods[&5].deal.damped);
        // The share comes from the config, and 1 damps nothing.
        let mut factuals = dealing();
        factuals.config.market.no_trade_damp = 0.5;
        let mut half = short(true);
        half.move_prices(&factuals);
        near(half.stored_amv(5).unwrap(), 1.025);
        factuals.config.market.no_trade_damp = 1.0;
        let mut none = short(true);
        none.move_prices(&factuals);
        near(none.stored_amv(5).unwrap(), 1.05);
    }

    #[test]
    fn damp_a_fall_the_same_way_and_leave_a_day_that_traded_whole() {
        // 3 sought of 100 offered, unsold and nothing traded: the whole step
        // is the unsold fall; damped it is a quarter.
        let unsold_sought = |buyable: bool, volume: f64, sought: f64| {
            let mut market = Market::new(1);
            market.set_amv(5, 1.0);
            let mut row = super::MarketGood { sought, offered: 100.0, volume, ..super::MarketGood::new() };
            row.deal.buyable = buyable;
            market.goods.insert(5, row);
            market
        };
        let unsold = |buyable: bool, volume: f64| unsold_sought(buyable, volume, 3.0);
        let mut whole = unsold(false, 0.0);
        whole.move_prices(&dealing());
        let fall = 1.0 - whole.stored_amv(5).unwrap();
        assert!(fall > 0.0);
        let mut damped = unsold(true, 0.0);
        damped.move_prices(&dealing());
        near(1.0 - damped.stored_amv(5).unwrap(), fall * 0.25);
        // Nobody sought it: buyable supply and no buyer, so the whole fall.
        let mut no_buyer = unsold_sought(false, 0.0, 0.0);
        no_buyer.move_prices(&dealing());
        let mut nobody = unsold_sought(true, 0.0, 0.0);
        nobody.move_prices(&dealing());
        near(nobody.stored_amv(5).unwrap(), no_buyer.stored_amv(5).unwrap());
        assert!(nobody.stored_amv(5).unwrap() < 1.0);
        assert!(!nobody.goods[&5].deal.damped);
        // Something traded: the day is not a no-trade day, so no damping.
        let mut traded = unsold(true, 5.0);
        traded.goods.get_mut(&5).unwrap().sought = 5.0;
        traded.move_prices(&dealing());
        assert!(!traded.goods[&5].deal.damped);
        // A good that did not move was not damped.
        let mut still = Market::new(1);
        still.set_amv(5, 1.0);
        let mut row = super::MarketGood { sought: 5.0, offered: 5.0, ..super::MarketGood::new() };
        row.deal.buyable = true;
        still.goods.insert(5, row);
        still.move_prices(&dealing());
        near(still.stored_amv(5).unwrap(), 1.0);
        assert!(!still.goods[&5].deal.damped);
    }

    #[test]
    fn leave_the_move_whole_with_the_deal_layer_off() {
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = super::MarketGood { sought: 10.0, offered: 5.0, ..super::MarketGood::new() };
        row.deal.buyable = true;
        market.goods.insert(5, row);
        market.move_prices(&flat());
        near(market.stored_amv(5).unwrap(), 1.05);
    }

    #[test]
    fn mark_a_good_buyable_only_when_a_seller_posts_a_buy_step_of_it() {
        // Pop 1 posts 0.6 of bread, a crumb under the step of 1, and pop 2
        // posts 2 of cheese. Only cheese is buyable.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.set_amv(6, 1.0);
        let factuals = dealing();
        let mut pops = vec![crate::game::pop::Pop::new(1), crate::game::pop::Pop::new(2)];
        pops[0].property.insert(5, crate::game::pop_property::PopPRow::new(0.6));
        pops[1].property.insert(6, crate::game::pop_property::PopPRow::new(2.0));
        let mut rng = <rand::rngs::StdRng as rand::SeedableRng>::seed_from_u64(1);
        market.market_day(&factuals, &mut pops, &mut [], &mut rng);
        assert!(!market.goods[&5].deal.buyable);
        assert!(market.goods[&6].deal.buyable);
    }

    #[test]
    fn pull_the_price_toward_what_the_day_paid() {
        // A balanced ledger holds bread at 1. Ten loaves traded for 12, so
        // the pull is 0.4 of the 20% gap: 1.08.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = super::MarketGood { sought: 10.0, offered: 10.0, volume: 10.0, ..super::MarketGood::new() };
        row.deal.traded_value = 12.0;
        market.goods.insert(5, row);
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.08);
        near(market.goods[&5].deal.core_move, 0.0);
        near(market.goods[&5].deal.pull_move, 0.08);
        assert!(!market.goods[&5].deal.stand_in_used);
        // A wide gap is capped at a tenth of the price.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = super::MarketGood { sought: 10.0, offered: 10.0, volume: 10.0, ..super::MarketGood::new() };
        row.deal.traded_value = 30.0;
        market.goods.insert(5, row);
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.1);
    }

    #[test]
    fn pull_toward_the_middle_of_the_stand_in_bid_and_the_lowest_ask() {
        // Nothing traded or was asked for, so the core holds. Affordable
        // unmet buyers bid 1.10 and no ask stands, so the market price 1.00
        // stands in for it: 1.05, a pull of 0.4 of the 5%, which is 1.02.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = super::MarketGood::new();
        row.deal.stand_in_bid = Some(1.1);
        market.goods.insert(5, row);
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.02);
        assert!(market.goods[&5].deal.stand_in_used);
        assert_eq!(market.deal_stats.stand_in_goods, 1);
        // The lowest standing ask, 0.80 of two, makes it 0.95: the price falls.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = super::MarketGood::new();
        row.deal.stand_in_bid = Some(1.1);
        market.goods.insert(5, row);
        market.deal_asks.insert((crate::game::actor::Actor::Pop(1), 5), 0.8);
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), 5), 1.3);
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 0.98);
        // With no stand-in the pull is 0.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(5, super::MarketGood::new());
        market.move_prices(&dealing());
        near(market.stored_amv(5).unwrap(), 1.0);
        assert_eq!(market.deal_stats.stand_in_goods, 0);
    }

    #[test]
    fn apply_the_larger_of_the_core_and_the_pull_when_nothing_traded() {
        // Short with no trade: the core rises. A stand-in of 1.5 against
        // the market price 1.0 pulls 10%, at the cap. Only the larger of
        // the two moves the price.
        let short = || {
            let mut market = Market::new(1);
            market.set_amv(5, 1.0);
            let mut row = super::MarketGood { sought: 10.0, offered: 5.0, ..super::MarketGood::new() };
            row.deal.stand_in_bid = Some(1.5);
            market.goods.insert(5, row);
            market
        };
        let mut core_only = short();
        core_only.goods.get_mut(&5).unwrap().deal.stand_in_bid = None;
        core_only.move_prices(&dealing());
        let core = core_only.stored_amv(5).unwrap();
        assert!(core > 1.0);
        let mut both = short();
        both.move_prices(&dealing());
        let price = both.stored_amv(5).unwrap();
        near(price, core.max(1.1));
        assert!(price < core + 0.1 - 1e-6, "{price} stacked on {core}");
        // A day that traded still stacks the pull on the core.
        let mut traded = Market::new(1);
        traded.set_amv(5, 1.0);
        let mut row = super::MarketGood { sought: 12.0, offered: 10.0, volume: 10.0, ..super::MarketGood::new() };
        row.deal.traded_value = 12.0;
        traded.goods.insert(5, row);
        traded.move_prices(&dealing());
        let mut plain = Market::new(1);
        plain.set_amv(5, 1.0);
        plain.goods.insert(5, super::MarketGood { sought: 12.0, offered: 10.0, volume: 10.0, ..super::MarketGood::new() });
        plain.move_prices(&flat());
        near(traded.stored_amv(5).unwrap(), plain.stored_amv(5).unwrap() + 0.08);
    }

    #[test]
    fn not_pull_with_deals_off() {
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        let mut row = super::MarketGood { sought: 10.0, offered: 10.0, volume: 10.0, ..super::MarketGood::new() };
        row.deal.traded_value = 12.0;
        market.goods.insert(5, row);
        market.move_prices(&flat());
        near(market.stored_amv(5).unwrap(), 1.0);
    }

    #[test]
    fn a_good_that_did_not_trade_moves_at_full_speed() {
        // Nothing traded, or no weight on trade: the whole step.
        near(super::stability(8.0, 4.0, 0.0, 1.0), 1.0);
        near(super::stability(0.0, 5.0, 0.0, 1.0), 1.0);
        near(super::stability(0.0, 0.0, 0.0, 1.0), 1.0);
        near(super::stability(100.0, 120.0, 100.0, 0.0), 1.0);
        // Left over beyond the weighted trade is capped at the whole step.
        near(super::stability(100.0, 300.0, 10.0, 1.0), 1.0);
    }

    #[test]
    fn weigh_what_is_left_over_against_what_traded() {
        // 100 sought, 120 offered, 100 traded: 20 unsold, none unmet, so
        // 20 / (1 * 100) = 0.2.
        near(super::stability(100.0, 120.0, 100.0, 1.0), 0.2);
        // 100 sought, 80 offered, 80 traded: 20 unmet over 80.
        near(super::stability(100.0, 80.0, 80.0, 1.0), 0.25);
        // Both sides add: 30 unmet and 10 unsold over 70.
        near(super::stability(100.0, 80.0, 70.0, 1.0), 40.0 / 70.0);
        // A weight of 2 halves it.
        near(super::stability(100.0, 120.0, 100.0, 2.0), 0.1);
    }

    #[test]
    fn a_traded_good_slows_its_step_and_keeps_its_direction() {
        // 100 sought against 120 offered, 100 traded, every offer hard. The
        // full step is 0.10 * (-20/120) and it keeps 0.2, falling.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            super::MarketGood { sought: 100.0, offered: 120.0, volume: 100.0, ..super::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        let fell: f64 = 1.0 - 0.10 * (20.0 / 120.0) * 0.2;
        assert!(market.stored_amv(5).unwrap() < 1.0);
        near(market.stored_amv(5).unwrap(), (fell / 0.001_f64 + 1e-9).floor() * 0.001);
        // 120 sought against 100 offered, 100 traded: rises.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(
            5,
            super::MarketGood { sought: 120.0, offered: 100.0, volume: 100.0, ..super::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        let rose: f64 = 1.0 + 0.10 * (20.0 / 120.0) * 0.2;
        assert!(market.stored_amv(5).unwrap() > 1.0);
        near(market.stored_amv(5).unwrap(), (rose / 0.001_f64 - 1e-9).ceil() * 0.001);
    }

    #[test]
    fn keep_every_price_on_the_tick_grid_and_never_below_one_tick() {
        // Rounding is up for a rise and down for a fall.
        near(super::on_tick(1.0, 1.0004, 0.001), 1.001);
        near(super::on_tick(1.0, 0.9996, 0.001), 0.999);
        // On the grid already it stays, up or down.
        near(super::on_tick(1.0, 1.002, 0.001), 1.002);
        near(super::on_tick(1.0, 0.998, 0.001), 0.998);
        // A price that did not move goes to the nearest multiple.
        near(super::on_tick(1.00049, 1.00049, 0.001), 1.0);
        near(super::on_tick(1.00051, 1.00051, 0.001), 1.001);
        // Never under one tick, even for a fall or a tiny start.
        near(super::on_tick(0.0011, 0.0002, 0.001), 0.001);
        near(super::on_tick(0.0001, 0.0001, 0.001), 0.001);
        // No tick leaves the price alone.
        near(super::on_tick(1.0, 1.0004, 0.0), 1.0004);
        // A good that has not been priced opens on the grid, and a small
        // step off a low price is a whole tick, half of 0.002.
        let mut market = Market::new(1);
        market.set_amv(5, 0.002);
        market.goods.insert(
            5,
            super::MarketGood { sought: 10.0, offered: 20.0, volume: 10.0, ..super::MarketGood::new() },
        );
        market.move_prices(&cent_tick());
        near(market.stored_amv(5).unwrap(), 0.001);
    }

    #[test]
    fn a_shortage_moves_the_amv() {
        let mut market = Market::new(1);
        market.set_amv(5, 0.5);
        market.goods.insert(
            5,
            super::MarketGood {
                stock: 3.0,
                sought: 8.0,
                offered: 4.0,
                volume: 1.0,
                ..super::MarketGood::new()
            },
        );
        market.move_prices(&flat());

        // The whole clamped step lands on the one value.
        near(market.stored_amv(5).unwrap(), 0.525);
        near(market.price(5), 0.525);
        market.set_amv(1, 2.0);
        near(market.price(1), 2.0);
        near(market.price(5), 0.525);
        near(market.stored_amv(5).unwrap(), 0.525);

        let mut fresh = Market::new(2);
        fresh.goods.insert(
            6,
            super::MarketGood {
                sought: 8.0,
                offered: 4.0,
                volume: 1.0,
                ..super::MarketGood::new()
            },
        );
        fresh.move_prices(&flat());
        // A missing value starts at 1 and takes the whole step.
        near(fresh.stored_amv(6).unwrap(), 1.05);
        near(market.goods[&5].stock, 3.0);
        near(market.goods[&5].offered, 4.0);
    }

    #[test]
    fn a_small_gap_uses_the_configured_gain() {
        let mut market = Market::new(1);
        market.set_amv(5, 0.5);
        market.goods.insert(
            5,
            super::MarketGood {
                sought: 10.0,
                offered: 9.0,
                volume: 1.0,
                ..super::MarketGood::new()
            },
        );
        let mut factuals = flat();
        factuals.config.market.price_gain = 0.05;
        market.move_prices(&factuals);
        near(market.stored_amv(5).unwrap(), 0.5025);
    }

    #[test]
    fn leave_an_auctioned_good_alone_and_cost_what_it_feeds_at_a_unit_of_time() {
        // Good 6 is auctioned and sought with nothing offered. It opens no
        // value and keeps none. Good 8 is rented from it as capital, so its
        // cost counts good 6 at one unit of time: 4 units of 6 per 1 of 8,
        // and it opens at 4.4 whatever good 6 was bid.
        let mut market = Market::new(1);
        market.goods.insert(6, super::MarketGood { sought: 1.0, ..super::MarketGood::new() });
        market.goods.insert(8, super::MarketGood { sought: 5.0, offered: 1.0, ..super::MarketGood::new() });
        let mut factuals = flat();
        factuals.goods.insert(
            6,
            crate::game::good::Good {
                id: 6,
                name: "land".into(),
                class: None,
                decay_rate: 0.0,
                wear_rate: 0.0,
                decay_result: std::collections::HashMap::new(),
                mass: 0.0,
                volume: 0.0,
                tags: std::collections::HashSet::from([crate::game::good::GoodTag::Auctioned]),
                categories: vec![],
            },
        );
        factuals.processes.insert(
            1,
            Process::new(1, "rent", 0)
                .with_input(ProcessInput::new(6, 4.0, false, InputType::Capital, false))
                .with_output(ProcessOutput::new(8, 1.0, false)),
        );
        market.move_prices(&factuals);
        assert!(market.stored_amv(6).is_none());
        near(market.price(6), 1.0);
        near(market.stored_amv(8).unwrap(), 4.4);
        // A stored value on an auctioned good stays where it is.
        market.set_amv(6, 2.5);
        market.goods.get_mut(&6).unwrap().sought = 4.0;
        market.move_prices(&factuals);
        near(market.stored_amv(6).unwrap(), 2.5);
    }

    #[test]
    fn remember_a_price_that_falls_more_slowly_than_it_falls() {
        // Grain is offered and never sought, so its value of 1 falls 0.5%
        // a day. The first value written sets its recent price, and each day
        // after moves it a thirtieth of the way toward the new value.
        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(5, super::MarketGood { offered: 6.0, ..super::MarketGood::new() });
        let factuals = flat();
        market.move_prices(&factuals);
        let first = market.stored_amv(5).unwrap();
        near(market.goods[&5].recent_price, first);
        market.move_prices(&factuals);
        let second = market.stored_amv(5).unwrap();
        near(market.goods[&5].recent_price, first + (second - first) / 30.0);
        assert!(market.goods[&5].recent_price > second);
    }

    #[test]
    fn an_unpriced_good_opens_at_its_dearest_cost() {
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(8, 1.0 / 3.0);
        market.goods.insert(
            2,
            super::MarketGood {
                sought: 5.0,
                offered: 1.0,
                ..super::MarketGood::new()
            },
        );
        market.goods.insert(7, super::MarketGood::new());
        market.goods.insert(8, super::MarketGood::new());
        market.goods.insert(9, super::MarketGood::new());
        let mut factuals = flat();
        // 4 inputs at 0.5 is a unit cost of 2. The optional pile is not in the cost.
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        factuals.processes.insert(
            2,
            method(2, vec![input(1, 1.0, false), input(3, 100.0, true)], 2, 1.0),
        );
        factuals.processes.insert(3, method(3, vec![], 7, 1.0));
        factuals.processes.insert(4, method(4, vec![input(1, 1.0, false)], 6, 1.0));
        factuals.processes.insert(5, method(5, vec![input(1, 1.0, false)], 9, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 2.2);
        near(market.stored_amv(1).unwrap(), 0.5);
        near(market.stored_amv(8).unwrap(), 1.0 / 3.0);
        assert!(market.stored_amv(6).is_none());
        assert!(market.stored_amv(7).is_none());
        assert!(market.stored_amv(9).is_none());
    }

    #[test]
    fn a_price_holds_while_sought_sits_between_the_fall_floor_and_all_offered() {
        // Each good is offered 10, of which 6 are soft, so 4 are hard. The
        // fall floor is the hard units plus half the soft units, 7. Good 2
        // sold 8: above that floor and below all 10, so it holds. Good 3
        // sold 6, under the floor, and falls against 7, a seventh of the
        // gain. Good 4 sold 2 and falls the full 5%. Good 5 was sought 12
        // against all 10 and rises a sixth of the gain. Good 6 did not
        // trade and is sought 3, under the floor, so it falls by the unsold
        // fall times four sevenths. Good 7 did not trade and is sought 8,
        // above the floor, so it holds.
        let mut market = Market::new(1);
        for good in 2..=7 {
            market.set_amv(good, 1.0);
        }
        let row = |sought, volume| super::MarketGood { sought, offered: 10.0, soft_offered: 6.0, volume, ..super::MarketGood::new() };
        market.goods.insert(2, row(8.0, 8.0));
        market.goods.insert(3, row(6.0, 6.0));
        market.goods.insert(4, row(2.0, 2.0));
        market.goods.insert(5, row(12.0, 10.0));
        market.goods.insert(6, row(3.0, 0.0));
        market.goods.insert(7, row(8.0, 0.0));
        market.move_prices(&flat());
        near(market.stored_amv(2).unwrap(), 1.0);
        near(market.stored_amv(3).unwrap(), 1.0 - 0.10 * (1.0 / 7.0));
        near(market.stored_amv(4).unwrap(), 0.95);
        near(market.stored_amv(5).unwrap(), 1.0 + 0.10 * (2.0 / 12.0));
        near(market.stored_amv(6).unwrap(), 1.0 - 0.0125 * (4.0 / 7.0));
        near(market.stored_amv(7).unwrap(), 1.0);
    }

    #[test]
    fn a_zero_soft_fall_share_holds_until_sought_is_under_the_hard_offers() {
        // Offered 10, soft 6, hard 4. With soft_fall_share 0 the floor is
        // the hard units, so a sale of 6 holds. With the default share the
        // floor is 7 and the same sale falls against 7.
        let row = || super::MarketGood { sought: 6.0, offered: 10.0, soft_offered: 6.0, volume: 6.0, ..super::MarketGood::new() };
        let mut closed = Market::new(1);
        closed.set_amv(2, 1.0);
        closed.goods.insert(2, row());
        let mut factuals = flat();
        factuals.config.market.soft_fall_share = 0.0;
        closed.move_prices(&factuals);
        near(closed.stored_amv(2).unwrap(), 1.0);
        let mut open = Market::new(1);
        open.set_amv(2, 1.0);
        open.goods.insert(2, row());
        open.move_prices(&flat());
        near(open.stored_amv(2).unwrap(), 1.0 - 0.10 * (1.0 / 7.0));
    }

    #[test]
    fn a_modest_imbalance_moves_a_price_a_little_and_a_large_one_five_percent() {
        // A tenth more sought than offered moves 1%, a fifth 2%, and half
        // or more saturates at 5%, up and down alike.
        let mut market = Market::new(1);
        for good in 2..=6 {
            market.set_amv(good, 1.0);
        }
        let row = |sought, offered| super::MarketGood { sought, offered, volume: 1.0, ..super::MarketGood::new() };
        market.goods.insert(2, row(10.0, 9.0));
        market.goods.insert(3, row(10.0, 8.0));
        market.goods.insert(4, row(10.0, 5.0));
        market.goods.insert(5, row(100.0, 1.0));
        market.goods.insert(6, row(1.0, 100.0));
        market.move_prices(&flat());
        near(market.stored_amv(2).unwrap(), 1.01);
        near(market.stored_amv(3).unwrap(), 1.02);
        near(market.stored_amv(4).unwrap(), 1.05);
        near(market.stored_amv(5).unwrap(), 1.05);
        near(market.stored_amv(6).unwrap(), 0.95);
    }

    #[test]
    fn a_good_nobody_sold_rises_one_step_while_short() {
        // Good 2 costs 2 a unit and is short, so it takes one step, not the
        // cost. Good 4 is short and one step from its cap of 2.2. Good 6 is
        // short and already above its cap. Good 8 has no supply or demand and
        // holds.
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(2, 0.5);
        market.set_amv(4, 2.19);
        market.set_amv(6, 3.0);
        market.set_amv(8, 1.0);
        let short = super::MarketGood { sought: 5.0, offered: 0.0, ..super::MarketGood::new() };
        market.goods.insert(2, short.clone());
        market.goods.insert(4, short.clone());
        market.goods.insert(6, short);
        market.goods.insert(8, super::MarketGood::new());
        let mut factuals = flat();
        factuals.config.market.cap_lift_step = 0.0;
        for (id, good) in [(1, 2), (2, 4), (3, 6)] {
            factuals.processes.insert(id, method(id, vec![input(1, 4.0, false)], good, 1.0));
        }
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 0.525);
        near(market.stored_amv(4).unwrap(), 2.2);
        assert_eq!(market.stored_amv(6).unwrap(), 3.0);
        assert_eq!(market.stored_amv(8).unwrap(), 1.0);
    }

    #[test]
    fn a_good_offered_and_not_sought_falls_by_the_unsold_fall() {
        // Good 2 is offered with no demand, so it falls the whole 1.25%.
        // Good 3 has a quarter of its supply sought, so it falls
        // three quarters of that. Good 4 is sought more than offered and
        // rises instead. Good 5 holds when the unsold fall is 0.
        let mut market = Market::new(1);
        for good in [2, 3, 4, 5] {
            market.set_amv(good, 1.0);
        }
        let row = |sought, offered| super::MarketGood { sought, offered, ..super::MarketGood::new() };
        market.goods.insert(2, row(0.0, 8.0));
        market.goods.insert(3, row(2.0, 8.0));
        market.goods.insert(4, row(8.0, 2.0));
        let mut factuals = flat();
        market.move_prices(&factuals);
        near(market.stored_amv(2).unwrap(), 0.9875);
        near(market.stored_amv(3).unwrap(), 1.0 - 0.0125 * 0.75);
        near(market.stored_amv(4).unwrap(), 1.05);

        let mut market = Market::new(1);
        market.set_amv(5, 1.0);
        market.goods.insert(5, row(0.0, 8.0));
        factuals.config.market.unsold_fall = 0.0;
        market.move_prices(&factuals);
        assert_eq!(market.stored_amv(5).unwrap(), 1.0);
    }

    #[test]
    fn the_cost_margin_sets_where_a_price_opens_and_stops() {
        // Good 2 has no trade, so it opens at cost times 1.5, which is 3.
        // Good 4 traded, so the cost cap is off and it takes the step.
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(4, 2.99);
        market.goods.insert(2, super::MarketGood { sought: 5.0, ..super::MarketGood::new() });
        market.goods.insert(
            4,
            super::MarketGood { sought: 10.0, offered: 1.0, volume: 1.0, ..super::MarketGood::new() },
        );
        let mut factuals = flat();
        factuals.config.market.cap_lift_step = 0.0;
        factuals.config.market.cost_margin = 0.5;
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        factuals.processes.insert(2, method(2, vec![input(1, 4.0, false)], 4, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 3.0);
        near(market.stored_amv(4).unwrap(), 2.99 * 1.05);
    }

    #[test]
    fn a_short_good_lifts_its_stop_and_a_met_good_lets_it_fall() {
        // Good 2 costs 2 a unit and buyers got none of the 10 they sought, so
        // its lift rises a whole step of 0.05 and its stop is 2 * 1.15 = 2.3.
        // Good 4 got 5 of 10, so its lift rises half a step from 1.0, and
        // good 7 was met, so its lift falls 0.1 from 0.3.
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(2, 2.29);
        market.set_amv(4, 2.0);
        market.set_amv(7, 2.0);
        market.goods.insert(2, super::MarketGood { sought: 10.0, ..super::MarketGood::new() });
        market.goods.insert(
            4,
            super::MarketGood { sought: 10.0, offered: 5.0, volume: 5.0, cap_lift: 1.0, ..super::MarketGood::new() },
        );
        market.goods.insert(
            7,
            super::MarketGood { sought: 5.0, offered: 5.0, volume: 5.0, cap_lift: 0.3, ..super::MarketGood::new() },
        );
        let mut factuals = flat();
        factuals.config.market.cap_lift_step = 0.05;
        factuals.config.market.cap_lift_fall = 0.1;
        factuals.config.market.cap_lift_max = 10.0;
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        factuals.processes.insert(2, method(2, vec![input(1, 4.0, false)], 4, 1.0));
        factuals.processes.insert(3, method(3, vec![input(1, 4.0, false)], 7, 1.0));
        market.move_prices(&factuals);

        near(market.goods[&2].cap_lift, 0.05);
        near(market.goods[&4].cap_lift, 1.025);
        near(market.goods[&7].cap_lift, 0.2);
        near(market.stored_amv(2).unwrap(), 2.3);
    }

    #[test]
    fn the_lift_stops_at_its_most() {
        let mut market = Market::new(1);
        market.set_amv(2, 1.0);
        market.goods.insert(2, super::MarketGood { sought: 10.0, cap_lift: 0.99, ..super::MarketGood::new() });
        let mut factuals = flat();
        factuals.config.market.cap_lift_max = 1.0;
        market.move_prices(&factuals);

        near(market.goods[&2].cap_lift, 1.0);
    }

    #[test]
    fn a_short_traded_good_stops_rising_at_its_dearest_cost() {
        // All four traded, so the cost cap is off. Each short good takes
        // the step. Good 7 has a surplus and falls.
        let mut market = Market::new(1);
        market.set_amv(1, 0.5);
        market.set_amv(2, 2.18);
        market.set_amv(4, 3.0);
        market.set_amv(6, 5.0);
        market.set_amv(7, 2.0);
        let short = super::MarketGood { sought: 10.0, offered: 1.0, volume: 1.0, ..super::MarketGood::new() };
        market.goods.insert(2, short.clone());
        market.goods.insert(4, short.clone());
        market.goods.insert(6, short);
        market.goods.insert(
            7,
            super::MarketGood { sought: 1.0, offered: 10.0, volume: 1.0, ..super::MarketGood::new() },
        );
        let mut factuals = flat();
        factuals.config.market.cap_lift_step = 0.0;
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        factuals.processes.insert(2, method(2, vec![input(1, 4.0, false)], 4, 1.0));
        factuals.processes.insert(3, method(3, vec![input(1, 4.0, false)], 7, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 2.18 * 1.05);
        near(market.stored_amv(4).unwrap(), 3.0 * 1.05);
        near(market.stored_amv(6).unwrap(), 5.25);
        near(market.stored_amv(7).unwrap(), 1.9);
    }

    #[test]
    fn a_written_price_stays_at_least_a_thousandth() {
        let mut market = Market::new(1);
        // Good 2 sits under both its method and the floor. Good 5 has no method.
        // Good 3 traded and the surplus step would cross under the floor.
        market.set_amv(2, 0.0001);
        market.set_amv(3, 0.001);
        market.set_amv(5, 0.0004);
        market.goods.insert(2, super::MarketGood::new());
        market.goods.insert(
            3,
            super::MarketGood {
                sought: 0.0,
                offered: 10.0,
                volume: 1.0,
                ..super::MarketGood::new()
            },
        );
        market.goods.insert(5, super::MarketGood::new());
        let mut factuals = flat();
        // 0.0002 of an unpriced input makes one unit. With the margin that is 0.00022.
        factuals.processes.insert(1, method(1, vec![input(9, 0.0002, false)], 2, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 0.001);
        near(market.stored_amv(3).unwrap(), 0.001);
        near(market.stored_amv(5).unwrap(), 0.001);
    }

    #[test]
    fn supply_or_demand_opens_a_price() {
        let mut market = Market::new(1);
        // Good 8 already costs 10. Good 2 is demanded with no value. Good 6 is
        // offered and costs less than 1. Good 7 is demanded and no method
        // charges. Good 4 has neither. Time is demanded and stays unpriced.
        market.set_amv(8, 10.0);
        market.goods.insert(
            2,
            super::MarketGood {
                sought: 3.0,
                ..super::MarketGood::new()
            },
        );
        market.goods.insert(
            6,
            super::MarketGood {
                offered: 2.0,
                ..super::MarketGood::new()
            },
        );
        market.goods.insert(
            7,
            super::MarketGood {
                sought: 1.0,
                ..super::MarketGood::new()
            },
        );
        market.goods.insert(4, super::MarketGood::new());
        market.goods.insert(
            0,
            super::MarketGood {
                sought: 5.0,
                ..super::MarketGood::new()
            },
        );
        market.goods.insert(
            8,
            super::MarketGood {
                sought: 4.0,
                ..super::MarketGood::new()
            },
        );
        let mut factuals = flat();
        // 4 of good 1 at the missing value of 1 is a unit cost of 4.
        factuals.processes.insert(1, method(1, vec![input(1, 4.0, false)], 2, 1.0));
        // Half a unit of an unpriced input is a unit cost of 0.5.
        factuals.processes.insert(2, method(2, vec![input(9, 0.5, false)], 6, 1.0));
        factuals.processes.insert(3, method(3, vec![input(1, 2.0, false)], 8, 1.0));
        market.move_prices(&factuals);

        near(market.stored_amv(2).unwrap(), 4.4);
        near(market.stored_amv(6).unwrap(), 0.55);
        near(market.stored_amv(7).unwrap(), 1.0);
        assert_eq!(market.stored_amv(8).unwrap(), 10.0);
        assert!(market.stored_amv(4).is_none());
        assert!(market.stored_amv(0).is_none());

        // An offered good nobody bought then falls by the unsold step.
        market.move_prices(&factuals);
        near(market.stored_amv(6).unwrap(), 0.55 * 0.9875);
    }

    #[test]
    fn anchoring_counts_prices_in_the_principal() {
        // Gold takes 5 time and opens at 5.5. A coin takes 8 time and a
        // gold, 13.5, and is worth 14.85 time. So time is 1/14.85 coin.
        use crate::game::good::TIME;
        let mut factuals = flat();
        factuals.processes.insert(1, method(1, vec![input(TIME, 5.0, false)], 4, 1.0));
        factuals.processes.insert(
            2,
            method(2, vec![input(TIME, 8.0, false), input(4, 1.0, false)], 45, 1.0),
        );
        let mut market = Market::new(1);
        market.currencies.push(45);
        market.set_amv(7, 2.97);
        market.anchor_prices(&factuals);
        near(market.time_price, 1.0 / 14.85);
        near(market.price(45), 1.0);
        near(market.stored_amv(45).unwrap(), 1.0);
        near(market.price(TIME), 1.0 / 14.85);
        near(market.price(7), 0.2);
        near(market.price(9), 1.0 / 14.85);
        // A second call leaves the anchored prices alone.
        market.anchor_prices(&factuals);
        near(market.time_price, 1.0 / 14.85);
        near(market.price(7), 0.2);
    }

    #[test]
    fn a_principal_nothing_makes_leaves_time_at_one() {
        let mut market = Market::new(1);
        market.currencies.push(45);
        market.anchor_prices(&flat());
        near(market.time_price, 1.0);
        near(market.stored_amv(45).unwrap(), 1.0);
    }

    #[test]
    fn weight_the_core_move_and_turn_it_off_at_zero() {
        let mut market = Market::new(1);
        let row = super::MarketGood { sought: 8.0, offered: 4.0, volume: 1.0, ..super::MarketGood::new() };
        market.set_amv(5, 1.0);
        market.goods.insert(5, row.clone());
        market.move_prices(&flat());
        let full = market.price(5);
        assert!(full > 1.0);
        // Half the weight is half the move; 0 holds the price.
        let mut half = flat();
        half.config.market.core_weight = 0.5;
        market.set_amv(5, 1.0);
        market.move_prices(&half);
        near(market.price(5), 1.0 + (full - 1.0) * 0.5);
        let mut off = flat();
        off.config.market.core_weight = 0.0;
        market.set_amv(5, 1.0);
        market.move_prices(&off);
        near(market.price(5), 1.0);
        // The same on the way down.
        market.goods.insert(5, super::MarketGood { sought: 2.0, offered: 8.0, volume: 1.0, ..super::MarketGood::new() });
        market.set_amv(5, 1.0);
        market.move_prices(&off);
        near(market.price(5), 1.0);
    }

    #[test]
    fn the_principal_does_not_move() {
        let mut market = Market::new(1);
        market.currencies.push(45);
        market.set_amv(45, 1.0);
        market.goods.insert(
            45,
            super::MarketGood {
                sought: 8.0,
                offered: 4.0,
                volume: 1.0,
                ..super::MarketGood::new()
            },
        );
        market.move_prices(&flat());
        near(market.stored_amv(45).unwrap(), 1.0);
        near(market.price(45), 1.0);
    }
}

#[cfg(test)]
mod settle_deals_should {
    use std::collections::HashMap;

    use super::Market;
    use crate::game::actor::Actor;
    use crate::game::deal::{BuyerOutcome, DealDay};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, ProductionLine};
    use crate::game::pop::{Pop, SellOffer};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    const BREAD: usize = 5;
    const WHEAT: usize = 6;
    const YEAST: usize = 7;

    /// A bakery whose run takes one wheat and one yeast, both at a price of 1,
    /// and makes `made` bread at a price of 1: a cost of 2 and a revenue of `made`.
    fn bakery(made: f64) -> (Factuals, Market, Vec<Firm>) {
        let mut factuals = dealing();
        factuals.processes.insert(
            1,
            Process::new(1, "bake", 0)
                .with_input(ProcessInput::new(WHEAT, 1.0, false, InputType::Destroyed, false))
                .with_input(ProcessInput::new(YEAST, 1.0, false, InputType::Consumed, false))
                .with_output(ProcessOutput::new(BREAD, made, false)),
        );
        let mut market = Market::new(1);
        for good in [BREAD, WHEAT, YEAST] {
            market.set_amv(good, 1.0);
        }
        let mut firm = Firm::new(1, "bakery".to_string());
        firm.production_line.push(ProductionLine {
            process: 1,
            target: None,
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.deal.bid.insert(WHEAT, 0.0);
        (factuals, market, vec![firm])
    }

    fn no_seller(firm: usize, good: usize) -> DealDay {
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Firm(firm), good), BuyerOutcome { no_seller: true, ..Default::default() });
        day
    }

    #[test]
    fn lift_a_firm_raise_for_an_input_of_a_line_with_margin() {
        // Cost 2, revenue 3: a margin share of a third. The firm that found
        // no seller raises 0.075 * (1 + 0.5 / 3) = 0.0875, not 0.075.
        let (factuals, market, mut firms) = bakery(3.0);
        let stats = market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.075 * (1.0 + 0.5 / 3.0));
        assert_eq!((stats.firm_raises, stats.margined, stats.boosted, stats.capped), (1, 1, 1, 0));
        // At full margin the step is 1.5 times the most: revenue far over cost.
        let (factuals, market, mut firms) = bakery(1000.0);
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.075 * (1.0 + 0.5 * (1.0 - 2.0 / 1000.0)));
        // A boost of 0 raises as a pop does.
        let (mut factuals, market, mut firms) = bakery(3.0);
        factuals.config.deal.margin_boost = 0.0;
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.075);
    }

    #[test]
    fn leave_a_pop_and_a_firm_with_a_thin_line_raising_as_before() {
        // Revenue 2.05 over a cost of 2 is a margin share of 2.4%, under the
        // 5% thin mark: no boost, no cap.
        let (factuals, market, mut firms) = bakery(2.05);
        firms[0].deal.bid.insert(WHEAT, 0.40);
        let stats = market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.475);
        assert_eq!((stats.firm_raises, stats.margined, stats.boosted, stats.capped), (1, 0, 0, 0));
        // A line that loses money is thin too.
        let (factuals, market, mut firms) = bakery(1.0);
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.075);
        // A pop raising by the same outcome gets no boost even when a firm would.
        let (factuals, market, _) = bakery(3.0);
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.bid.insert(WHEAT, 0.0);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), WHEAT), BuyerOutcome { no_seller: true, ..Default::default() });
        let stats = market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&WHEAT], 0.075);
        assert_eq!(stats.firm_raises, 0);
        // A firm buying a good none of its lines use gets no boost either.
        let (factuals, market, mut firms) = bakery(3.0);
        firms[0].deal.bid.insert(BREAD + 10, 0.0);
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, BREAD + 10));
        near(firms[0].deal.bid[&(BREAD + 10)], 0.075);
    }

    #[test]
    fn stop_a_firm_bid_where_the_line_would_keep_half_its_margin() {
        // Cost 2, revenue 3: the line may pay (1 - 0.5) * 1 / 2 = 25% over
        // the market price for each input and still keep half of its margin.
        let (factuals, market, mut firms) = bakery(3.0);
        // 0.22 and a 0.0875 step is 0.3075: held at the cap, 0.25.
        firms[0].deal.bid.insert(WHEAT, 0.22);
        let stats = market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.25);
        assert_eq!((stats.margined, stats.boosted, stats.capped), (1, 1, 1));
        // At the cap, the bid holds.
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.25);
        // Already past the cap, it holds where it is, and is not pushed down.
        firms[0].deal.bid.insert(WHEAT, 0.40);
        let stats = market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.40);
        assert_eq!(stats.capped, 1);
        // The yeast has the same cap: every input is allowed the same factor.
        firms[0].deal.bid.insert(YEAST, 0.24);
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, YEAST));
        near(firms[0].deal.bid[&YEAST], 0.25);
        // The share kept is config: keeping all of it leaves no room to raise.
        let (mut factuals, market, mut firms) = bakery(3.0);
        factuals.config.deal.margin_keep = 1.0;
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.0);
    }

    #[test]
    fn size_a_firm_refusal_raise_by_the_gap_under_the_lifted_top() {
        let (factuals, market, mut firms) = bakery(3.0);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Firm(1), WHEAT), BuyerOutcome { raise: true, gap: Some(0.02), ..Default::default() });
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &day);
        near(firms[0].deal.bid[&WHEAT], 0.03);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Firm(1), WHEAT), BuyerOutcome { raise: true, gap: Some(0.30), ..Default::default() });
        firms[0].deal.bid.insert(WHEAT, 0.0);
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &day);
        near(firms[0].deal.bid[&WHEAT], 0.075 * (1.0 + 0.5 / 3.0));
    }

    #[test]
    fn take_the_best_margin_of_the_lines_that_use_an_input() {
        // A second line uses wheat too and makes five bread for the same
        // cost: its share, 60%, is the larger.
        let (mut factuals, market, mut firms) = bakery(3.0);
        factuals.processes.insert(
            2,
            Process::new(2, "feast", 0)
                .with_input(ProcessInput::new(WHEAT, 1.0, false, InputType::Destroyed, false))
                .with_input(ProcessInput::new(YEAST, 1.0, false, InputType::Consumed, false))
                .with_output(ProcessOutput::new(BREAD, 5.0, false)),
        );
        firms[0].production_line.push(ProductionLine {
            process: 2,
            target: None,
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        market.settle_deals(&factuals, &mut [], &mut firms, &HashMap::new(), &[], &no_seller(1, WHEAT));
        near(firms[0].deal.bid[&WHEAT], 0.075 * (1.0 + 0.5 * 0.6));
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn dealing() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.deal.enabled = true;
        // The steps are checked alone; the daily reversion has its own tests.
        factuals
    }

    /// A day in which `units` of `good` traded for `value` in all.
    fn traded(good: usize, units: f64, value: f64) -> DealDay {
        let mut day = DealDay::default();
        day.note_trade(good, units, value / units);
        day
    }

    /// Two pops and a firm with differentials on bread and wheat, at a price
    /// of 1 on a 0.001 grid.
    fn recentering() -> (Factuals, Market, Vec<Pop>, Vec<Firm>) {
        let mut factuals = dealing();
        factuals.config.market.price_tick = 0.001;
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.set_amv(WHEAT, 1.0);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.bid.insert(BREAD, 0.02);
        pops[0].deal.ask.insert(BREAD, -0.03);
        pops[1].deal.bid.insert(BREAD, -0.2);
        pops[1].deal.ask.insert(WHEAT, 0.1);
        let mut firms = vec![Firm::new(1, "bakery".to_string())];
        firms[0].deal.bid.insert(BREAD, 0.4);
        firms[0].deal.ask.insert(BREAD, 0.0);
        (factuals, market, pops, firms)
    }

    #[test]
    fn recenter_the_core_price_without_moving_an_effective_price() {
        // 10 loaves cleared for 11: a premium of 10%. The price goes to 1.1,
        // and every differential falls so core * (1 + d) holds.
        let (factuals, mut market, mut pops, mut firms) = recentering();
        let before = [1.02, 0.97, 0.8, 1.4, 1.0];
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 11.0));
        near(market.price(BREAD), 1.1);
        let after = [
            pops[0].deal.bid[&BREAD],
            pops[0].deal.ask[&BREAD],
            pops[1].deal.bid[&BREAD],
            firms[0].deal.bid[&BREAD],
            firms[0].deal.ask[&BREAD],
        ];
        for (before, after) in before.iter().zip(after) {
            near(1.1 * (1.0 + after), *before);
        }
        near(market.goods[&BREAD].deal.premium, 0.1);
        near(market.goods[&BREAD].deal.recentered, 0.1);
        // A good that did not trade keeps its price and its differentials.
        near(market.price(WHEAT), 1.0);
        near(pops[1].deal.ask[&WHEAT], 0.1);
        // A premium under 0 recenters down the same way.
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 10.89));
        near(market.price(BREAD), 1.1 * 0.99);
        near(1.1 * 0.99 * (1.0 + pops[0].deal.bid[&BREAD]), 1.02);
    }

    #[test]
    fn recenter_by_the_rate_and_leave_the_effective_price_alone() {
        let (mut factuals, mut market, mut pops, mut firms) = recentering();
        factuals.config.deal.recenter_rate = 0.5;
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 11.0));
        near(market.price(BREAD), 1.05);
        near(1.05 * (1.0 + pops[0].deal.bid[&BREAD]), 1.02);
        near(market.goods[&BREAD].deal.recentered, 0.05);
    }

    #[test]
    fn leave_prices_alone_with_recentering_off_or_no_trade() {
        let (mut factuals, mut market, mut pops, mut firms) = recentering();
        factuals.config.deal.recenter_rate = 0.0;
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 11.0));
        near(market.price(BREAD), 1.0);
        near(pops[0].deal.bid[&BREAD], 0.02);
        near(firms[0].deal.bid[&BREAD], 0.4);
        // On, a day with no trade and one with no units do not recenter.
        factuals.config.deal.recenter_rate = 1.0;
        market.recenter(&factuals, &mut pops, &mut firms, &DealDay::default());
        let mut empty = DealDay::default();
        empty.traded_value.insert(BREAD, 5.0);
        market.recenter(&factuals, &mut pops, &mut firms, &empty);
        near(market.price(BREAD), 1.0);
        near(pops[0].deal.bid[&BREAD], 0.02);
        // A day that traded at the price has no shift either.
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 10.0));
        near(market.price(BREAD), 1.0);
        near(market.goods[&BREAD].deal.recentered, 0.0);
        // With the deal layer off nothing recenters.
        factuals.config.deal.enabled = false;
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 11.0));
        near(market.price(BREAD), 1.0);
    }

    #[test]
    fn recenter_to_the_nearest_tick_and_not_for_the_principal() {
        // A premium of 0.4% on a grid of 1% rounds back to the price, so no
        // differential moves; 0.6% rounds up to a whole tick, and the
        // differentials follow the tick, not the premium.
        let (mut factuals, mut market, mut pops, mut firms) = recentering();
        factuals.config.market.price_tick = 0.01;
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 10.04));
        near(market.price(BREAD), 1.0);
        near(pops[0].deal.bid[&BREAD], 0.02);
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 10.06));
        near(market.price(BREAD), 1.01);
        near(1.01 * (1.0 + pops[0].deal.bid[&BREAD]), 1.02);
        // The principal never recenters.
        market.currencies.push(45);
        market.set_amv(45, 1.0);
        market.recenter(&factuals, &mut pops, &mut firms, &traded(45, 10.0, 12.0));
        near(market.price(45), 1.0);
    }

    #[test]
    fn hold_every_differential_in_the_band_when_recentering() {
        // A firm bid at 0.4 against a fall of 20% would be 1.4 / 0.8 - 1 = 0.75.
        let (factuals, mut market, mut pops, mut firms) = recentering();
        market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, 8.0));
        near(market.price(BREAD), 0.8);
        near(firms[0].deal.bid[&BREAD], 0.5);
        near(pops[1].deal.bid[&BREAD], 0.0);
        // However the days swing, no bid or ask goes past plus or minus the band.
        for day in 0..200 {
            let value = if day % 2 == 0 { 14.0 } else { 7.0 };
            market.recenter(&factuals, &mut pops, &mut firms, &traded(BREAD, 10.0, value * market.price(BREAD)));
            let books = pops.iter().map(|pop| &pop.deal).chain(firms.iter().map(|firm| &firm.deal));
            for book in books {
                for diff in book.bid.values().chain(book.ask.values()) {
                    assert!(diff.abs() <= 0.5 + 1e-12, "{diff}");
                }
            }
        }
    }

    #[test]
    fn raise_a_sold_out_ask_and_lower_a_turned_down_one() {
        // Pop 1 sold all five loaves; pop 2 has three of five left.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 0.95);
        market.deal_asks.insert((Actor::Pop(2), BREAD), 0.95);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        for pop in pops.iter_mut() {
            pop.deal.ask.insert(BREAD, -0.05);
        }
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 5.0), ((Actor::Pop(2), BREAD), 5.0)]);
        // Pop 2 was turned down once.
        let offers = vec![SellOffer { seller: Actor::Pop(2), good: BREAD, amount: 3.0 }];
        let mut day = DealDay::default();
        day.refused.insert((Actor::Pop(2), BREAD));
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        // Sold out raises the most, `deal.step_max`; a refusal with no gap on
        // record lowers one step.
        near(pops[0].deal.ask[&BREAD], -0.05 + factuals.config.deal.step_max);
        near(pops[1].deal.ask[&BREAD], -0.06);
    }

    #[test]
    fn raise_a_sold_out_ask_by_the_most_a_failed_meeting_moves() {
        // Pop 1 sold all five loaves. The rise is `deal.step_max`, 7.5%, the
        // same size as the largest fall of a turned-down ask.
        let mut factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 0.95);
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.ask.insert(BREAD, -0.05);
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 5.0)]);
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &[], &DealDay::default());
        near(pops[0].deal.ask[&BREAD], -0.05 + 0.075);
        // The most is config.
        factuals.config.deal.step_max = 0.10;
        pops[0].deal.ask.insert(BREAD, 0.0);
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &[], &DealDay::default());
        near(pops[0].deal.ask[&BREAD], 0.10);
        // The hard band holds the rise at 0.5.
        pops[0].deal.ask.insert(BREAD, 0.46);
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &[], &DealDay::default());
        near(pops[0].deal.ask[&BREAD], 0.5);
        // A seller that sold part of its offer and was never turned down holds.
        let offers = vec![SellOffer { seller: Actor::Pop(1), good: BREAD, amount: 3.0 }];
        pops[0].deal.ask.insert(BREAD, 0.0);
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &DealDay::default());
        near(pops[0].deal.ask[&BREAD], 0.0);
    }

    #[test]
    fn hold_an_unsold_ask_no_buyer_turned_down() {
        // Half a loaf posted and still there is unsold, not sold out.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 0.95);
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.ask.insert(BREAD, -0.05);
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 0.5)]);
        let offers = vec![SellOffer { seller: Actor::Pop(1), good: BREAD, amount: 0.5 }];
        // No buyer turned it down and bread did not trade: the ask holds.
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &DealDay::default());
        near(pops[0].deal.ask[&BREAD], -0.05);
        // Turned down by a buyer, it falls a step.
        let mut day = DealDay::default();
        day.refused.insert((Actor::Pop(1), BREAD));
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        near(pops[0].deal.ask[&BREAD], -0.06);
    }

    #[test]
    fn raise_an_unmet_bid_and_leave_a_filled_one_where_it_is() {
        let factuals = dealing();
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1), Pop::new(2), Pop::new(3)];
        for pop in pops.iter_mut() {
            pop.deal.bid.insert(BREAD, 0.05);
        }
        let mut day = DealDay::default();
        // Pop 1 was priced out with no gap on record: a step.
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { raise: true, ..Default::default() });
        // Pop 2 got all it wanted at fair meetings: it takes nothing back.
        day.outcomes.insert((Actor::Pop(2), BREAD), BuyerOutcome::default());
        // Pop 3 raised and was also overbid at another meeting: it only raises.
        day.outcomes.insert((Actor::Pop(3), BREAD), BuyerOutcome { raise: true, overbid: Some(0.2), ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.06);
        near(pops[1].deal.bid[&BREAD], 0.05);
        near(pops[2].deal.bid[&BREAD], 0.06);
    }

    #[test]
    fn lower_the_bid_of_a_buyer_that_struck_a_meeting_far_under_it() {
        let mut factuals = dealing();
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.bid.insert(BREAD, 0.30);
        let mut day = DealDay::default();
        // The ask was 3% under the bid: the cut is that gap.
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { overbid: Some(0.03), ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.27);
        // A gap over `deal.step_max` cuts the most, 7.5%.
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { overbid: Some(0.40), ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.195);
        factuals.config.deal.step_max = 0.5;
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], -0.205);
        // A day with no outcome moves nothing, and no reversion is on by default.
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &DealDay::default());
        near(pops[0].deal.bid[&BREAD], -0.205);
    }

    #[test]
    fn raise_the_bid_of_a_buyer_that_found_no_seller_by_the_most() {
        let factuals = dealing();
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.bid.insert(BREAD, 0.0);
        pops[1].deal.bid.insert(BREAD, 0.0);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { no_seller: true, ..Default::default() });
        day.outcomes.insert((Actor::Pop(2), BREAD), BuyerOutcome { raise: true, gap: Some(0.02), ..Default::default() });
        // Pop 3 found no seller on one take, bought on another: no raise.
        pops.push(Pop::new(3));
        pops[2].deal.bid.insert(BREAD, 0.0);
        day.outcomes.insert((Actor::Pop(3), BREAD), BuyerOutcome { no_seller: true, bought: true, ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.075);
        near(pops[1].deal.bid[&BREAD], 0.03);
        near(pops[2].deal.bid[&BREAD], 0.0);
    }

    #[test]
    fn hold_a_step_at_the_hard_band() {
        // At 0.6, a tenth past the band of 0.5, a raise lands on the band
        // and a cut of a step lands on it too.
        let factuals = dealing();
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.bid.insert(BREAD, 0.6);
        pops[1].deal.bid.insert(BREAD, 0.6);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { raise: true, ..Default::default() });
        day.outcomes.insert((Actor::Pop(2), BREAD), BuyerOutcome { overbid: Some(0.01), ..Default::default() });
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.5);
        near(pops[1].deal.bid[&BREAD], 0.5);
    }

    #[test]
    fn leave_a_filled_bid_and_raise_a_sold_out_ask_a_step() {
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(2), BREAD), 0.95);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.bid.insert(BREAD, 0.05);
        pops[1].deal.ask.insert(BREAD, -0.05);
        let posted = HashMap::from([((Actor::Pop(2), BREAD), 5.0)]);
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome::default());
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.05);
        near(pops[1].deal.ask[&BREAD] + 0.05, factuals.config.deal.step_max);
    }

    #[test]
    fn pull_every_differential_back_a_share_each_day_and_hold_the_band() {
        let mut factuals = dealing();
        factuals.config.deal.reversion_rate = 0.02;
        let market = Market::new(1);
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.bid.insert(BREAD, 0.10);
        pops[0].deal.bid.insert(BREAD + 1, -0.20);
        pops[0].deal.ask.insert(BREAD, 0.9);
        pops[0].deal.ask.insert(BREAD + 1, -2.0);
        let mut firms = vec![crate::game::firm::Firm::new(1, "bakery".to_string())];
        firms[0].deal.ask.insert(BREAD, -0.30);
        firms[0].deal.bid.insert(BREAD, 0.0);
        // No outcome today: untouched entries still revert.
        market.settle_deals(&factuals, &mut pops, &mut firms, &HashMap::new(), &[], &DealDay::default());
        near(pops[0].deal.bid[&BREAD], 0.098);
        near(pops[0].deal.bid[&(BREAD + 1)], -0.196);
        near(pops[0].deal.ask[&BREAD], 0.5);
        near(pops[0].deal.ask[&(BREAD + 1)], -0.5);
        near(firms[0].deal.ask[&BREAD], -0.294);
        near(firms[0].deal.bid[&BREAD], 0.0);
        // A step that day reverts too: 0.10 + 0.01 then 2% off.
        let mut day = DealDay::default();
        day.outcomes.insert((Actor::Pop(1), BREAD), BuyerOutcome { raise: true, ..Default::default() });
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.bid.insert(BREAD, 0.10);
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &day);
        near(pops[0].deal.bid[&BREAD], 0.11 * 0.98);
        // A rate of 0 leaves them be, band edge and all.
        factuals.config.deal.reversion_rate = 0.0;
        let mut pops = vec![Pop::new(1)];
        pops[0].deal.bid.insert(BREAD, 0.7);
        market.settle_deals(&factuals, &mut pops, &mut [], &HashMap::new(), &[], &DealDay::default());
        near(pops[0].deal.bid[&BREAD], 0.7);
    }

    #[test]
    fn size_a_refusal_by_the_gap_and_a_step_up_to_the_most() {
        // Pop 1 asks 1.04 over a market price of 1 and was refused by a bid
        // 4% under it: its ask falls the gap and a step, 5%. Pop 2's gap is
        // 1%: 2%. Pop 3's gap is 20%: the most, 7.5%. Buyer 4 was priced out
        // by a 3% gap and raises 4%; buyer 5 by a 9% gap and raises 7.5%.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        let mut pops = vec![Pop::new(1), Pop::new(2), Pop::new(3), Pop::new(4), Pop::new(5)];
        let mut posted = HashMap::new();
        let mut offers = Vec::new();
        let mut day = DealDay::default();
        for (id, gap) in [(1usize, 0.04), (2, 0.01), (3, 0.20)] {
            market.deal_asks.insert((Actor::Pop(id), BREAD), 1.0 + gap);
            pops[id - 1].deal.ask.insert(BREAD, gap);
            posted.insert((Actor::Pop(id), BREAD), 5.0);
            offers.push(SellOffer { seller: Actor::Pop(id), good: BREAD, amount: 5.0 });
            day.refused.insert((Actor::Pop(id), BREAD));
            day.note_refusal(Actor::Pop(10), Actor::Pop(id), BREAD, gap);
        }
        for (id, gap) in [(4usize, 0.03), (5, 0.09)] {
            pops[id - 1].deal.bid.insert(BREAD, 0.0);
            day.outcomes.insert((Actor::Pop(id), BREAD), BuyerOutcome { raise: true, gap: Some(gap), ..Default::default() });
        }
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        near(pops[0].deal.ask[&BREAD], 0.04 - 0.05);
        near(pops[1].deal.ask[&BREAD], 0.01 - 0.02);
        near(pops[2].deal.ask[&BREAD], 0.20 - 0.075);
        near(pops[3].deal.bid[&BREAD], 0.04);
        near(pops[4].deal.bid[&BREAD], 0.075);
    }

    #[test]
    fn leave_a_refused_pair_a_small_gap_apart_meeting_the_next_day() {
        // An ask of 1.03 turned down a bid of 1.00. The ask falls 4% and the
        // bid rises 4%: the bid clears the ask with room to spare.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 1.03);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.ask.insert(BREAD, 0.03);
        pops[1].deal.bid.insert(BREAD, 0.0);
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 5.0)]);
        let offers = vec![SellOffer { seller: Actor::Pop(1), good: BREAD, amount: 5.0 }];
        let mut day = DealDay::default();
        day.refused.insert((Actor::Pop(1), BREAD));
        day.note_refusal(Actor::Pop(2), Actor::Pop(1), BREAD, 0.03);
        day.outcomes.entry((Actor::Pop(2), BREAD)).or_default().raise = true;
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &day);
        let tick = 0.001;
        let ask = crate::game::deal::ask_price(1.0, pops[0].deal.ask[&BREAD], tick);
        let bid = crate::game::deal::bid_price(1.0, pops[1].deal.bid[&BREAD], 0.0, tick);
        assert!(bid > ask, "{bid} not over {ask}");
    }

    #[test]
    fn count_a_crumb_left_after_a_sale_as_sold_out_and_a_crumb_posted_as_unsold() {
        // A step of 1: pop 1 sold 2.5 of 3 and 0.5 is left, a crumb, so its
        // ask rises. Pop 2 posted 0.5 and sold none, so its ask holds.
        let factuals = dealing();
        let mut market = Market::new(1);
        market.set_amv(BREAD, 1.0);
        market.deal_asks.insert((Actor::Pop(1), BREAD), 1.0);
        market.deal_asks.insert((Actor::Pop(2), BREAD), 1.0);
        let mut pops = vec![Pop::new(1), Pop::new(2)];
        pops[0].deal.ask.insert(BREAD, 0.0);
        pops[1].deal.ask.insert(BREAD, 0.0);
        let posted = HashMap::from([((Actor::Pop(1), BREAD), 3.0), ((Actor::Pop(2), BREAD), 0.5)]);
        let offers = vec![
            SellOffer { seller: Actor::Pop(1), good: BREAD, amount: 0.5 },
            SellOffer { seller: Actor::Pop(2), good: BREAD, amount: 0.5 },
        ];
        market.settle_deals(&factuals, &mut pops, &mut [], &posted, &offers, &DealDay::default());
        near(pops[0].deal.ask[&BREAD], 0.075);
        near(pops[1].deal.ask[&BREAD], 0.0);
    }
}

#[cfg(test)]
mod ownership_should {
    use super::{Market, OwnershipSubject};
    use crate::game::actor::Actor;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn a_new_market_has_no_owners() {
        let market = Market::new(1);
        let firm = OwnershipSubject::Firm(1);
        assert!(!market.is_owned(firm));
        near(market.issued_ownership(firm), 0.0);
        near(market.ownership_of(firm, Actor::Pop(30)), 0.0);
    }

    #[test]
    fn issuing_records_the_pop_and_a_second_grant_adds() {
        let mut market = Market::new(1);
        let firm = OwnershipSubject::Firm(1);
        market.issue_ownership(firm, 30, 0.25);
        market.issue_ownership(firm, 4, 0.5);
        market.issue_ownership(firm, 30, 0.25);
        assert!(market.is_owned(firm));
        near(market.ownership_of(firm, Actor::Pop(30)), 0.5);
        near(market.ownership_of(firm, Actor::Pop(4)), 0.5);
        near(market.ownership_of(firm, Actor::Firm(1)), 0.0);
        near(market.issued_ownership(firm), 1.0);
    }

    #[test]
    fn a_transfer_moves_the_part_and_another_firm_stays_separate() {
        let mut market = Market::new(1);
        let firm = OwnershipSubject::Firm(1);
        let other = OwnershipSubject::Firm(7);
        market.issue_ownership(firm, 30, 1.0);
        market.issue_ownership(other, 2, 1.0);
        market.transfer_ownership(firm, 30, 8, 0.25);
        near(market.ownership_of(firm, Actor::Pop(30)), 0.75);
        near(market.ownership_of(firm, Actor::Pop(8)), 0.25);
        near(market.issued_ownership(firm), 1.0);
        near(market.ownership_of(other, Actor::Pop(2)), 1.0);
        near(market.issued_ownership(other), 1.0);
        assert!(!market.is_owned(OwnershipSubject::Firm(8)));
    }
}

#[cfg(test)]
mod pay_should {
    use std::collections::{HashMap, HashSet};

    use super::{Market, OwnershipSubject};
    use crate::game::actor::Actor;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow, ProductionLine};
    use crate::game::good::Good;
    use crate::game::pop::{Pop, SellOffer};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    const COIN: usize = 45;
    const TOOL: usize = 9;
    const GRAIN: usize = 1;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn held(firm: &Firm, good: usize) -> f64 {
        firm.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    fn purse(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    /// Pop `id` with one basic desire for `amount` of `good` a day.
    fn owner(id: usize, good: usize, amount: f64) -> Pop {
        let mut pop = Pop::new(id);
        pop.desires[0].push(Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(good, DesireTargetType::Consume, 1.0)],
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 1.0,
        });
        pop
    }

    /// A firm holding `coins` and `tools` that closed yesterday with `sold`
    /// sales, `inputs` of input cost, and a `wage` paid. Its starting
    /// capital is 0.
    fn stocked(coins: f64, tools: f64, sold: f64, inputs: f64, wage: f64) -> Firm {
        let mut firm = Firm::new(1, "agri".into());
        firm.starting_capital = Some(0.0);
        if coins > 0.0 {
            firm.property
                .insert(COIN, FirmPRow::new().with_quantity(coins));
        }
        if tools > 0.0 {
            firm.property
                .insert(TOOL, FirmPRow::new().with_quantity(tools));
        }
        firm.budget.sold_value = sold;
        firm.budget.input_cost = inputs;
        firm.budget.wage = wage;
        firm
    }

    /// Factuals with no cap on the owner wage and no excess dividend.
    fn uncapped() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_margin_days = 0;
        factuals.config.firm.dividend_excess_share = 0.0;
        factuals
    }

    /// Factuals with no excess dividend.
    fn no_excess() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.firm.dividend_excess_share = 0.0;
        factuals
    }

    /// The coin is the principal, so it is worth 1.
    fn priced() -> Market {
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.set_amv(TOOL, 5.0);
        market.set_amv(GRAIN, 1.0);
        market
    }

    fn good(id: usize, decay_rate: f64) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 0.0,
            tags: HashSet::new(),
            categories: vec![],
        }
    }

    #[test]
    fn split_each_offer_into_what_the_seller_needs_and_the_rest() {
        // The firm holds 20 coins and its planned runs cost 25, so it needs
        // 5 of the 20 its tools and grain are worth: a quarter of each is
        // hard. A reserve kept before a dividend is not part of that need.
        // Half of grain rots by night, so of the rest half is hard too,
        // 6.25 of 10. Pop 30 has more coin than a day of basics, so only
        // its rotting half of grain is hard. Grain keeps two days, so its
        // soft stock ages over 2.5, and 1.25 days unsold make half the
        // rest hard, 3 of 4. Pop 31 holds 1 coin against a
        // day of 3, so it needs 2 of the 5 its tool is worth.
        let mut market = priced();
        let mut factuals = Factuals::new();
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        factuals.goods.insert(GRAIN, good(GRAIN, 0.5));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(GRAIN, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(TOOL, 1.0, false)),
        );
        let mut firm = stocked(20.0, 0.0, 0.0, 0.0, 0.0);
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(25.0),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        firm.reserve_target = 100.0;
        let mut rich = owner(30, GRAIN, 3.0);
        rich.receive_payment(COIN, 10.0);
        let mut poor = owner(31, GRAIN, 3.0);
        poor.receive_payment(COIN, 1.0);
        let offers = vec![
            SellOffer { seller: Actor::Firm(1), good: TOOL, amount: 2.0 },
            SellOffer { seller: Actor::Firm(1), good: GRAIN, amount: 10.0 },
            SellOffer { seller: Actor::Pop(30), good: GRAIN, amount: 4.0 },
            SellOffer { seller: Actor::Pop(31), good: TOOL, amount: 1.0 },
        ];
        market.soft_days.insert((Actor::Pop(30), GRAIN), 1.25);
        let hard = market.hard_offers(&factuals, &[rich, poor], &[firm], &offers);
        near(hard[0], 0.5);
        near(hard[1], 6.25);
        near(hard[2], 3.0);
        near(hard[3], 0.4);
    }

    #[test]
    fn count_the_days_an_offer_is_left_unsold() {
        // Pop 1 had units left and adds a day. Pop 2 sold out and starts
        // over. Pop 3 posted nothing today and is dropped.
        let mut market = priced();
        market.soft_days.insert((Actor::Pop(1), GRAIN), 2.0);
        market.soft_days.insert((Actor::Pop(2), GRAIN), 4.0);
        market.soft_days.insert((Actor::Pop(3), GRAIN), 5.0);
        let posted = HashMap::from([((Actor::Pop(1), GRAIN), 4.0), ((Actor::Pop(2), GRAIN), 3.0)]);
        let left = [
            SellOffer { seller: Actor::Pop(1), good: GRAIN, amount: 1.0 },
            SellOffer { seller: Actor::Pop(2), good: GRAIN, amount: 0.0 },
        ];
        let mut factuals = Factuals::new();
        factuals.config.market.soft_age_sale_weight = 0.0;
        market.age_soft_offers(&factuals, &posted, &left);
        assert_eq!(market.soft_days, HashMap::from([((Actor::Pop(1), GRAIN), 3.0)]));
    }

    #[test]
    fn a_partial_sale_slows_the_aging_clock() {
        // Pop 1 posted 4 and sold 3, so at the default weight of 1 the day
        // adds a quarter. Pop 2 sold nothing and adds a whole day. At a
        // weight of 0 the same sale adds a whole day, and at half it adds
        // five eighths.
        let mut market = priced();
        market.soft_days.insert((Actor::Pop(1), GRAIN), 2.0);
        let posted = HashMap::from([((Actor::Pop(1), GRAIN), 4.0), ((Actor::Pop(2), GRAIN), 3.0)]);
        let left = [
            SellOffer { seller: Actor::Pop(1), good: GRAIN, amount: 1.0 },
            SellOffer { seller: Actor::Pop(2), good: GRAIN, amount: 3.0 },
        ];
        let mut factuals = Factuals::new();
        market.age_soft_offers(&factuals, &posted, &left);
        near(market.soft_days[&(Actor::Pop(1), GRAIN)], 2.25);
        near(market.soft_days[&(Actor::Pop(2), GRAIN)], 1.0);
        factuals.config.market.soft_age_sale_weight = 0.5;
        market.soft_days.insert((Actor::Pop(1), GRAIN), 2.0);
        market.age_soft_offers(&factuals, &posted, &left);
        near(market.soft_days[&(Actor::Pop(1), GRAIN)], 2.625);
    }

    #[test]
    fn the_aging_period_follows_the_shelf_life_and_the_cover() {
        // At the reference hold of 10 days the period is the base 10. A
        // good that keeps two days ages over 2.5 (the 0.25 floor). A good that
        // never rots and has no sales to cover ages over 40 (the 4x cap). A
        // firm holding 20 days of sales of a durable good is held to 20 days
        // of cover: twice the base. Fast sales hold it to 5 days: half.
        let market = priced();
        let factuals = Factuals::new();
        near(market.soft_age_period(&factuals, 0.1, 100.0, None), 10.0);
        near(market.soft_age_period(&factuals, 0.5, 100.0, None), 2.5);
        near(market.soft_age_period(&factuals, 0.0, 100.0, None), 40.0);
        near(market.soft_age_period(&factuals, 0.0, 100.0, Some(5.0)), 20.0);
        near(market.soft_age_period(&factuals, 0.0, 25.0, Some(5.0)), 5.0);
        // Rot caps the hold under the cover: 1/0.1 = 10 days, not 20.
        near(market.soft_age_period(&factuals, 0.1, 100.0, Some(5.0)), 10.0);
    }

    /// A firm making grain that never rots, holding `stock` of it.
    fn grain_holder(stock: f64, sold_avg: Option<f64>, runs: f64, coin: f64) -> (Market, Factuals, Firm) {
        let market = priced();
        let mut factuals = Factuals::new();
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        factuals.goods.insert(GRAIN, good(GRAIN, 0.0));
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(TOOL, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(GRAIN, 1.0, false)),
        );
        let mut firm = stocked(coin, 0.0, 0.0, 0.0, 0.0);
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(runs),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        firm.property.insert(GRAIN, FirmPRow { sold_avg, ..FirmPRow::new().with_quantity(stock) });
        (market, factuals, firm)
    }

    #[test]
    fn a_firm_needs_coin_over_the_value_of_all_its_stock() {
        // The firm posts 10 grain at 1 and holds 40. Its 5 runs need 5
        // tools at 5 against no coin, a need of 25. Over the 40 held that
        // is 0.625, so 6.25 of the 10 posted are hard. Over the posting
        // alone the share would be 1 and all 10 hard.
        let (market, factuals, firm) = grain_holder(40.0, None, 5.0, 0.0);
        let offers = vec![SellOffer { seller: Actor::Firm(1), good: GRAIN, amount: 10.0 }];
        let hard = market.hard_offers(&factuals, &[], &[firm], &offers);
        near(hard[0], 6.25);
    }

    #[test]
    fn a_stock_buffer_of_sales_is_never_hard() {
        // Sales of 5 a day over the 4 buffer days keep 20 of 40 units off
        // the hard side, half of each posted offer. The need alone makes all
        // 10 hard, so the buffer holds it to 5. A good that rots by night
        // keeps no buffer.
        let (market, mut factuals, firm) = grain_holder(40.0, Some(5.0), 50.0, 0.0);
        let offers = vec![SellOffer { seller: Actor::Firm(1), good: GRAIN, amount: 10.0 }];
        let hard = market.hard_offers(&factuals, &[], &[firm.clone()], &offers);
        near(hard[0], 5.0);
        // Aged soft stock is held to the same limit.
        let mut aged = market.clone();
        aged.soft_days.insert((Actor::Firm(1), GRAIN), 100.0);
        near(aged.hard_offers(&factuals, &[], &[firm.clone()], &offers)[0], 5.0);
        factuals.goods.insert(GRAIN, good(GRAIN, 1.0));
        near(market.hard_offers(&factuals, &[], &[firm], &offers)[0], 10.0);
    }

    #[test]
    fn one_owner_is_paid_the_wage_and_a_tenth_of_the_profit() {
        // Three grain a day at 1 is a basic day of 3, so the wage is 9.
        // Yesterday sold 30, spent 10 on inputs, and paid a wage of 6, so
        // the profit is 14 and the dividend 1.4, so 10.4 coins leave.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 89.6);
        near(held(&firms[0], TOOL), 10.0);
        near(purse(&pops[0], COIN), 10.4);
        near(firms[0].budget.wage, 9.0);
        near(firms[0].budget.dividend, 1.4);
        near(firms[0].budget.sold_value, 0.0);
        near(pops[0].records.owner_pay, 10.4);
        let row = pops[0].property.get(&COIN).unwrap();
        near(row.produced, 0.0);
        near(row.fresh, 0.0);
        let firm_row = firms[0].property.get(&COIN).unwrap();
        near(firm_row.consumed, 0.0);
        near(firm_row.spent, 0.0);
    }

    #[test]
    fn hold_back_the_coin_for_the_inputs_at_their_recent_price() {
        // The mill's five runs a day spend a grain each, so 20 days need 100
        // grain. Its coin buffer at today's price of 1 is 100, and 300 coins
        // pay half the 200 above it, 100. Grain was recently worth 4, so
        // 400 coins hold it all back. Fifty grain on hand cut that to 50
        // grain at 4, a reserve of 200, so half of the 100 above it is paid.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(GRAIN, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(TOOL, 1.0, false)),
        );
        let mill = |stock: f64| {
            let mut firm = stocked(300.0, 0.0, 0.0, 0.0, 0.0);
            firm.production_line.push(ProductionLine {
                process: 1,
                target: Some(5.0),
                inputs: Vec::new(),
                attempted: 0.0,
                completed: 0.0,
            });
            if stock > 0.0 {
                firm.property.insert(GRAIN, FirmPRow::new().with_quantity(stock));
            }
            firm
        };
        let paid = |market: &Market, factuals: &Factuals, stock: f64| {
            let mut pops = [owner(30, GRAIN, 3.0)];
            let mut firms = [mill(stock)];
            market.pay_owners(factuals, &mut pops, &mut firms);
            firms[0].budget.dividend
        };
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() <= 0.002, "{actual} != {expected}");
        close(paid(&market, &factuals, 0.0), 100.0);
        market.goods.insert(GRAIN, super::MarketGood { recent_price: 4.0, ..super::MarketGood::new() });
        close(paid(&market, &factuals, 0.0), 0.0);
        close(paid(&market, &factuals, 50.0), 50.0);
    }

    #[test]
    fn budget_at_the_higher_of_the_price_and_its_recent_value() {
        let mut market = priced();
        near(market.reference_price(GRAIN), 1.0);
        market.goods.insert(GRAIN, super::MarketGood { recent_price: 4.0, ..super::MarketGood::new() });
        near(market.reference_price(GRAIN), 4.0);
        market.goods.insert(GRAIN, super::MarketGood { recent_price: 0.5, ..super::MarketGood::new() });
        near(market.reference_price(GRAIN), 1.0);
        // The principal currency is always worth 1.
        market.goods.insert(COIN, super::MarketGood { recent_price: 9.0, ..super::MarketGood::new() });
        near(market.reference_price(COIN), 1.0);
    }

    #[test]
    fn pay_most_of_the_coin_above_the_buffer_as_a_dividend() {
        // With no owner wage, yesterday's input cost of 2 is the running
        // cost, and 20 days of it is a buffer of 40. There is no profit, so
        // of the 100 coins, the 60 above the buffer pay half, 30.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 0.0);
        near(firms[0].budget.dividend, 30.0);
        near(held(&firms[0], COIN), 70.0);
        near(purse(&pops[0], COIN), 30.0);
        assert_eq!(firms[0].costs, vec![2.0]);
    }

    #[test]
    fn keep_coin_under_the_buffer_and_split_the_excess_by_share() {
        // Costs of 4 a day make a buffer of 80, so half of the 20 above it,
        // 10, goes out: 70% to pop 30, 30% to pop 31. A share of 0 pays no
        // excess.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 0.7);
        market.issue_ownership(OwnershipSubject::Firm(1), 31, 0.3);
        let mut firms = [stocked(100.0, 0.0, 0.0, 4.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0), owner(31, GRAIN, 3.0)];
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        // Each payment rounds to the currency step.
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() <= 0.002, "{actual} != {expected}");
        close(firms[0].budget.dividend, 10.0);
        close(pops[0].records.owner_pay, 0.7 * 10.0);
        close(pops[1].records.owner_pay, 0.3 * 10.0);
        let mut firms = [stocked(100.0, 0.0, 0.0, 4.0, 0.0)];
        factuals.config.firm.dividend_excess_share = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 0.0);
    }

    #[test]
    fn pay_the_profit_dividend_only_after_a_positive_recent_margin() {
        // Yesterday sold 30 on inputs of 10 and a wage of 6, a profit of 14.
        // With its margin of 20, the recent margins still average a loss, so
        // no tenth of it is paid. The excess is off until the last case.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.config.firm.dividend_excess_share = 0.0;
        let mut firms = [stocked(100.0, 0.0, 30.0, 10.0, 6.0)];
        firms[0].margins = vec![-40.0, -10.0];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 0.0);
        // With a positive average the tenth is paid.
        let mut firms = [stocked(100.0, 0.0, 30.0, 10.0, 6.0)];
        firms[0].margins = vec![-10.0, 10.0];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 1.4);
        // A losing margin still pays the excess.
        factuals.config.firm.dividend_excess_share = 0.5;
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].margins = vec![-40.0];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 30.0);
    }

    #[test]
    fn release_starting_capital_to_the_excess_over_the_hold() {
        // The firm runs on 2 a day, a buffer of 40, with a 2-day hold. All
        // 50 of its starting capital is held on the first day, so half of
        // the 10 left of its 100 coins is paid. Half the capital is held on
        // the second day, so half of the 30 left of 95 is paid. On the third
        // day none is held, and half of the 40 above the buffer is paid.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.config.firm.owner_profit_share = 0.0;
        factuals.config.firm.found_hold_days = 2;
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].starting_capital = Some(50.0);
        firms[0].held_days = 2;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 5.0);
        firms[0].budget.input_cost = 2.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 15.0);
        assert_eq!(firms[0].held_days, 0);
        firms[0].budget.input_cost = 2.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.dividend, 20.0);
    }

    #[test]
    fn take_a_firm_s_first_day_tender_as_its_starting_capital() {
        // A firm with no starting capital takes its 100 coins as one and
        // starts the 30-day hold, so nothing is paid as excess.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_basic_days = 0.0;
        factuals.config.firm.owner_profit_share = 0.0;
        let mut firms = [stocked(100.0, 0.0, 0.0, 2.0, 0.0)];
        firms[0].starting_capital = None;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        assert_eq!(firms[0].starting_capital, Some(100.0));
        assert_eq!(firms[0].held_days, 29);
        near(firms[0].budget.dividend, 0.0);
    }

    #[test]
    fn keep_a_buffer_of_the_full_owner_wage_with_no_cost_recorded() {
        // No cost is recorded, so the running cost is the owner's wage of 9
        // before the cap, a buffer of 180. The 91 coins left after the
        // wage stay in the firm.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 0.0, 0.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = Factuals::new();
        factuals.config.firm.owner_wage_margin_days = 0;
        factuals.config.firm.dividend_cost_days = 0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 9.0);
        near(firms[0].budget.dividend, 0.0);
        near(held(&firms[0], COIN), 91.0);
    }

    #[test]
    fn cap_the_wage_at_the_average_margin() {
        // The wage would be 9, but the firm cleared 4 then 2 over inputs, so
        // the second day's wage is capped at their average of 3. Its
        // margin of 4 on the first day caps that wage at 4.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 6.0, 2.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = no_excess();
        factuals.config.firm.owner_profit_share = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 4.0);
        firms[0].budget.sold_value = 3.0;
        firms[0].budget.input_cost = 1.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 3.0);
        assert_eq!(firms[0].margins, vec![4.0, 2.0]);
        near(purse(&pops[0], COIN), 7.0);
    }

    #[test]
    fn pay_no_wage_after_a_loss_and_keep_only_the_window() {
        // A one-day window keeps only the last margin. A day that sold
        // less than its inputs caps the wage at 0.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 0.0, 20.0, 0.0, 0.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        let mut factuals = no_excess();
        factuals.config.firm.owner_wage_margin_days = 1;
        factuals.config.firm.owner_profit_share = 0.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 9.0);
        firms[0].budget.input_cost = 5.0;
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(firms[0].budget.wage, 0.0);
        assert_eq!(firms[0].margins, vec![-5.0]);
    }

    #[test]
    fn the_wage_scales_with_households() {
        // Two households need 6 grain a day, so the wage is 18.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 10.0, 0.0, 0.0, 0.0)];
        let mut pop = owner(30, GRAIN, 6.0);
        pop.demographics.household.count = 2.0;
        let mut pops = [pop];
        market.pay_owners(&uncapped(), &mut pops, &mut firms);
        near(firms[0].budget.wage, 18.0);
        near(firms[0].budget.dividend, 0.0);
        near(purse(&pops[0], COIN), 18.0);
    }

    #[test]
    fn a_firm_without_profit_pays_only_the_wage() {
        // Sales of 5 do not cover 10 of inputs, so there is no dividend.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 10.0, 5.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&uncapped(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 91.0);
        near(firms[0].budget.wage, 9.0);
        near(firms[0].budget.dividend, 0.0);
    }

    #[test]
    fn rot_cuts_the_profit_the_dividend_is_paid_from() {
        // Of the profit of 14, 4 rotted, so the dividend is a tenth of 10.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(100.0, 10.0, 30.0, 10.0, 6.0)];
        firms[0].budget.rot_cost = 4.0;
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(firms[0].budget.dividend, 1.0);
        near(firms[0].budget.rot_cost, 0.0);
    }

    #[test]
    fn book_rot_prices_every_lost_good_as_a_loss() {
        // Two tools at 5 and three grain at 1 rotted, a loss of 13. A firm
        // that sold 15 against 5 of inputs and a wage of 3 is then at a loss.
        let market = priced();
        let mut firm = stocked(0.0, 10.0, 15.0, 5.0, 3.0);
        assert!(firm.made_a_profit());
        firm.property.get_mut(&TOOL).unwrap().lost = 2.0;
        let mut grain = FirmPRow::new().with_quantity(1.0);
        grain.lost = 3.0;
        firm.property.insert(GRAIN, grain);
        firm.book_rot(Some(&market), &Factuals::new());
        near(firm.budget.rot_cost, 13.0);
        assert!(!firm.made_a_profit());
        firm.record_margin(30);
        near(firm.margins[0], -3.0);
    }

    #[test]
    fn two_owners_are_paid_their_fractions() {
        // Each needs 4 a day, so the wages are 3 and 9. The profit of 14
        // pays dividends of 0.35 and 1.05.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 4, 0.25);
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 0.75);
        let mut firms = [stocked(100.0, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(4, GRAIN, 4.0), owner(30, GRAIN, 4.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(purse(&pops[0], COIN), 3.35);
        near(purse(&pops[1], COIN), 10.05);
        near(held(&firms[0], COIN), 86.6);
        near(held(&firms[0], TOOL), 10.0);
    }

    #[test]
    fn a_short_pile_pays_the_wage_and_leaves_the_dividend() {
        // Half a coin is all of the purse, so it goes to the wage.
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(0.5, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 0.0);
        near(held(&firms[0], TOOL), 10.0);
        near(purse(&pops[0], COIN), 0.5);
        near(firms[0].budget.wage, 0.5);
        near(firms[0].budget.dividend, 0.0);
    }

    #[test]
    fn a_firm_with_no_tender_pays_nothing() {
        let mut market = Market::new(1);
        market.set_amv(TOOL, 5.0);
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firms = [stocked(0.0, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], TOOL), 10.0);
        assert!(pops[0].property.is_empty());
    }

    #[test]
    fn a_missing_owner_is_skipped() {
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 99, 1.0);
        let mut firms = [stocked(100.0, 10.0, 30.0, 10.0, 6.0)];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 100.0);
        near(held(&firms[0], TOOL), 10.0);
        assert!(pops[0].property.is_empty());
    }

    #[test]
    fn the_least_durable_tender_is_spent_first() {
        // Grain decays faster, so the wage of 3 spends it before the coins.
        let mut factuals = uncapped();
        factuals.goods.insert(GRAIN, good(GRAIN, 0.05));
        factuals.goods.insert(COIN, good(COIN, 0.001));
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.currencies.push(GRAIN);
        market.set_amv(GRAIN, 1.0);
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firm = Firm::new(1, "agri".into());
        firm.property
            .insert(GRAIN, FirmPRow::new().with_quantity(0.5));
        firm.property
            .insert(COIN, FirmPRow::new().with_quantity(100.0));
        let mut firms = [firm];
        let mut pops = [owner(30, GRAIN, 1.0)];
        market.pay_owners(&factuals, &mut pops, &mut firms);
        near(held(&firms[0], GRAIN), 0.0);
        near(held(&firms[0], COIN), 97.5);
        near(purse(&pops[0], GRAIN), 0.5);
        near(purse(&pops[0], COIN), 2.5);
    }

    #[test]
    fn a_dead_firm_pays_nothing() {
        let mut market = priced();
        market.issue_ownership(OwnershipSubject::Firm(1), 30, 1.0);
        let mut firm = stocked(100.0, 10.0, 9.0, 0.0, 0.0);
        firm.dead = true;
        let mut firms = [firm];
        let mut pops = [owner(30, GRAIN, 3.0)];
        market.pay_owners(&Factuals::new(), &mut pops, &mut firms);
        near(held(&firms[0], COIN), 100.0);
        near(held(&firms[0], TOOL), 10.0);
        near(firms[0].budget.wage, 0.0);
        near(firms[0].budget.dividend, 0.0);
        near(firms[0].budget.sold_value, 0.0);
        assert!(pops[0].property.is_empty());
    }
}

#[cfg(test)]
mod own_use_should {
    use super::firm_profit;
    use crate::game::actor::Actor;
    use crate::game::firm::lines_should::mill_and_bakery;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn leave_own_use_out_of_the_owner_profit_and_the_hard_need() {
        // The mill grinds the bakery's flour, so the firm only buys two
        // grain at 1: that is its hard need with an empty purse.
        let (mut firm, factuals, market) = mill_and_bakery();
        let firms = vec![firm.clone()];
        near(market.seller_need(&factuals, &[], &firms, Actor::Firm(1)), 2.0);
        // Bread sold for 7 less the grain's 2 is the profit the owners
        // share. The flour's 6 is neither a cost nor a sale.
        firm.produce(&factuals, Some(&market));
        firm.budget.sold_value = 7.0;
        near(firm_profit(&firm), 5.0);
    }
}
