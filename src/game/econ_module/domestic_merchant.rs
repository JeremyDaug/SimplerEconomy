//! The domestic merchant: early-mover arbitrage, storage and logistics on the
//! home market.
//!
//! A domestic merchant watches the prices of storable goods against its own
//! slow reference price. When a good sells well under that reference, by more
//! than the carrying hurdle, see [`DomesticMerchant::carry_hurdle`], it buys
//! the dip off the posted offers and holds it. When the price comes back over
//! its cost plus a margin it sells, and a lot it cannot sell for too long is
//! run down so stock never freezes.
//!
//! The module keeps *books*, not a purse. The host firm owns the coin and the
//! goods, so the coin ledger, taxes, bankruptcy and owner payouts all see the
//! same single owner. This type tracks what the host holds on the module's
//! account: reference prices, held lots with their cost basis, and the
//! profit and idle streaks that decide when the module closes. The market
//! side, posting asks and buying off the offers, is in [`super::market_phase`].

use std::collections::BTreeMap;

use crate::game::config::MIN_PRICE;
use crate::game::factuals::Factuals;
use crate::game::market::{Market, SelectTerms};
use crate::game::storage::{plan_cover, storage_services, value_curve};
use crate::game::trade::is_tradeable;

use super::constants::*;

/// # Is Storable
///
/// Whether a merchant may buy and hold `good` on `market`.
///
/// The good must be one that may be traded at all, see [`is_tradeable`]: not
/// labor, a service, land, a skill, a share, an untradeable or immobile good,
/// or the market's own currency. On top of that it must not be a token or a
/// credit, must have a bulk to store, see
/// [`crate::game::good::Good::bulk`], must not be a storage service (a bucket or
/// a pot is the merchant's own passive capital, see
/// [`DomesticMerchant::storage_orders`], never stock to resell), and must not
/// rot faster than [`MAX_DAILY_DECAY`], which also keeps out goods that are
/// gone by night.
/// Returns that check.
pub fn is_storable(factuals: &Factuals, market: &Market, good: usize) -> bool {
    if !is_tradeable(factuals, market, good) {
        return false;
    }
    let Some(row) = factuals.get_good(good) else {
        return false;
    };
    row.token_good().is_none()
        && row.storage_rule().is_none()
        && row.credit_issuer().is_none()
        && !row.is_transport()
        && row.bulk() > 0.0
        && row.decay_rate.is_finite()
        && row.decay_rate <= MAX_DAILY_DECAY
}

/// # Floor On Grid
///
/// `floor` rounded up to the market's price tick. An ask is posted on the tick
/// grid, rounded down, see [`crate::game::deal::on_grid`], so a floor that is
/// not on the grid would let the ask sit a tick under cost plus margin. Returns
/// the floor, at least [`MIN_PRICE`].
fn floor_on_grid(floor: f64, factuals: &Factuals) -> f64 {
    crate::game::deal::on_grid(floor.max(MIN_PRICE), factuals.config.market.price_tick, true)
}

/// One held lot of a good, kept on the module's books.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lot {
    /// Units the module holds on its account, reconciled each morning against
    /// what the host really holds, so rot and other losses come off.
    pub held_qty: f64,
    /// Weighted average coin paid for a held unit.
    pub cost_basis: f64,
    /// Average days the held units have been held, weighted by units.
    pub age_days: f64,
}

/// What the module will offer for sale today, see
/// [`DomesticMerchant::sale_plans`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SalePlan {
    /// The good to offer.
    pub good: usize,
    /// Whole units to offer.
    pub amount: f64,
    /// The lowest ask, a price the ask does not go under. It is cost plus
    /// margin, falling to the price floor as a stale lot is run down.
    pub floor: f64,
}

/// What the module will buy today, see [`DomesticMerchant::buy_orders`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BuyOrder {
    /// The good to buy.
    pub good: usize,
    /// The dearest ask the module will pay a unit.
    pub max_price: f64,
    /// Most whole units to buy, from cash, stock, bulk and supply limits.
    pub units: f64,
}

/// A domestic merchant's scan of the market for a founding, see
/// [`DomesticMerchant::founding_terms`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundingTerms {
    /// Expected profit of the day's dips, coin.
    pub profit: f64,
    /// Coin the same trades would lay out.
    pub spend: f64,
    /// Coin a real first batch needs: the cheapest dip's first lot.
    pub batch: f64,
    /// Goods with a dip wide enough to trade.
    pub opportunities: usize,
}

impl FoundingTerms {
    /// # Score
    ///
    /// The return on spend, profit over spend: the same scale as a border
    /// merchant's trade potential and a process's margin over its spend. 0
    /// with no spend.
    pub fn score(&self) -> f64 {
        if self.spend > 0.0 { self.profit / self.spend } else { 0.0 }
    }

    /// # Select Terms
    ///
    /// These terms as a founding candidate's, for
    /// [`crate::game::market::selection_scores`], beside the processes and
    /// the border merchant. It has no demand gap and no shortage pressure.
    pub(crate) fn select_terms(&self) -> SelectTerms {
        SelectTerms {
            profit: self.profit,
            spend: self.spend,
            salability: FOUNDING_SALABILITY,
            gap_runs: 0.0,
            pressure: 1.0,
        }
    }
}

/// Units, revenue and cost basis of a stretch of sales.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bucket {
    /// Units sold.
    pub units: f64,
    /// Coin the units sold for.
    pub revenue: f64,
    /// Cost basis of the units.
    pub cogs: f64,
}

impl Bucket {
    fn add(&mut self, units: f64, revenue: f64, cogs: f64) {
        self.units += units;
        self.revenue += revenue;
        self.cogs += cogs;
    }

    /// # Margin
    ///
    /// Revenue less cost basis.
    pub fn margin(&self) -> f64 {
        self.revenue - self.cogs
    }
}

/// Days of hold age a carried sale is bucketed into, as the top of each
/// bucket: next day, 2 to 4, 5 to 9, 10 to 20, and older (stale).
pub const AGE_BUCKET_TOPS: [f64; 4] = [1.0, 4.0, 9.0, MAX_HOLD_DAYS];

/// One good's lifetime trading record.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GoodStats {
    /// Units bought.
    pub bought_units: f64,
    /// Coin paid for them.
    pub bought_cost: f64,
    /// Units sold, with the revenue and cost basis.
    pub sold: Bucket,
    /// Of those, units bought and sold the same day.
    pub same_day_units: f64,
    /// Of those, units sold from a lot older than [`MAX_HOLD_DAYS`].
    pub stale_units: f64,
    /// Units that rotted (or were otherwise missing from the host's stock).
    pub rot_units: f64,
    /// Cost basis of those units.
    pub rot_cost: f64,
}

/// # Merchant Stats
///
/// A domestic merchant's lifetime trading record, kept for telemetry and for
/// tuning. It changes no decision.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MerchantStats {
    /// The record by good.
    pub by_good: BTreeMap<usize, GoodStats>,
    /// Sales of units bought the same day, units sold up to units bought.
    pub same_day: Bucket,
    /// Carried sales by hold age, see [`AGE_BUCKET_TOPS`], the last bucket is stale.
    pub carried: [Bucket; 5],
    /// Units of storage service bought, by service good.
    pub storage_units: BTreeMap<usize, f64>,
    /// Coin paid for storage, by service good.
    pub storage_paid: BTreeMap<usize, f64>,
    /// Coin paid for storage.
    pub storage_spend: f64,
}

impl MerchantStats {
    /// # Rot
    ///
    /// Units and cost basis of everything that rotted.
    pub fn rot(&self) -> (f64, f64) {
        self.by_good.values().fold((0.0, 0.0), |acc, g| (acc.0 + g.rot_units, acc.1 + g.rot_cost))
    }

    /// # Bought
    ///
    /// Units and coin of everything bought.
    pub fn bought(&self) -> (f64, f64) {
        self.by_good.values().fold((0.0, 0.0), |acc, g| (acc.0 + g.bought_units, acc.1 + g.bought_cost))
    }

    /// # Sold
    ///
    /// Units, revenue and cost basis of everything sold.
    pub fn sold(&self) -> Bucket {
        self.by_good.values().fold(Bucket::default(), |mut acc, g| {
            acc.add(g.sold.units, g.sold.revenue, g.sold.cogs);
            acc
        })
    }
}

/// # Domestic Merchant
///
/// The books of a merchant that buys dips in storable goods on the home
/// market and resells them. See the module docs for the mechanics and
/// [`super::constants`] for every knob.
#[derive(Debug, Clone)]
pub struct DomesticMerchant {
    /// Whether this merchant trades today. Disabled modules hold their books
    /// without posting offers or buying.
    pub enabled: bool,
    /// Optional coin cap on total working capital (cash spent + held stock
    /// cost). `None` uses the host firm's available cash.
    pub capital_budget: Option<f64>,
    /// Optional whitelist of good ids this merchant may buy. Empty allows
    /// every storable good.
    pub allowed_goods: Vec<usize>,
    /// Slow average price by good, the fair price a dip is measured against.
    /// A good is seeded from the market's reference price the first day the
    /// module sees it, see [`Market::reference_price`], then follows its price
    /// at [`REFERENCE_ALPHA`] a day.
    pub references: BTreeMap<usize, f64>,
    /// Held lots by good.
    pub lots: BTreeMap<usize, Lot>,
    /// Days in a row with no trade and no stock.
    pub idle_days: u32,
    /// Days in a row of negative smoothed profit with a lifetime loss.
    pub loss_days: u32,
    /// Days this module has run.
    pub age_days: u32,
    /// Days in a row the trading equity, cash plus stock, has been under
    /// [`MIN_VIABLE_EQUITY`], see [`Self::track_capital`].
    pub low_capital_days: u32,
    /// Smoothed daily profit, see [`PROFIT_ALPHA`].
    pub ema_profit: f64,
    /// Realized profit of the last settled day: sale revenue less the cost
    /// basis of what sold, less the cost basis of what rotted.
    pub day_net: f64,
    /// Realized profit over the module's life.
    pub lifetime_net: f64,
    /// Units bought over the module's life.
    pub bought_units: f64,
    /// Units sold over the module's life.
    pub sold_units: f64,
    /// Cost basis of stock that rotted since the last settled day.
    pending_loss: f64,
    /// Coin spent on storage services since the last settled day.
    pending_storage: f64,
    /// Whether the module bought or sold today.
    traded_today: bool,
    /// Units of each good bought today, see [`Self::close_day`].
    bought_today: BTreeMap<usize, f64>,
    /// Each held lot's age as the day opened, before today's buys blend in.
    carried_age: BTreeMap<usize, f64>,
    /// Stock held when today's storage was sized, see [`Self::storage_orders`].
    stock_at_storage: f64,
    /// Smoothed share of that stock still held at close, if seen yet.
    overnight_seen: Option<f64>,
    /// The lifetime trading record.
    pub stats: MerchantStats,
}

impl Default for DomesticMerchant {
    fn default() -> Self {
        Self {
            enabled: true,
            capital_budget: None,
            allowed_goods: Vec::new(),
            references: BTreeMap::new(),
            lots: BTreeMap::new(),
            idle_days: 0,
            loss_days: 0,
            age_days: 0,
            low_capital_days: 0,
            ema_profit: 0.0,
            day_net: 0.0,
            lifetime_net: 0.0,
            bought_units: 0.0,
            sold_units: 0.0,
            pending_loss: 0.0,
            pending_storage: 0.0,
            traded_today: false,
            bought_today: BTreeMap::new(),
            carried_age: BTreeMap::new(),
            stock_at_storage: 0.0,
            overnight_seen: None,
            stats: MerchantStats::default(),
        }
    }
}

impl DomesticMerchant {
    /// # New
    ///
    /// A merchant with no references, no stock and no history.
    pub fn new() -> Self {
        Self::default()
    }

    /// # Carry Hurdle
    ///
    /// The margin over the buy price a trade in a good that rots at
    /// `decay_rate` a day must clear: [`MIN_MARGIN`] plus the spoilage and
    /// storage of [`EXPECTED_HOLD_DAYS`] days, `(decay + STORAGE_COST_RATE) *
    /// EXPECTED_HOLD_DAYS`. A merchant that buys at `p` needs the reference
    /// to reach `p * (1 + hurdle)`. Returns that share.
    pub fn carry_hurdle(decay_rate: f64) -> f64 {
        MIN_MARGIN + (decay_rate.clamp(0.0, 1.0) + STORAGE_COST_RATE) * EXPECTED_HOLD_DAYS
    }

    /// # Max Buy Price
    ///
    /// The dearest price worth paying for a good whose fair price is
    /// `reference`, with the given carry `hurdle`: `reference / (1 + hurdle)`.
    /// Returns that price.
    pub fn max_buy_price(reference: f64, hurdle: f64) -> f64 {
        reference / (1.0 + hurdle.max(0.0))
    }

    /// # Stock Units
    ///
    /// Whole units held, across every lot.
    pub fn stock_units(&self) -> f64 {
        self.lots.values().map(|lot| lot.held_qty).filter(|qty| *qty >= MIN_LOT).fold(0.0, |total, qty| total + qty)
    }

    /// # Stock Cost
    ///
    /// Coin the held stock cost, at each lot's basis.
    pub fn stock_cost(&self) -> f64 {
        self.lots.values().map(|lot| lot.held_qty * lot.cost_basis).fold(0.0, |total, cost| total + cost)
    }

    /// # Stock Bulk
    ///
    /// Warehouse bulk the held stock takes, see
    /// [`crate::game::good::Good::bulk`]. A good `factuals` does not know
    /// takes none.
    fn stock_bulk(&self, factuals: &Factuals) -> f64 {
        self.lots
            .iter()
            .map(|(&good, lot)| lot.held_qty * factuals.get_good(good).map_or(0.0, |row| row.bulk()))
            .sum()
    }

    /// # Is Stale
    ///
    /// Whether the lot of `good` has been held past [`MAX_HOLD_DAYS`].
    pub fn is_stale(&self, good: usize) -> bool {
        self.lots.get(&good).is_some_and(|lot| lot.held_qty >= MIN_LOT && lot.age_days > MAX_HOLD_DAYS)
    }

    /// # Open Day
    ///
    /// Starts the market day: seeds references, reconciles the books, ages the
    /// stock.
    ///
    /// `market` and `factuals` supply the prices and the goods. `held` is the
    /// host's real holding of a good. Every storable good the market prices
    /// that has no reference gets one, [`Market::reference_price`]. A lot is cut
    /// down to what the host really holds, and the cost basis of the units that
    /// rotted is booked as a loss in the next settled day. A lot under one whole
    /// unit is dust, it cannot be offered, and is written off the same way.
    /// Every remaining lot is a day older. Returns nothing.
    pub fn open_day(&mut self, market: &Market, factuals: &Factuals, held: &dyn Fn(usize) -> f64) {
        // A good seen for the first time is seeded from the market's reference price.
        for good in market.priced_goods() {
            if !self.references.contains_key(&good) && is_storable(factuals, market, good) {
                self.references.insert(good, market.reference_price(good).max(MIN_PRICE));
            }
        }
        // The books follow the host's real stock; rot and dust are losses.
        self.carried_age.clear();
        self.bought_today.clear();
        for (&good, lot) in self.lots.iter_mut() {
            let actual = held(good).max(0.0);
            let row = self.stats.by_good.entry(good).or_default();
            if lot.held_qty > actual {
                self.pending_loss += (lot.held_qty - actual) * lot.cost_basis;
                row.rot_units += lot.held_qty - actual;
                row.rot_cost += (lot.held_qty - actual) * lot.cost_basis;
                lot.held_qty = actual;
            }
            if lot.held_qty < MIN_LOT {
                self.pending_loss += lot.held_qty * lot.cost_basis;
                row.rot_units += lot.held_qty;
                row.rot_cost += lot.held_qty * lot.cost_basis;
                lot.held_qty = 0.0;
            } else {
                lot.age_days += 1.0;
                self.carried_age.insert(good, lot.age_days);
            }
        }
        self.lots.retain(|_, lot| lot.held_qty > EPS);
    }

    /// # Sale Plans
    ///
    /// What to offer for sale today, by good, lowest id first.
    ///
    /// A lot offers when the market price clears its cost plus [`MIN_MARGIN`],
    /// [`SELL_SHARE_PER_DAY`] of it at a time, at least one unit, with that
    /// price as its ask floor. A lot older than [`MAX_HOLD_DAYS`] is stale and
    /// is run down whatever the price: over [`LIQUIDATION_DAYS`] its floor
    /// falls to [`MIN_PRICE`] and the share it offers rises to all of it, so
    /// stock never freezes. Only whole units are offered, and a good that is
    /// no longer storable is left out.
    pub fn sale_plans(&self, market: &Market, factuals: &Factuals) -> Vec<SalePlan> {
        if !self.enabled {
            return Vec::new();
        }
        let mut plans = Vec::new();
        for (&good, lot) in &self.lots {
            let units = lot.held_qty.floor();
            if units < MIN_LOT || !is_storable(factuals, market, good) {
                continue;
            }
            let price = market.price(good);
            let clear = lot.cost_basis * (1.0 + MIN_MARGIN);
            let overdue = lot.age_days - MAX_HOLD_DAYS;
            let (share, floor) = if overdue > 0.0 {
                let progress = (overdue / LIQUIDATION_DAYS).clamp(0.0, 1.0);
                (SELL_SHARE_PER_DAY + (1.0 - SELL_SHARE_PER_DAY) * progress, clear * (1.0 - progress))
            } else if price + EPS >= clear {
                (SELL_SHARE_PER_DAY, clear)
            } else {
                continue;
            };
            let amount = (units * share).floor().max(MIN_LOT).min(units);
            plans.push(SalePlan { good, amount, floor: floor_on_grid(floor, factuals) });
        }
        plans
    }

    /// # Same Day Plans
    ///
    /// What to re-offer today out of the units bought this morning.
    ///
    /// `bought` is the whole units of each good the host took off the market
    /// today. Each good with a held lot offers [`SAME_DAY_OFFER_SHARE`] of those
    /// units, whole, never more than the lot holds, at an ask floor of the
    /// lot's cost basis times one plus [`MIN_MARGIN`]. A good that is not
    /// storable, or that is under a unit, is left out. With the deal book off
    /// no ask floor is enforced and buyers pay the market price, so a good is
    /// offered only if the price clears the floor, as in [`Self::sale_plans`].
    /// Units that do not sell stay in the lot and are aged and offered as any
    /// held stock from tomorrow. Returns the plans, lowest good id first.
    pub fn same_day_plans(&self, bought: &BTreeMap<usize, f64>, market: &Market, factuals: &Factuals) -> Vec<SalePlan> {
        if !self.enabled {
            return Vec::new();
        }
        let mut plans = Vec::new();
        for (&good, &units) in bought {
            let Some(lot) = self.lots.get(&good) else { continue };
            if !is_storable(factuals, market, good) {
                continue;
            }
            let amount = (units * SAME_DAY_OFFER_SHARE).floor().min(lot.held_qty.floor());
            if amount < MIN_LOT {
                continue;
            }
            let floor = (lot.cost_basis * (1.0 + MIN_MARGIN)).max(MIN_PRICE);
            if !factuals.config.deal.enabled && market.price(good) + EPS < floor {
                continue;
            }
            plans.push(SalePlan { good, amount, floor: floor_on_grid(floor, factuals) });
        }
        plans
    }

    /// # Equity
    ///
    /// The module's trading equity: the host's `cash` plus the held stock at
    /// today's prices. A good `factuals` does not know counts for nothing.
    pub fn equity(&self, cash: f64, market: &Market, factuals: &Factuals) -> f64 {
        let stock: f64 = self
            .lots
            .iter()
            .filter(|&(&good, _)| factuals.get_good(good).is_some())
            .map(|(&good, lot)| lot.held_qty * market.price(good))
            .sum();
        cash.max(0.0) + stock
    }

    /// # Track Capital
    ///
    /// Counts the days the trading equity stays under [`MIN_VIABLE_EQUITY`].
    ///
    /// `cash` is the host's coin after the day's shops. A day under the floor
    /// adds to [`Self::low_capital_days`], a day at or over it clears the
    /// count. See [`Self::should_close`]. Returns nothing.
    pub fn track_capital(&mut self, cash: f64, market: &Market, factuals: &Factuals) {
        self.low_capital_days = if self.equity(cash, market, factuals) < MIN_VIABLE_EQUITY {
            self.low_capital_days.saturating_add(1)
        } else {
            0
        };
    }

    /// # Buy Orders
    ///
    /// What to buy today, best dip first, ties by good id.
    ///
    /// A good is a candidate when it is storable, not stale in the books, and
    /// its market price is at most [`Self::max_buy_price`] of its reference
    /// under that good's [`Self::carry_hurdle`]. The order's units are the
    /// least of what the `cash` left can pay at the limit price, what is left
    /// of [`MAX_GOOD_SHARE`] of the merchant's capital (cash plus stock at cost),
    /// what is left of [`STORAGE_BULK_CAPACITY`], and [`MAX_SUPPLY_SHARE`] of
    /// the `supply` posted (at least one unit when there is one), whole
    /// units only. Each order's limit price is reserved out of the cash the
    /// next order sees. Orders with no whole unit are left out.
    pub fn buy_orders(
        &self,
        cash: f64,
        market: &Market,
        factuals: &Factuals,
        supply: &dyn Fn(usize) -> f64,
    ) -> Vec<BuyOrder> {
        if !self.enabled {
            return Vec::new();
        }
        let stock_cost = self.stock_cost();
        let budgeted_cash = match self.capital_budget {
            Some(cap) => cash.min((cap.max(0.0) - stock_cost).max(0.0)),
            None => cash,
        };
        let capital = budgeted_cash.max(0.0) + stock_cost;
        let mut bulk_left = (STORAGE_BULK_CAPACITY - self.stock_bulk(factuals)).max(0.0);
        let mut cash_left = budgeted_cash.max(0.0);
        let mut candidates: Vec<(f64, usize, f64)> = Vec::new();
        for (&good, &reference) in &self.references {
            if !is_storable(factuals, market, good) || self.is_stale(good) {
                continue;
            }
            if !self.allowed_goods.is_empty() && !self.allowed_goods.contains(&good) {
                continue;
            }
            let Some(row) = factuals.get_good(good) else { continue };
            let price = market.price(good);
            let limit = Self::max_buy_price(reference, Self::carry_hurdle(row.decay_rate));
            if price > 0.0 && price <= limit + EPS {
                candidates.push((reference / price, good, limit));
            }
        }
        candidates.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut orders = Vec::new();
        for (_, good, limit) in candidates {
            let Some(row) = factuals.get_good(good) else { continue };
            let available = supply(good).floor();
            if available < MIN_LOT || limit <= 0.0 {
                continue;
            }
            let held_cost = self.lots.get(&good).map_or(0.0, |lot| lot.held_qty * lot.cost_basis);
            let by_cash = (cash_left / limit).floor();
            let by_share = ((MAX_GOOD_SHARE * capital - held_cost) / limit).floor();
            let by_bulk = (bulk_left / row.bulk()).floor();
            let by_supply = (available * MAX_SUPPLY_SHARE).floor().max(MIN_LOT);
            let units = by_cash.min(by_share).min(by_bulk).min(by_supply).min(available);
            if units < MIN_LOT {
                continue;
            }
            cash_left -= units * limit;
            bulk_left -= units * row.bulk();
            orders.push(BuyOrder { good, max_price: limit, units });
        }
        orders
    }

    /// # Record Buy
    ///
    /// Books `units` of `good` bought for `paid` coin in total.
    ///
    /// The lot's cost basis becomes the weighted average and its age the
    /// unit-weighted average, so new stock does not make an old lot look
    /// young. Does nothing for no units. Returns nothing.
    pub fn record_buy(&mut self, good: usize, units: f64, paid: f64) {
        if units <= 0.0 || !paid.is_finite() {
            return;
        }
        let lot = self.lots.entry(good).or_default();
        let total = lot.held_qty + units;
        lot.cost_basis = (lot.cost_basis * lot.held_qty + paid) / total;
        lot.age_days = lot.age_days * lot.held_qty / total;
        lot.held_qty = total;
        self.bought_units += units;
        self.traded_today = true;
        *self.bought_today.entry(good).or_insert(0.0) += units;
        let row = self.stats.by_good.entry(good).or_default();
        row.bought_units += units;
        row.bought_cost += paid;
    }

    /// # Overnight Share
    ///
    /// The share of the stock held at the day's storage buy that the merchant
    /// expects to still hold at close, and so to need cover for tonight: the
    /// smoothed share seen on past days, [`OVERNIGHT_SHARE_INITIAL`] before any.
    pub fn overnight_share(&self) -> f64 {
        self.overnight_seen.unwrap_or(OVERNIGHT_SHARE_INITIAL)
    }

    /// # Storage Orders
    ///
    /// What storage service to buy today, after the day's buys and re-offers.
    ///
    /// Marks the stock held now, to learn the share of it that survives the
    /// day, see [`Self::overnight_share`]. Then, for each storage service the
    /// world has, best cover first, prices the stock expected to sit
    /// overnight, each lot at [`Self::overnight_share`] of its units, and the
    /// service's value to it, see [`value_curve`]: the coin of rot one unit of
    /// service saves. One order per stretch of stock, dearest first, each with
    /// a limit of [`STORAGE_BID_SHARE`] of its value, so a unit is bought only
    /// when it costs less than the rot it saves. Units are whole and the spend
    /// is capped at [`STORAGE_CASH_SHARE`] of `cash`. Stock a service has been
    /// ordered for is not counted again for the next. Returns the orders.
    ///
    /// **Capital already held comes first.** [`held`] is the host's units of a
    /// good. Storage service it already holds, a bucket or a pot that lasts
    /// many nights, covers the stock it protects before anything is bid for, see
    /// [`plan_cover`], and only the uncovered rest is bid for. A service held
    /// that is spent by night (warehousing) is not there in the morning, so it
    /// covers nothing here.
    ///
    /// **A durable service is bid for by what it saves over its life.** A unit
    /// that rots at [`Good::decay_rate`] [`d`] a night lasts about [`1 / d`]
    /// nights, at most [`PAYBACK_CAP_DAYS`] counted, so its limit is the rot it
    /// saves a night times those nights times [`STORAGE_BID_SHARE`]. For a service
    /// that is gone by night, [`d`] of 1, that is one night, as before. The cash
    /// cap counts a unit at the market price when that is under its limit.
    pub fn storage_orders(
        &mut self, cash: f64, market: &Market, factuals: &Factuals, held: &dyn Fn(usize) -> f64,
    ) -> Vec<BuyOrder> {
        if !self.enabled {
            return Vec::new();
        }
        self.stock_at_storage = self.stock_units();
        let share = self.overnight_share();
        let mut stock: Vec<(usize, f64)> = self
            .lots
            .iter()
            .filter(|(_, lot)| lot.held_qty >= MIN_LOT)
            .map(|(&good, lot)| (good, (lot.held_qty * share).floor()))
            .filter(|(_, units)| *units >= MIN_LOT)
            .collect();
        // Durable capital on the shelf covers first. What it covers is not bid for.
        let services = storage_services(factuals);
        let shelf: Vec<(usize, f64)> = services
            .iter()
            .filter(|&&service| factuals.get_good(service).is_some_and(|g| g.decay_rate < 1.0))
            .map(|&service| (service, held(service).max(0.0)))
            .filter(|row| row.1 > 0.0)
            .collect();
        if !shelf.is_empty() {
            let plan = plan_cover(&stock, &shelf, factuals, &|good| market.price(good));
            for row in stock.iter_mut() {
                row.1 = (row.1 - plan.covered_units(row.0)).max(0.0);
            }
            stock.retain(|row| row.1 >= MIN_LOT);
        }
        let mut cash_left = cash.max(0.0) * STORAGE_CASH_SHARE;
        let mut orders = Vec::new();
        for service in services {
            let Some(good) = factuals.get_good(service) else { continue };
            let capacity = good.storage_rule().map_or(0.0, |rule| rule.capacity);
            let nights = if good.decay_rate > 0.0 { (1.0 / good.decay_rate).min(PAYBACK_CAP_DAYS) } else { PAYBACK_CAP_DAYS };
            let nights = nights.max(1.0);
            for tier in value_curve(&stock, service, factuals, &|good| market.price(good)) {
                let limit = tier.value * nights * STORAGE_BID_SHARE;
                if limit < MIN_PRICE || tier.units <= 0.0 {
                    continue;
                }
                let spend_est = if nights > 1.0 { limit.min(market.price(service).max(MIN_PRICE)) } else { limit };
                let units = tier.units.ceil().min((cash_left / spend_est).floor());
                if units < MIN_LOT {
                    continue;
                }
                cash_left -= units * spend_est;
                if let Some(row) = stock.iter_mut().find(|row| row.0 == tier.good) {
                    row.1 = (row.1 - units * capacity).max(0.0);
                }
                orders.push(BuyOrder { good: service, max_price: limit, units });
            }
        }
        orders
    }

    /// # Record Storage
    ///
    /// Books `units` of storage service `service` bought for `paid` coin. The
    /// units are not a lot: they are not stock to resell, they decay tonight
    /// on the cover they give. The coin comes off the next settled day's net.
    /// Does nothing for no units. Returns nothing.
    pub fn record_storage(&mut self, service: usize, units: f64, paid: f64) {
        if units <= 0.0 || !paid.is_finite() {
            return;
        }
        *self.stats.storage_units.entry(service).or_insert(0.0) += units;
        *self.stats.storage_paid.entry(service).or_insert(0.0) += paid;
        self.stats.storage_spend += paid;
        self.pending_storage += paid;
    }

    /// # Close Day
    ///
    /// Settles the market day after the shops: books the sales, moves the
    /// references and updates the streaks.
    ///
    /// `sold` is the units and coin value the host sold of a good today. Sales
    /// are met from the held lot, and no more than it, at its cost basis.
    /// The day's net is the revenue less the basis of what sold and of what
    /// rotted since the last settlement, and moves the smoothed profit. It
    /// resets [`Self::idle_days`] when the module traded or holds a whole unit
    /// of stock, and otherwise adds a day. A smoothed loss with a lifetime
    /// loss adds a day to [`Self::loss_days`], and anything else clears it.
    /// Every reference then moves [`REFERENCE_ALPHA`] of the way to the
    /// good's price. Returns the cost basis of the goods sold, which the host
    /// books as the cost of its sales.
    pub fn close_day(&mut self, sold: &dyn Fn(usize) -> (f64, f64), market: &Market, factuals: &Factuals) -> f64 {
        let mut revenue = 0.0;
        let mut cogs = 0.0;
        for (&good, lot) in self.lots.iter_mut() {
            let (units, value) = sold(good);
            if units <= 0.0 || lot.held_qty <= 0.0 {
                continue;
            }
            let taken = units.min(lot.held_qty);
            let paid = value * taken / units;
            revenue += paid;
            cogs += taken * lot.cost_basis;
            // Stats: units bought today sell first, the rest come from the carried lot.
            let same = taken.min(self.bought_today.get(&good).copied().unwrap_or(0.0));
            let carried = taken - same;
            let basis = lot.cost_basis;
            let age = self.carried_age.get(&good).copied().unwrap_or(lot.age_days);
            let row = self.stats.by_good.entry(good).or_default();
            row.sold.add(taken, paid, taken * basis);
            row.same_day_units += same;
            if same > 0.0 {
                self.stats.same_day.add(same, paid * same / taken, same * basis);
            }
            if carried > 0.0 {
                let at = AGE_BUCKET_TOPS.iter().position(|&top| age <= top).unwrap_or(AGE_BUCKET_TOPS.len());
                self.stats.carried[at].add(carried, paid * carried / taken, carried * basis);
                if at == AGE_BUCKET_TOPS.len() {
                    row.stale_units += carried;
                }
            }
            lot.held_qty -= taken;
            self.sold_units += taken;
            self.traded_today = true;
        }
        // What survived the day's sales, against what was held when storage was sized.
        if self.stock_at_storage >= MIN_LOT {
            let seen = (self.stock_units() / self.stock_at_storage).clamp(0.0, 1.0);
            let prior = self.overnight_seen.unwrap_or(seen);
            self.overnight_seen = Some(prior + OVERNIGHT_SHARE_ALPHA * (seen - prior));
        }
        self.stock_at_storage = 0.0;
        self.day_net = revenue - cogs - self.pending_loss - self.pending_storage;
        self.pending_loss = 0.0;
        self.pending_storage = 0.0;
        self.lifetime_net += self.day_net;
        self.ema_profit += PROFIT_ALPHA * (self.day_net - self.ema_profit);
        self.age_days = self.age_days.saturating_add(1);
        self.idle_days = if self.traded_today || self.stock_units() >= MIN_LOT { 0 } else { self.idle_days.saturating_add(1) };
        self.traded_today = false;
        self.loss_days = if self.ema_profit < -EPS && self.lifetime_net < 0.0 { self.loss_days.saturating_add(1) } else { 0 };
        for (&good, reference) in self.references.iter_mut() {
            if is_storable(factuals, market, good) {
                let price = market.price(good);
                *reference += REFERENCE_ALPHA * (price - *reference);
            }
        }
        cogs
    }

    /// # Should Close
    ///
    /// Whether the module has run out of reason to stay open: no trade and no
    /// stock for [`IDLE_GRACE_DAYS`], a smoothed loss for [`LOSS_GRACE_DAYS`]
    /// with no stock left to run down, or trading equity under
    /// [`MIN_VIABLE_EQUITY`] for [`LOW_CAPITAL_GRACE_DAYS`], a zombie that
    /// closes whatever stock it still holds, and is liquidated to its owners.
    pub fn should_close(&self) -> bool {
        self.idle_days >= IDLE_GRACE_DAYS
            || (self.loss_days >= LOSS_GRACE_DAYS && self.stock_units() < MIN_LOT)
            || self.low_capital_days >= LOW_CAPITAL_GRACE_DAYS
    }

    /// # Reserve Need
    ///
    /// Working capital to hold back from owner payouts: [`RESERVE_SHARE`] of
    /// the host's `cash` plus the held stock at today's prices, never more than
    /// `cash`. A good `factuals` does not know counts for nothing.
    pub fn reserve_need(&self, cash: f64, market: &Market, factuals: &Factuals) -> f64 {
        if !self.enabled {
            return 0.0;
        }
        let cash = match self.capital_budget {
            Some(cap) => cash.max(0.0).min(cap.max(0.0)),
            None => cash.max(0.0),
        };
        let stock: f64 = self
            .lots
            .iter()
            .filter(|&(&good, _)| factuals.get_good(good).is_some())
            .map(|(&good, lot)| lot.held_qty * market.price(good))
            .sum();
        (RESERVE_SHARE * (cash + stock)).min(cash)
    }

    /// # Founding Terms
    ///
    /// The market's dips as a founding candidate, or `None` when there is no
    /// dip worth a merchant.
    ///
    /// For each storable good `allowed` lets a new firm sell, with a price
    /// under the market's recent price, see
    /// [`crate::game::market::MarketGood::recent_price`], by more than its carry
    /// hurdle, the edge a unit is worth is the recent price less the price
    /// grossed up by the hurdle. Its units are the posted supply times
    /// [`MAX_SUPPLY_SHARE`], scaled from [`SURPLUS_BASE_SHARE`] up to all of
    /// it by how much of the offer demand did not seek, see
    /// `MarketGood::sought_avg`, whole units, at least one. The profit is
    /// units times edge and the spend is units times price, summed over the
    /// dips. In a flat market no good has an edge, so there are no terms.
    pub fn founding_terms(market: &Market, factuals: &Factuals, allowed: &dyn Fn(usize) -> bool) -> Option<FoundingTerms> {
        let (mut profit, mut spend, mut batch) = (0.0, 0.0, f64::INFINITY);
        let mut opportunities = 0;
        for good in market.priced_goods() {
            if !is_storable(factuals, market, good) || !allowed(good) {
                continue;
            }
            let (Some(row), Some(info)) = (market.goods.get(&good), factuals.get_good(good)) else { continue };
            let price = market.price(good);
            if row.recent_price <= 0.0 || price <= 0.0 || row.offered < MIN_LOT {
                continue;
            }
            let edge = row.recent_price - price * (1.0 + Self::carry_hurdle(info.decay_rate));
            if edge <= 0.0 {
                continue;
            }
            let surplus = ((row.offered - row.sought_avg) / row.offered).clamp(0.0, 1.0);
            let scale = SURPLUS_BASE_SHARE + (1.0 - SURPLUS_BASE_SHARE) * surplus;
            let units = (row.offered * MAX_SUPPLY_SHARE * scale).floor().max(MIN_LOT).min(row.offered.floor());
            profit += units * edge;
            spend += units * price;
            batch = batch.min(price * units.min(FIRST_BATCH_MAX_UNITS));
            opportunities += 1;
        }
        (profit > 0.0 && spend > 0.0 && batch.is_finite()).then_some(FoundingTerms { profit, spend, batch, opportunities })
    }

    /// # Founding Score
    ///
    /// The return on spend of the market's dips, see [`Self::founding_terms`]:
    /// 0 when there is nothing to trade.
    pub fn founding_score(market: &Market, factuals: &Factuals, allowed: &dyn Fn(usize) -> bool) -> f64 {
        Self::founding_terms(market, factuals, allowed).map_or(0.0, |terms| terms.score())
    }
}
