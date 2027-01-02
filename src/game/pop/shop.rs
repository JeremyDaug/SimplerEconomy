//! Shopping helpers and free functions for pops.
//!
//! ShopStop, Walk, ShopBook, and the free functions that drive
//! the buy path. Split from pop.rs.

use super::Pop;
use crate::game::actor::Actor;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::market::Market;
use crate::game::process::{Process, ProcessInput};
use crate::game::config::PopConfig;
use crate::game::desire::Desire;
use crate::game::job::JobLine;
use std::collections::{VecDeque};
use crate::game::util::HashMap;
use crate::game::config::{
    BULK_HAUL_SHARE,
    BUY_OVERSHOOT,
    CURRENCY_STEP,
    PLAN_OFFER_DWARF,
    PLAN_RUN_NEAR,
    PLAN_SALABILITY_NAY,
    PLAN_SALABILITY_YAY,
    PLAN_SELL_NAY,
    PLAN_SELL_YAY,
    PLAN_SOL_NAY_CAP,
    PLAN_SOL_VOTE,
    PLAN_STOCK_COVER,
    TRANSACTION_COST,
};
use crate::game::desire::DesireTargetType;
use crate::game::good::TIME;
use crate::game::market::MarketGood;
use crate::game::process::{InputType, fold_bucket_claims, split_units};
use crate::game::util::whole_units_up;
use rand::RngCore;
use rand::seq::SliceRandom;
use super::SellOffer;
use super::plan::{line_value, market_price, optional_keeps_value, spent_input_value};
use super::subsistence::{SubsistenceCache, subsistence_options};


/// Why a pop stopped buying.
///
/// [`buy_from_offers`] writes this on each pop that shops.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShopStop {
    /// The pop has not shopped.
    Idle,
    /// The walk finished.
    Finished,
    /// The purse could not pay the next unit of `good`.
    Purse { good: usize },
    /// Transport cover could not move the next unit of `good`.
    Transport { good: usize },
    /// Money remains and this desire tier is still short.
    ///
    /// Tier 0 is basic, 1 is common, and 2 is luxury.
    Short { tier: u8 },
    /// Savings of this many days of basic desires was not reached.
    Savings { days: f64 },
}

impl ShopStop {
    /// # Label
    ///
    /// Short text for this stop.
    ///
    /// `good_name` names a good id. Returns `idle`, `finished`, `purse` and
    /// the good, `transport` and the good, `short` and the tier, or
    /// `savings` and the day count.
    pub fn label(self, good_name: impl Fn(usize) -> String) -> String {
        match self {
            Self::Idle => "idle".to_string(),
            Self::Finished => "finished".to_string(),
            Self::Purse { good } => format!("purse {}", good_name(good)),
            Self::Transport { good } => format!("transport {}", good_name(good)),
            Self::Short { tier } => format!("short {}", tier_name(tier)),
            Self::Savings { days } => format!("savings {}", day_count(days)),
        }
    }
}

/// # Tier Name
///
/// The desire tier `tier` names in a stop label.
///
/// 0 is basic, 1 is common, and 2 is luxury. Any other tier is its number.
/// Returns that word.
fn tier_name(tier: u8) -> String {
    match tier {
        0 => "basic".to_string(),
        1 => "common".to_string(),
        2 => "luxury".to_string(),
        other => other.to_string(),
    }
}

/// # Day Count
///
/// `days` with a trailing fraction dropped when it is a whole number.
///
/// A non-finite value is printed as it is. Returns that text.
fn day_count(days: f64) -> String {
    if days.is_finite() && (days - days.round()).abs() < 1e-9 {
        format!("{}", days.round() as i64)
    } else {
        format!("{days}")
    }
}

/// How far one shopping step got.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// The step finished. The next step may start.
    Done,
    /// The next unit of `good` could not be paid. The rest of the walk stops.
    Broke { good: usize, halt: Halt },
    /// Money remains and this step is still short. Later phases do not start.
    Short,
}

impl Walk {
    /// # Is Broke
    ///
    /// Whether this step stopped on a purse or a haul.
    ///
    /// Returns that check.
    fn is_broke(self) -> bool {
        matches!(self, Self::Broke { .. })
    }
}

/// Which budget stopped a purchase.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Halt {
    /// Loose tender could not pay the next unit.
    Purse,
    /// Transport cover could not move the next unit.
    Transport,
}

/// Units moved by one buy, and how that buy ended.
pub(crate) struct Take {
    pub(crate) units: f64,
    walk: Walk,
}

/// Loose stock a buyer can spend.
///
/// Pops and firms both shop through this. `available` is the unreserved
/// quantity. `stacks` is every good that still has some.
trait Stock {
    /// The actor spending this stock.
    fn actor(&self) -> Actor;
    /// Unreserved units of `good`. A missing good is 0.
    fn available(&self, good: usize) -> f64;
    /// Goods with unreserved stock, as `(good, units)`.
    fn stacks(&self) -> Vec<(usize, f64)>;

    /// # Checking Available
    ///
    /// Primary checking balance spendable as [good] in [market], or 0.
    fn checking_available(&self, good: usize, market: &Market) -> f64 {
        let _ = (good, market);
        0.0
    }
}

impl Stock for Pop {
    fn actor(&self) -> Actor {
        Actor::Pop(self.id)
    }

    fn checking_available(&self, good: usize, market: &Market) -> f64 {
        if market.principal() == Some(good) {
            self.checking_balance().max(0.0)
        } else {
            0.0
        }
    }

    fn available(&self, good: usize) -> f64 {
        Pop::available(self, good)
    }

    fn stacks(&self) -> Vec<(usize, f64)> {
        self.property
            .iter()
            .filter_map(|(&good, row)| {
                let open = row.available();
                (open > 0.0).then_some((good, open))
            })
            .collect()
    }
}

impl Stock for Firm {
    fn actor(&self) -> Actor {
        Actor::Firm(self.id)
    }

    fn checking_available(&self, good: usize, market: &Market) -> f64 {
        if market.principal() == Some(good) {
            self.checking_balance().max(0.0)
        } else {
            0.0
        }
    }

    fn available(&self, good: usize) -> f64 {
        self.property.get(&good).map(|row| row.available()).unwrap_or(0.0)
    }

    fn stacks(&self) -> Vec<(usize, f64)> {
        self.property
            .iter()
            .filter_map(|(&good, row)| {
                let open = row.available();
                (open > 0.0).then_some((good, open))
            })
            .collect()
    }
}

/// The market, the open offers, the book, and the seller draws for one market day.
pub(crate) struct ShopCtx<'a> {
    /// Prices the goods and supplies the tender.
    pub(crate) market: &'a Market,
    /// Supplies processes and goods.
    pub(crate) factuals: &'a Factuals,
    /// Offers still open. Purchases lower them and coins paid raise them.
    pub(crate) offers: &'a mut Vec<SellOffer>,
    /// Where each good's and each seller's offers sit in `offers`.
    pub(crate) index: &'a mut OfferIndex,
    /// The subsistence options and cost prices on `market`, built once for
    /// a pop shop. A firm shop has none.
    pub(crate) subsistence: Option<SubsistenceCache<'a>>,
    /// Bids, completed exchanges, later listings, and payments so far.
    pub(crate) book: ShopBook,
    /// Draws for [`pick_seller`].
    pub(crate) rng: &'a mut dyn RngCore,
    /// True when the buyer filling this book is a firm.
    pub(crate) buyer_firm: bool,
    /// The actor filling this book. Bids land on its `day_sought`.
    pub(crate) buyer: Actor,
    /// Firms that can sell, listed before the firm now shopping.
    ///
    /// A pop shop passes every firm here. The firm that is shopping is in
    /// neither slice.
    pub(crate) firms_before: &'a mut [Firm],
    /// Firms that can sell, listed after the firm now shopping.
    pub(crate) firms_after: &'a mut [Firm],
    /// The nation on this market, when one can sell public-provision offers.
    pub(crate) nation: Option<&'a mut crate::game::nation::Nation>,
}

/// # Offer Index
///
/// Where each good's offers, and each seller's offer of a good, sit in a
/// market day's offer list, so a meeting reads only that good's offers.
///
/// Positions are kept in ascending order, the order a scan of the whole list
/// meets them, so every pick sees its candidates in the same order and draws
/// the same seller. Offers are only appended or changed in place while the
/// day shops, never removed or reordered, so [`OfferIndex::sync`] adds the
/// offers appended since it last looked. A list shorter than the one indexed
/// is indexed again from the start.
#[derive(Default)]
pub(crate) struct OfferIndex {
    /// Offers indexed so far.
    seen: usize,
    /// Positions of the offers of each good.
    by_good: crate::game::util::FixedHashMap<usize, Vec<usize>>,
    /// Positions of each seller's offers of each good.
    by_seller: crate::game::util::FixedHashMap<(Actor, usize), Vec<usize>>,
    /// Each offer's ask, by position, once a meeting has read it. The asks
    /// and prices stand still while the day shops, so it is read once.
    asks: Vec<Option<f64>>,
}

impl OfferIndex {
    /// Indexes the offers appended to `offers` since the last call.
    pub(crate) fn sync(&mut self, offers: &[SellOffer]) {
        if offers.len() < self.seen {
            *self = OfferIndex::default();
        }
        for (at, offer) in offers.iter().enumerate().skip(self.seen) {
            self.by_good.entry(offer.good).or_default().push(at);
            self.by_seller.entry((offer.seller, offer.good)).or_default().push(at);
        }
        self.seen = offers.len();
    }

    /// Reads the ask of every offer of `good` not read yet: its seller's
    /// entry in [`Market::deal_asks`], or [`crate::game::deal::ask_price`]
    /// of `price` with no differential.
    fn read_asks(&mut self, offers: &[SellOffer], market: &Market, good: usize, price: f64, tick: f64) {
        self.asks.resize(self.seen, None);
        let Some(positions) = self.by_good.get(&good) else { return };
        for &at in positions {
            if self.asks[at].is_none() {
                let seller = offers[at].seller;
                self.asks[at] = Some(
                    market
                        .deal_asks
                        .get(&(seller, good))
                        .copied()
                        .unwrap_or_else(|| crate::game::deal::ask_price(price, 0.0, tick)),
                );
            }
        }
    }

    /// The ask [`OfferIndex::read_asks`] read for the offer at `at`.
    fn ask_at(&self, at: usize) -> f64 {
        self.asks[at].expect("the good's asks were read")
    }

    /// Goods with at least one offer listed, in no set order.
    fn listed_goods(&self) -> impl Iterator<Item = usize> + '_ {
        self.by_good.keys().copied()
    }

    /// Positions of the offers of `good`, ascending.
    pub(crate) fn of_good(&self, good: usize) -> &[usize] {
        self.by_good.get(&good).map_or(&[], |at| at.as_slice())
    }

    /// Positions of `seller`'s offers of `good`, ascending.
    pub(crate) fn of_seller(&self, seller: Actor, good: usize) -> &[usize] {
        self.by_seller.get(&(seller, good)).map_or(&[], |at| at.as_slice())
    }
}

/// The bids and completed exchanges from one market's pop shop.
#[derive(Default)]
pub(crate) struct ShopBook {
    /// Units bid, by good.
    pub sought: HashMap<usize, f64>,
    /// Units bid by pops, by good.
    pub pop_sought: HashMap<usize, f64>,
    /// Units bid by firms, by good.
    pub firm_sought: HashMap<usize, f64>,
    /// Units buyers would have bid whatever their purse, by good. A bid the
    /// purse cuts still counts here in full, see [`note_bid`].
    pub wanted: HashMap<usize, f64>,
    /// Units exchanged, by good.
    pub volume: HashMap<usize, f64>,
    /// Units bought by pops, by good.
    pub pop_bought: HashMap<usize, f64>,
    /// Units bought by firms, by good.
    pub firm_bought: HashMap<usize, f64>,
    /// Units sold by pops, by good.
    pub pop_sold: HashMap<usize, f64>,
    /// Units sold by firms, by good.
    pub firm_sold: HashMap<usize, f64>,
    /// Units listed after the morning post, by good.
    pub raised: HashMap<usize, f64>,
    /// Currency units paid from one actor to another, by good.
    pub paid: HashMap<usize, f64>,
    /// Trade values, meetings and buyer outcomes, see [`crate::game::deal::DealDay`].
    pub deal: crate::game::deal::DealDay,
    /// Mid-trade special-offer concessions recorded today for relation/reputation updates.
    pub special_offers: Vec<crate::game::relations::SpecialOfferRecord>,
}

impl ShopBook {
    /// # Note Sought
    ///
    /// Adds `amount` to the bid for `good`.
    ///
    /// A non-positive amount is left out. The same good's bids add.
    fn note_sought(&mut self, good: usize, amount: f64) {
        self.note_sought_as(good, amount, false);
    }

    /// # Note Sought As
    ///
    /// Adds `amount` to the bid for `good`, tagged by who bid.
    ///
    /// `firm` is true when a firm is the buyer. A non-positive amount is
    /// left out. The same good's bids add, in the total and in the side.
    fn note_sought_as(&mut self, good: usize, amount: f64, firm: bool) {
        if amount > 0.0 {
            *self.sought.entry(good).or_insert(0.0) += amount;
            if firm {
                *self.firm_sought.entry(good).or_insert(0.0) += amount;
            } else {
                *self.pop_sought.entry(good).or_insert(0.0) += amount;
            }
        }
    }

    /// # Note Exchange
    ///
    /// Adds one completed purchase.
    ///
    /// `units` of `good` add to the volume. A non-positive amount is left out.
    fn note_exchange(&mut self, good: usize, units: f64) {
        self.note_exchange_as(good, units, false, false);
    }

    /// # Note Exchange As
    ///
    /// Adds one completed purchase, tagged by who bought and who sold.
    ///
    /// `units` of `good` add to the volume and to the buyer and seller
    /// sides. A non-positive amount is left out.
    fn note_exchange_as(&mut self, good: usize, units: f64, buyer_firm: bool, seller_firm: bool) {
        if units > 0.0 {
            *self.volume.entry(good).or_insert(0.0) += units;
            if buyer_firm {
                *self.firm_bought.entry(good).or_insert(0.0) += units;
            } else {
                *self.pop_bought.entry(good).or_insert(0.0) += units;
            }
            if seller_firm {
                *self.firm_sold.entry(good).or_insert(0.0) += units;
            } else {
                *self.pop_sold.entry(good).or_insert(0.0) += units;
            }
        }
    }

    /// # Note Raised
    ///
    /// Adds `units` of `good` listed after the morning post.
    ///
    /// A non-positive amount is left out. The same good's listings add.
    fn note_raised(&mut self, good: usize, units: f64) {
        if units > 0.0 {
            *self.raised.entry(good).or_insert(0.0) += units;
        }
    }

    /// # Note Paid
    ///
    /// Adds `units` of currency `good` paid from one actor to another.
    ///
    /// A non-positive amount is left out. The same good's payments add.
    pub(crate) fn note_paid(&mut self, good: usize, units: f64) {
        if units > 0.0 {
            *self.paid.entry(good).or_insert(0.0) += units;
        }
    }

    /// # Absorb
    ///
    /// Adds `other`'s bids, exchanges, later listings, and payments onto
    /// this book.
    ///
    /// Amounts of the same good add. A non-positive amount is left out.
    /// The call takes `other`.
    pub(crate) fn absorb(&mut self, other: ShopBook) {
        for (good, amount) in &other.pop_sought {
            self.note_sought_as(*good, *amount, false);
        }
        for (good, amount) in &other.firm_sought {
            self.note_sought_as(*good, *amount, true);
        }
        for (good, amount) in other.wanted {
            if amount > 0.0 {
                *self.wanted.entry(good).or_insert(0.0) += amount;
            }
        }
        for (good, amount) in &other.sought {
            let sided = other.pop_sought.get(good).copied().unwrap_or(0.0)
                + other.firm_sought.get(good).copied().unwrap_or(0.0);
            if *amount > sided + 1e-9 {
                self.note_sought(*good, *amount - sided);
            }
        }
        for (good, amount) in other.volume {
            if amount > 0.0 {
                *self.volume.entry(good).or_insert(0.0) += amount;
            }
        }
        for (good, amount) in other.pop_bought {
            if amount > 0.0 {
                *self.pop_bought.entry(good).or_insert(0.0) += amount;
            }
        }
        for (good, amount) in other.firm_bought {
            if amount > 0.0 {
                *self.firm_bought.entry(good).or_insert(0.0) += amount;
            }
        }
        for (good, amount) in other.pop_sold {
            if amount > 0.0 {
                *self.pop_sold.entry(good).or_insert(0.0) += amount;
            }
        }
        for (good, amount) in other.firm_sold {
            if amount > 0.0 {
                *self.firm_sold.entry(good).or_insert(0.0) += amount;
            }
        }
        for (good, amount) in other.raised {
            self.note_raised(good, amount);
        }
        for (good, amount) in other.paid {
            self.note_paid(good, amount);
        }
        self.deal.absorb(other.deal);
        self.special_offers.extend(other.special_offers);
    }
}

/// # Note Bid
///
/// Adds the part of a bid for `good` that the buyer can pay to `ctx`.
///
/// `stock` is the buyer and `want` the units it would take. `below`
/// leaves out tender at least that durable, as the take that follows
/// does. The buyer can pay [`units_affordable`] of its [`purse_value`] at
/// [`Market::price`], on [`buy_step`]. The smaller of `want` and that is
/// noted with [`ShopBook::note_sought_as`], so a want the purse cannot pay
/// is not a shortage. The whole `want` goes in [`ShopBook::wanted`] as a
/// hint of demand. The buyer's own record of what it sought is not cut.
fn note_bid(ctx: &mut ShopCtx<'_>, stock: &dyn Stock, good: usize, want: f64, below: Option<f64>) {
    let (market, factuals) = (ctx.market, ctx.factuals);
    let purse = purse_value(stock, market, factuals, good, below);
    let afford = units_affordable(purse, market.price(good), buy_step(market, factuals, good));
    ctx.book.note_sought_as(good, want.min(afford), ctx.buyer_firm);
    if want > 0.0 {
        *ctx.book.wanted.entry(good).or_insert(0.0) += want;
    }
}

/// # Buy From Offers
///
/// Pops buy from `offers`, in an order `rng` shuffles.
///
/// `pops` are the market's pops. `market` prices the goods and supplies the
/// tender. `factuals` supplies processes and goods. `rng` draws the
/// shopping order once, before any purchase, and then each seller. Each pop finishes its walk before the next pop starts: production
/// inputs, basic desires, one day of basic savings, common desires, three
/// days of basic savings, then one luxury level and its savings. The first
/// finished luxury level saves five days and each later level adds the
/// step [`luxury_save_days`] names.
/// No tender buys nothing, and those pops stay [`ShopStop::Idle`]. A pop
/// does not buy its own offer. A bid is recorded before its take, at what
/// the purse can pay, see [`note_bid`]. The take is capped by the bid it
/// would have been, then by the purse and by transport cover. Each
/// pop that shops stores why it stopped on [`Pop::shop_stop`]. Returns the
/// bids and the completed exchanges.
pub(crate) fn buy_from_offers(
    pops: &mut [Pop], firms: &mut [Firm], market: &Market, factuals: &Factuals,
    offers: &mut Vec<SellOffer>, rng: &mut dyn RngCore,
) -> ShopBook {
    buy_from_offers_with(pops, firms, None, market, factuals, offers, &mut OfferIndex::default(), rng)
}

/// [`buy_from_offers`] with the day's [`OfferIndex`] for `offers`, which
/// the firm shops before it already built.
pub(crate) fn buy_from_offers_with(
    pops: &mut [Pop], firms: &mut [Firm], nation: Option<&mut crate::game::nation::Nation>,
    market: &Market, factuals: &Factuals,
    offers: &mut Vec<SellOffer>, index: &mut OfferIndex, rng: &mut dyn RngCore,
) -> ShopBook {
    // No tender, so nothing can be paid.
    if market.currencies.is_empty() {
        return ShopBook::default();
    }
    // The day's rng shuffles the shopping order, so no pop goes first every day.
    let mut order: Vec<usize> = (0..pops.len()).collect();
    order.shuffle(rng);
    let mut none: [Firm; 0] = [];
    let mut ctx = ShopCtx {
        market,
        factuals,
        offers,
        index,
        subsistence: Some(SubsistenceCache::new(factuals, Some(market))),
        book: ShopBook::default(),
        rng,
        buyer_firm: false,
        buyer: Actor::Pop(0),
        firms_before: firms,
        firms_after: &mut none,
        nation,
    };
    for buyer_at in order {
        ctx.buyer = Actor::Pop(pops[buyer_at].id);
        shop_one(pops, buyer_at, &mut ctx);
    }
    ctx.book
}

/// # Shop Firm
///
/// Buys one firm's inputs from the open offers.
///
/// `firm` is the buyer. `firms_before` and `firms_after` are the other
/// sellers. `pops` are the pop sellers. `market` prices the goods.
/// `factuals` supplies the processes. `offers` are already posted. `rng`
/// draws the seller. Each input's need is summed over the firm's lines, so
/// lines that spend the same good bid for all of it together, and each good
/// is bought once. An open line's ask is [`funded_iterations`]. A set
/// target is that many iterations. The durable inputs, capital and factors,
/// are bought first, most durable first, see [`sort_durable_first`], then
/// each listed optional capital or factor that keeps its value. Then
/// each line's runs are cut to the durable inputs it holds, see
/// [`durable_runs`], which reads only required durables, and only those
/// runs buy the inputs they destroy or consume, most durable first, then any
/// optional they spend. Time is not bought. A
/// listed optional is bought only when [`optional_keeps_value`] keeps it.
/// Each uncovered need rounds up onto the buy step. A good the purse or the
/// market cannot cover is left short and the other goods are still bought.
/// After those needs are bought, the shop asks for a buffer of each
/// required input that was covered, [`input_buffer_share`] of its need up
/// to [`buffer_target`], except a good two or more lines spend that was
/// short on `market`. Stock of an input the firm does not sell counts
/// toward that target, so a firm that holds it seeks no more. A short purse
/// on that extra does not stop the walk. No tender buys
/// nothing. The firm does not buy its own offer. Returns the bids and the
/// completed exchanges.
pub(crate) fn shop_firm(
    firm: &mut Firm, firms_before: &mut [Firm], firms_after: &mut [Firm], pops: &mut [Pop],
    market: &Market, factuals: &Factuals, offers: &mut Vec<SellOffer>, rng: &mut dyn RngCore,
) -> ShopBook {
    shop_firm_with(firm, firms_before, firms_after, pops, None, market, factuals, offers, &mut OfferIndex::default(), rng)
}

/// [`shop_firm`] with the day's [`OfferIndex`] for `offers`, kept across
/// every shop of the day.
pub(crate) fn shop_firm_with(
    firm: &mut Firm, firms_before: &mut [Firm], firms_after: &mut [Firm], pops: &mut [Pop],
    nation: Option<&mut crate::game::nation::Nation>,
    market: &Market, factuals: &Factuals, offers: &mut Vec<SellOffer>, index: &mut OfferIndex,
    rng: &mut dyn RngCore,
) -> ShopBook {
    if market.currencies.is_empty() {
        return ShopBook::default();
    }
    let mut ctx = ShopCtx {
        market,
        factuals,
        offers,
        index,
        subsistence: None,
        book: ShopBook::default(),
        rng,
        buyer_firm: true,
        buyer: Actor::Firm(firm.id),
        firms_before,
        firms_after,
        nation,
    };
    let mut claimed: HashMap<usize, f64> = HashMap::default();
    for (&good, row) in &firm.property {
        if row.reserve > 0.0 {
            claimed.insert(good, row.reserve);
        }
    }
    // What the firm's own lines will make today counts as claimed stock.
    for (good, units) in firm.own_supply(factuals) {
        *claimed.entry(good).or_insert(0.0) += units;
    }
    // Reserved units of a bucket's other members cover its current good.
    fold_bucket_claims(firm.production_lines().filter_map(|line| factuals.get_process(line.process)), &mut claimed);
    let lines: Vec<(usize, Option<f64>, Vec<usize>)> = firm
        .production_lines()
        .enumerate()
        .map(|(at, line)| (line.process, firm.run_target(at), line.inputs.clone()))
        .collect();
    let mut plans: Vec<(&Process, f64, Vec<usize>)> = Vec::new();
    for (process_id, target, listed) in lines {
        let Some(process) = factuals.get_process(process_id) else {
            continue;
        };
        let iterations = shop_iterations(firm, process, target, market, factuals);
        if iterations > 0.0 {
            plans.push((process, iterations, listed));
        }
    }
    // A bucket's need is spread over its members by the day's split.
    let splits = slot_splits(plans.iter().map(|(process, _, _)| *process));
    // Lines that spend the same good bid for the sum of their needs, so two
    // lines of 50 labor each ask for 100. Lines that need each required good
    // are counted for the buffer.
    let mut users: HashMap<usize, u32> = HashMap::default();
    // The durable inputs go first, capital and factors, most durable first,
    // so a run has its tools before it buys what it spends.
    let mut durable: Vec<(usize, f64)> = Vec::new();
    for (process, iterations, _) in &plans {
        for input in &process.inputs {
            if input.good == TIME || input.is_optional() {
                continue;
            }
            match input.input_type {
                InputType::Capital => add_need(&mut durable, input.good, iterations * input.amount),
                InputType::Factor => add_need(&mut durable, input.good, input.amount),
                _ => continue,
            }
            *users.entry(input.good).or_insert(0) += 1;
        }
    }
    sort_durable_first(&mut durable, factuals);
    // A good the purse or the haul cannot cover is left short. The other
    // goods are still bought, so a later line is not dropped for it.
    for &(good, need) in &durable {
        let _ = buy_firm_slot(firm, pops, &mut ctx, &mut claimed, &splits, good, need);
    }
    // A listed optional capital or factor that keeps its value comes next,
    // before what the runs spend, when the purse allows. It never cuts a
    // run: a line without it runs at its rate without it.
    let mut optional_durable: Vec<(usize, f64)> = Vec::new();
    for (process, iterations, listed) in &plans {
        for input in &process.inputs {
            if input.good == TIME || !input.is_optional() || !listed.contains(&input.good) {
                continue;
            }
            let need = match input.input_type {
                InputType::Capital => iterations * input.amount,
                InputType::Factor => input.amount,
                _ => continue,
            };
            if optional_keeps_value(process, input, Some(market)) {
                add_need(&mut optional_durable, input.good, need);
            }
        }
    }
    sort_durable_first(&mut optional_durable, factuals);
    for &(good, need) in &optional_durable {
        let _ = buy_firm_slot(firm, pops, &mut ctx, &mut claimed, &splits, good, need);
    }
    // Each line's runs are cut to the durable inputs it now holds, and only
    // those runs buy what they spend.
    let mut held: HashMap<usize, f64> = durable.iter().map(|&(good, _)| (good, firm.holding(good))).collect();
    // A bucket slot's runs count every member held.
    for (process, _, _) in &plans {
        for input in process.inputs.iter().filter(|input| input.is_bucket()) {
            for &good in input.members() {
                held.entry(good).or_insert_with(|| firm.holding(good));
            }
        }
    }
    let mut required: Vec<(usize, f64)> = Vec::new();
    let mut optional: Vec<(usize, f64)> = Vec::new();
    for (process, iterations, listed) in &plans {
        let runs = durable_runs(process, *iterations, &mut held);
        if runs <= 0.0 {
            continue;
        }
        for input in &process.inputs {
            if input.good == TIME {
                continue;
            }
            let need = if matches!(input.input_type, InputType::Factor) {
                input.amount
            } else {
                runs * input.amount
            };
            if !input.is_optional() {
                if matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
                    add_need(&mut required, input.good, need);
                    *users.entry(input.good).or_insert(0) += 1;
                }
            } else if listed.contains(&input.good)
                && !matches!(input.input_type, InputType::Capital | InputType::Factor)
                && optional_keeps_value(process, input, Some(market))
            {
                add_need(&mut optional, input.good, need);
            }
        }
    }
    sort_durable_first(&mut required, factuals);
    for &(good, need) in &required {
        let _ = buy_firm_slot(firm, pops, &mut ctx, &mut claimed, &splits, good, need);
    }
    for &(good, need) in &optional {
        let _ = buy_firm_slot(firm, pops, &mut ctx, &mut claimed, &splits, good, need);
    }
    // Research is a running cost, after the runs' inputs and before the buffer.
    let _ = buy_research(firm, pops, &mut ctx);
    // The buffer is spare. A short purse leaves it and shops the next
    // input. A good two or more lines share that was short on the market
    // gets no buffer, so it does not stack on a summed need that others
    // also want. Once the firm holds the need and its buffer it seeks no
    // more of the good: stock of an input it does not sell counts, reserved
    // or not.
    let outputs = firm.produced_goods(factuals);
    for &(good, recipe) in durable.iter().chain(required.iter()) {
        let shared = users.get(&good).is_some_and(|&count| count >= 2);
        if shared && market.goods.get(&good).is_some_and(|row| row.short_days > 0) {
            continue;
        }
        // An uncovered recipe was already sought. The buffer is only the extra.
        let covered = claimed.get(&good).copied().unwrap_or(0.0);
        if covered + 1e-9 < recipe {
            continue;
        }
        let share = input_buffer_share(factuals, good, firm.deal.bid_fill.get(&good).copied());
        if share <= 0.0 {
            continue;
        }
        if !outputs.contains(&good) {
            claimed.insert(good, covered.max(firm.holding(good)));
        }
        let lasting = durable.iter().any(|&(row, _)| row == good);
        let target = buffer_target(recipe, share, buy_step(market, factuals, good), lasting);
        let _ = buy_firm_input(firm, pops, &mut ctx, &mut claimed, good, target, false);
    }
    ctx.book
}

/// # Buy Research
///
/// Buys the research `firm`'s budget pays for today.
///
/// A firm with no [`Firm::research_budget`], a world with no research
/// good, see [`Factuals::research_goods`], or a firm with nothing left to
/// research, see [`Firm::research_targets`] over the market's tech, buys
/// none. Of the research goods for sale, the firm may buy general research
/// and specialized research that suits at least one of its targets, see
/// [`Factuals::research_suits`]. It does not buy specialized research that
/// suits none of them.
///
/// The budget is one budget, in coin. The research the firm already holds,
/// each research good at its market price, comes off it first. The goods it
/// may buy go in ascending id order, and each takes as much of the coin
/// left as it can: the coin left over its market price, rounded down to the
/// good's [`buy_step`], so the firm never spends past its budget in total.
/// What it buys comes off the coin left at the market price. Each good is
/// bid through [`note_bid`] and bought at the market price from any seller,
/// never through the firm's deal bid, so the firm pays no more than the
/// normal price. The purse caps the take, so a short day buys less and the
/// budget stays as it is. With one research good this is the budget over
/// the price, less what it holds, as before. The research held is turned
/// into experience later in the day, see
/// [`crate::game::techtree::TechTree::research`]. Returns how the last take
/// ended.
fn buy_research(firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>) -> Walk {
    let goods = ctx.factuals.research_goods();
    if goods.is_empty() || firm.research_budget <= 0.0 {
        return Walk::Done;
    }
    let targets = firm.research_targets(ctx.factuals, &ctx.market.tech);
    if targets.is_empty() {
        return Walk::Done;
    }
    let priced = |good: usize| {
        let price = ctx.market.price(good);
        (price.is_finite() && price > 0.0).then_some(price)
    };
    let held: f64 = goods
        .iter()
        .filter_map(|&good| priced(good).map(|price| firm.holding(good).max(0.0) * price))
        .sum();
    let mut left = firm.research_budget - held;
    let mut walk = Walk::Done;
    for good in goods {
        if !ctx.factuals.is_for_sale(good) {
            continue;
        }
        let suited = ctx.factuals.get_good(good).is_some_and(|spec| spec.categories.is_empty())
            || targets.iter().any(|&tech| ctx.factuals.research_suits(good, tech));
        if !suited {
            continue;
        }
        let Some(price) = priced(good) else {
            continue;
        };
        let step = buy_step(ctx.market, ctx.factuals, good);
        let want = grid_down((left / price).max(0.0), step);
        if want <= 0.0 {
            continue;
        }
        note_bid(ctx, &*firm, good, want, None);
        firm.note_sought(good, want);
        let take = take_firm_meetings(firm, pops, ctx, good, want, None, &mut None);
        left -= take.units.max(0.0) * price;
        walk = take.walk;
        if matches!(walk, Walk::Broke { .. }) {
            break;
        }
    }
    walk
}

/// # Buffer Target
///
/// The units of a good a firm holds with its buffer.
///
/// `recipe` is the planned need, `share` the buffer share, see
/// [`input_buffer_share`], and `step` the good's buy step. A `lasting`
/// input, capital or a factor, bought in whole units, a step of 1 or more,
/// rounds the target down to a whole unit, so a buffer share under one unit
/// buys no extra tool. Any other input keeps the target as it is, and the
/// buy rounds it up. The target is never under `recipe`. Returns that
/// target.
pub(crate) fn buffer_target(recipe: f64, share: f64, step: f64, lasting: bool) -> f64 {
    let target = recipe * (1.0 + share.max(0.0));
    if lasting && step >= 1.0 { recipe.max(target.floor()) } else { target }
}

/// # Sort Durable First
///
/// Orders `needs` most durable good first.
///
/// `factuals` supplies each good's durability, see [`Factuals::durability`],
/// and a missing good is the least durable. Equal durability keeps the
/// order the lines first named the goods.
pub(crate) fn sort_durable_first(needs: &mut [(usize, f64)], factuals: &Factuals) {
    needs.sort_by(|a, b| factuals.durability(b.0).total_cmp(&factuals.durability(a.0)));
}

/// # Durable Runs
///
/// The runs of `process`, up to `iterations`, that the durable inputs in
/// `held` cover.
///
/// Each required capital input covers its held units over its amount a
/// run, the way a run uses it. A required factor covers every run when any
/// of it is held, and none when none is. A bucket slot counts every member
/// in `held`, see [`ProcessInput::slot_units`], and its runs use the
/// members in [`ProcessInput::draw_order`]. A process with neither keeps all
/// `iterations`. The capital the runs use comes off `held`, so the next
/// line counts only what is left, and a factor stays for every line.
/// Returns those runs.
pub(crate) fn durable_runs(process: &Process, iterations: f64, held: &mut HashMap<usize, f64>) -> f64 {
    let mut runs = iterations.max(0.0);
    for input in &process.inputs {
        if input.good == TIME || input.is_optional() {
            continue;
        }
        let have = input.slot_units(held);
        match input.input_type {
            InputType::Capital if input.amount > 0.0 => runs = runs.min(have / input.amount),
            InputType::Factor if have <= 1e-9 => runs = 0.0,
            _ => {}
        }
    }
    for input in &process.inputs {
        if input.good != TIME && !input.is_optional() && matches!(input.input_type, InputType::Capital) {
            // A bucket slot uses its members in draw order.
            let mut used = runs * input.amount;
            for good in input.draw_order() {
                if let Some(left) = held.get_mut(&good) {
                    let take = left.max(0.0).min(used);
                    *left -= take;
                    used -= take;
                }
            }
        }
    }
    runs
}

/// # Input Buffer Share
///
/// The share of its planned need of `good` a firm buys on top as a buffer.
///
/// `fill` is the firm's recent buy fill of the good, see
/// [`crate::game::deal::DealBook::bid_fill`]; none reads as full. The share
/// is `firm.input_buffer_base`, a small pad every good keeps, plus
/// `firm.input_buffer_short * (1 - fill)` times the share of a unit that
/// survives `firm.input_buffer_hold_days` of rot, the good's durability to
/// that power, see [`Factuals::durability`]. So a good that is often short
/// keeps more, a lasting one keeps more, and one that rots in a day keeps
/// only the pad. `factuals` supplies the keys and the good. Returns that
/// share, at least 0.
pub(crate) fn input_buffer_share(factuals: &Factuals, good: usize, fill: Option<f64>) -> f64 {
    let config = &factuals.config.firm;
    let fill = fill.filter(|fill| fill.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0);
    let keep = factuals.durability(good).clamp(0.0, 1.0).powf(config.input_buffer_hold_days.max(0.0));
    (config.input_buffer_base + config.input_buffer_short * (1.0 - fill) * keep).max(0.0)
}

/// # Add Need
///
/// Adds `need` units of `good` to `needs`, onto the entry already there or
/// as a new entry at the end.
fn add_need(needs: &mut Vec<(usize, f64)>, good: usize, need: f64) {
    match needs.iter_mut().find(|(row, _)| *row == good) {
        Some((_, total)) => *total += need,
        None => needs.push((good, need)),
    }
}

/// # Shop Iterations
///
/// How many iterations this line shops for.
///
/// `Some(n)` is that count. `None` is [`funded_iterations`]. Returns that count.
fn shop_iterations(
    firm: &Firm, process: &Process, target: Option<f64>, market: &Market, factuals: &Factuals,
) -> f64 {
    match target {
        Some(n) => {
            debug_assert!(n.is_finite() && n >= 0.0);
            n
        }
        None => funded_iterations(firm, process, market, factuals),
    }
}

/// # Funded Iterations
///
/// Iterations an open line can cover from stock and from its coins.
///
/// Stock already on hand counts, whether or not it is reserved. Coins buy
/// the gap at [`Market::price`]. A recipe whose next
/// iteration has no price stops at the stock. Returns that count.
fn funded_iterations(
    firm: &Firm, process: &Process, market: &Market, factuals: &Factuals,
) -> f64 {
    let stock = stock_iterations(firm, process);
    let step_price = added_iteration_price(process, market);
    if step_price <= 0.0 {
        return stock;
    }
    // No real good uses this id, so the whole purse is counted.
    let purse = purse_value(firm, market, factuals, usize::MAX, None);
    let extra = (purse / step_price).floor().max(0.0);
    let hi = stock + extra;
    if buy_gap_cost(firm, process, market, factuals, hi) <= purse + 1e-9 {
        return hi;
    }
    let mut lo = stock;
    let mut top = hi;
    while top - lo > 1e-6 {
        let mid = (lo + top) / 2.0;
        if buy_gap_cost(firm, process, market, factuals, mid) <= purse + 1e-9 {
            lo = mid;
        } else {
            top = mid;
        }
    }
    lo
}

/// # Firm Slot Units
///
/// Units of the slot `input` that `firm` holds, every member of a bucket
/// slot counted, see [`ProcessInput::slot_units`]. With `cover`, the units
/// its other lines make the same day, see [`Firm::own_cover`], are added
/// member by member. Returns those units.
fn firm_slot_units(firm: &Firm, input: &ProcessInput, cover: Option<&HashMap<usize, f64>>) -> f64 {
    input.units_by(|good| {
        firm.property.get(&good).map_or(0.0, |row| row.quantity)
            + cover.and_then(|cover| cover.get(&good)).copied().unwrap_or(0.0)
    })
}

/// # Stock Iterations
///
/// Iterations `process` can run from quantity on hand.
///
/// Only required inputs that are not factors limit the run. A bucket slot
/// counts every member on hand. Returns 0 when no such input exists.
fn stock_iterations(firm: &Firm, process: &Process) -> f64 {
    let mut cap = None;
    for input in &process.inputs {
        if input.is_optional() || matches!(input.input_type, InputType::Factor) {
            continue;
        }
        debug_assert!(input.amount.is_finite() && input.amount > 0.0);
        let have = firm_slot_units(firm, input, None);
        let runs = have / input.amount;
        cap = Some(cap.map(|held: f64| held.min(runs)).unwrap_or(runs));
    }
    cap.unwrap_or(0.0)
}

/// # Added Iteration Price
///
/// What one more iteration costs.
///
/// Required inputs that are not factors and not [`TIME`] are priced
/// by [`Market::price`]. A missing or non-positive price adds nothing.
/// Returns that cost.
fn added_iteration_price(process: &Process, market: &Market) -> f64 {
    let mut cost = 0.0;
    for input in &process.inputs {
        if input.is_optional() || input.good == TIME || matches!(input.input_type, InputType::Factor) {
            continue;
        }
        let price = market.price(input.good);
        if price.is_finite() && price > 0.0 {
            cost += input.amount * price;
        }
    }
    cost
}

/// # Buy Gap Cost
///
/// What `runs` still costs after the quantity already on hand.
///
/// `factuals` chooses the buy step. Each required input's gap is truncated
/// to that step. Factors are a lump once `runs` is positive. [`TIME`] is
/// left out. Units the firm's other lines make for this process the same
/// day, see [`Firm::own_cover`], count as on hand. Returns that cost.
fn buy_gap_cost(
    firm: &Firm, process: &Process, market: &Market, factuals: &Factuals, runs: f64,
) -> f64 {
    let cover = firm.own_cover(factuals, process.id);
    let mut cost = 0.0;
    for input in &process.inputs {
        if input.is_optional() || input.good == TIME {
            continue;
        }
        let need = if matches!(input.input_type, InputType::Factor) {
            if runs <= 0.0 { 0.0 } else { input.amount }
        } else {
            runs * input.amount
        };
        let have = firm_slot_units(firm, input, Some(&cover));
        let gap = grid_down((need - have).max(0.0), buy_step(market, factuals, input.good));
        if gap <= 0.0 {
            continue;
        }
        let price = market.price(input.good);
        if price.is_finite() && price > 0.0 {
            cost += gap * price;
        }
    }
    cost
}

/// # Can Fund One
///
/// Whether `firm` can start `runs` of `process`, one run or a fraction of it.
///
/// `runs` is the fraction of a run to fund, at most 1. `market` prices a gap
/// the firm still has to buy. No market cannot buy
/// one. `factuals` chooses the buy step. Time, factors, and optional inputs
/// are left out. The purse has to cover [`buy_gap_cost`] of one run. An
/// input the firm already holds, including a worn capital good, needs no
/// purchase. An input it does not hold must be bought in whole steps. A
/// holding so worn that the gap rounds down to no step, such as a tool
/// worn to a trace, counts as not held: one whole step is bought, and the
/// purse has to cover that too. Units the firm's other lines make for this
/// line the same day, see [`Firm::own_cover`], count as held. Returns
/// whether that run can start.
pub(crate) fn can_fund_one(
    firm: &Firm, process: &Process, market: Option<&Market>, factuals: &Factuals, runs: f64,
) -> bool {
    let physical: Vec<&ProcessInput> = process
        .inputs
        .iter()
        .filter(|input| {
            !input.is_optional()
                && input.good != TIME
                && !matches!(input.input_type, InputType::Factor)
        })
        .collect();
    if physical.is_empty() {
        return true;
    }
    let cover = firm.own_cover(factuals, process.id);
    let held = |input: &ProcessInput| firm_slot_units(firm, input, Some(&cover));
    let Some(market) = market else {
        // No market buys nothing, so every input has to be on hand.
        return physical.iter().all(|input| held(input) > 1e-9);
    };
    let mut cost = buy_gap_cost(firm, process, market, factuals, runs);
    for input in physical {
        debug_assert!(input.amount.is_finite() && input.amount > 0.0);
        let have = held(input);
        let step = buy_step(market, factuals, input.good);
        let gap = (input.amount * runs - have).max(0.0);
        if have + grid_down(gap, step) > 1e-9 {
            continue;
        }
        let price = market.price(input.good);
        if price.is_finite() && price > 0.0 {
            cost += grid_up(gap, step) * price;
        }
    }
    cost <= purse_value(firm, market, factuals, usize::MAX, None) + 1e-9
}

/// # Affordable Runs
///
/// The most runs of `process` that `firm` could buy inputs for.
///
/// `budget` is the tender the runs may spend, valued at `market` prices.
/// The cost of a number of runs is [`purchase_cost`]. `limit` is the most
/// runs asked about. When `limit` fits the budget it is returned whole.
/// Otherwise the count is found by halving the range between 0 and
/// `limit` forty times and keeping the largest count that fits. A budget
/// that cannot pay for any purchase gives the runs the stock on hand
/// covers, which may be 0. Returns that count.
pub(crate) fn affordable_runs(
    firm: &Firm, process: &Process, market: &Market, factuals: &Factuals, budget: f64,
    limit: f64,
) -> f64 {
    debug_assert!(limit.is_finite() && limit >= 0.0);
    if purchase_cost(firm, process, market, factuals, limit) <= budget + 1e-9 {
        return limit;
    }
    let (mut low, mut high) = (0.0, limit);
    for _ in 0..40 {
        let mid = (low + high) / 2.0;
        if purchase_cost(firm, process, market, factuals, mid) <= budget + 1e-9 {
            low = mid;
        } else {
            high = mid;
        }
    }
    low
}

/// # Purchase Cost
///
/// What buying the inputs for `runs` of `process` costs `firm`.
///
/// Each required input's need is `runs` times its amount. A factor is
/// needed whole once `runs` is positive. [`TIME`] and optional inputs are
/// left out. Stock the firm holds comes off the need, and so do the units
/// its other lines make for this line the same day, see
/// [`Firm::own_cover`]. The gap rounds up onto the buy step from
/// `factuals`, the way a purchase does, and is priced by
/// [`Market::price`]. A missing or non-positive price adds nothing.
/// Returns that cost.
pub(crate) fn purchase_cost(
    firm: &Firm, process: &Process, market: &Market, factuals: &Factuals, runs: f64,
) -> f64 {
    let cover = firm.own_cover(factuals, process.id);
    let mut cost = 0.0;
    for input in &process.inputs {
        if input.is_optional() || input.good == TIME {
            continue;
        }
        let need = if matches!(input.input_type, InputType::Factor) {
            if runs <= 0.0 { 0.0 } else { input.amount }
        } else {
            runs * input.amount
        };
        let have = firm_slot_units(firm, input, Some(&cover));
        let gap = grid_up((need - have).max(0.0), buy_step(market, factuals, input.good));
        let price = market.price(input.good);
        if gap > 0.0 && price.is_finite() && price > 0.0 {
            cost += gap * price;
        }
    }
    cost
}

/// # Firm Purse
///
/// Loose tender `firm` holds, at [`Market::price`].
///
/// This is [`purse_value`] with no good left out. Returns that value.
pub(crate) fn firm_purse(firm: &Firm, market: &Market, factuals: &Factuals) -> f64 {
    purse_value(firm, market, factuals, usize::MAX, None)
}

/// # Buy Firm Input
///
/// Buys the gap between `need` and stock already claimed.
///
/// The gap rounds up onto [`buy_step`]. A gap of a billionth or less buys
/// nothing. A whole good uses [`whole_units_up`]. A good that cannot be
/// bought is skipped. Bought units are claimed. Returns [`Walk::Broke`]
/// when the purse or the haul cannot pay the next step. `want` is bid
/// through [`note_bid`] before the take. With `owner` set, the recipe
/// stages before the buffer, the firm first takes its owner's labor, see
/// [`take_owner_labor`], up to the gap; the buffer stage takes none.
fn buy_firm_input(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, claimed: &mut HashMap<usize, f64>,
    good: usize, need: f64, owner: bool,
) -> Walk {
    let covered = claimed.get(&good).copied().unwrap_or(0.0);
    let gap = (need - covered).max(0.0);
    if gap <= 1e-12 {
        return Walk::Done;
    }
    let step = buy_step(ctx.market, ctx.factuals, good);
    let want = if step >= 1.0 {
        whole_units_up(gap)
    } else {
        grid_up(gap, step)
    };
    if want <= 0.0 || !ctx.factuals.is_for_sale(good) {
        return Walk::Done;
    }
    note_bid(ctx, &*firm, good, want, None);
    firm.note_sought(good, want);
    // A firm takes its owner's labor before the open market, up to the
    // recipe's gap and never for its buffer.
    let from_owner = if owner { take_owner_labor(firm, pops, ctx, good, want) } else { 0.0 };
    let take = take_firm_recipe_input(firm, pops, ctx, good, (want - from_owner).max(0.0));
    let got = from_owner + take.units;
    if got > 0.0 {
        *claimed.entry(good).or_insert(0.0) += got;
    }
    take.walk
}

/// # Take Owner Labor
///
/// Buys up to `want` of `good` from the pop that owns `firm`, if that pop
/// offers it.
///
/// Only a labor good is taken this way. The firm buys its owner's work
/// before the open market, only up to the gap in its recipe, `want`, so the
/// owner can still sell the rest elsewhere, and only while the market price
/// is at or under the firm's bid ceiling for it,
/// [`crate::game::deal::DealBook::ceiling`]; a firm with no ceiling for the
/// good yet may take it. The take has no hold on the owner's offer: any
/// buyer that shops first may buy it. Returns the units moved.
fn take_owner_labor(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, good: usize, want: f64,
) -> f64 {
    let is_labor = ctx.factuals.processes.values().any(|process| {
        process.is_labor() && process.outputs.iter().any(|output| output.good == good)
    });
    if !is_labor || want <= 0.0 {
        return 0.0;
    }
    let price = ctx.market.price(good);
    if firm.deal.ceiling.get(&good).is_some_and(|&ceiling| price > ceiling) {
        return 0.0;
    }
    let owner = ctx.market.owners_of(crate::game::market::OwnershipSubject::Firm(firm.id)).into_iter().next();
    let Some(owner) = owner else { return 0.0 };
    ctx.index.sync(ctx.offers);
    let Some(offer_at) = ctx.index.of_seller(Actor::Pop(owner), good).iter().copied().find(|&at| {
        let offer = &ctx.offers[at];
        offer.good == good && offer.seller == Actor::Pop(owner) && offer.amount > 0.0
    }) else { return 0.0 };
    let room = ctx.offers[offer_at].amount.min(want);
    let take = take_for_firm(firm, pops, ctx, good, room, Some(Actor::Pop(owner)));
    take.units
}

/// # Take For Firm
///
/// Buys up to `want` of `good` for `firm`.
///
/// The purse and the haul cap each meeting, the same way a pop's buy does.
/// Bought inputs are reserved. Transport that was just bought is not, so
/// it can pay its own flat fee. Coins go to the seller. Capital bought is
/// noted with [`Firm::note_capital`] at `price`. Returns the units moved.
/// [`Walk::Broke`] means the next step could not be paid.
pub(crate) fn take_for_firm(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, good: usize, want: f64,
    prefer: Option<Actor>,
) -> Take {
    take_for_firm_as(firm, pops, ctx, good, want, prefer, false)
}

/// # Take Firm Recipe Input
///
/// [`take_for_firm`] for a recipe input of `firm`, see [`buy_firm_input`]:
/// the take may bump its bid mid-day, see [`bump_bid`]. Returns the units
/// moved and how the take ended.
fn take_firm_recipe_input(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, good: usize, want: f64,
) -> Take {
    take_for_firm_as(firm, pops, ctx, good, want, None, true)
}

/// # Take For Firm As
///
/// [`take_for_firm`], with `recipe` set when the take buys a recipe input.
/// Returns the units moved and how the take ended.
#[allow(clippy::too_many_arguments)]
fn take_for_firm_as(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, good: usize, want: f64,
    prefer: Option<Actor>, recipe: bool,
) -> Take {
    // The owner's own labor goes to its firm at the market price.
    let mut terms = if prefer.is_some() { None } else { firm_terms(firm, ctx, good) };
    if let Some(terms) = terms.as_mut() {
        terms.recipe = recipe;
    }
    let take = take_firm_meetings(firm, pops, ctx, good, want, prefer, &mut terms);
    if let Some(terms) = &terms {
        let buyer = Actor::Firm(firm.id);
        settle_terms(ctx, &*firm, buyer, good, want, &take, terms, None);
    }
    take
}

/// # Take Firm Meetings
///
/// The meetings of [`take_for_firm`]. `terms` is the firm's bid under
/// `deal.enabled`, see [`pick_deal`], and `None` buys at the market price.
/// Returns the units moved and how the take ended.
fn take_firm_meetings(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, good: usize, want: f64,
    prefer: Option<Actor>, terms: &mut Option<Terms>,
) -> Take {
    let (market, factuals) = (ctx.market, ctx.factuals);
    let step = buy_step(market, factuals, good);
    if want <= 0.0 || step <= 0.0 {
        return Take { units: 0.0, walk: Walk::Done };
    }
    let market_price = market.price(good);
    if !(market_price.is_finite() && market_price > 0.0) {
        return Take { units: 0.0, walk: Walk::Done };
    }
    let transport = factuals.get_good(good).filter(|spec| spec.is_transport());
    let mut got = 0.0;
    while got + 1e-12 < want {
        let buyer = Actor::Firm(firm.id);
        let before = RefusalMark::of(ctx, buyer, good, terms);
        let picked = pick_deal(ctx, &*firm, None, good, buyer, step, prefer, terms);
        let picked = second_try_firm(firm, ctx, good, step, terms, picked, before);
        let (seller, room, price, seller_concession, buyer_concession) = match picked {
            Pick::Meet { seller, room, price, seller_concession, buyer_concession } => (seller, room, price, seller_concession, buyer_concession),
            Pick::Empty | Pick::PricedOut { .. } => return Take { units: got, walk: Walk::Done },
            Pick::Broke => return Take { units: got, walk: Walk::Broke { good, halt: Halt::Purse } },
        };
        let quote = Quote { stock: firm, market, factuals, good, price, step, below: None };
        let limit = (want - got).min(room);
        let priced = match quote.meeting(limit) {
            Meeting::Stop => return Take { units: got, walk: Walk::Done },
            Meeting::Halt(Halt::Transport) => {
                let gap = if transport.is_some() { 0.0 } else { quote.haul_gap(limit) };
                if gap > 1e-9 {
                    buy_transport_for_firm(firm, pops, ctx, gap);
                }
                // Buy the cheapest cover on offer, then take the largest
                // order that cover can move. A short cover shrinks the
                // deal instead of dropping it.
                let quote = Quote { stock: firm, market, factuals, good, price, step, below: None };
                match quote.meeting(limit) {
                    Meeting::Take(priced) => priced,
                    _ => return Take { units: got, walk: Walk::Broke { good, halt: Halt::Transport } },
                }
            }
            Meeting::Halt(halt) => {
                return Take { units: got, walk: Walk::Broke { good, halt } };
            }
            Meeting::Take(priced) => priced,
        };
        if priced.units + 1e-12 < step {
            return Take { units: got, walk: Walk::Done };
        }
        pay_from_firm(firm, pops, ctx, seller, &priced.coins);
        pull_from_seller(pops, ctx, seller, good, priced.units, price);
        ctx.book.deal.note_trade(good, priced.units, price);
        ctx.book.deal.note_deal(buyer, seller, good, priced.units, price);
        if seller_concession.abs() > 1e-12 || buyer_concession.abs() > 1e-12 {
            ctx.book.special_offers.push(crate::game::relations::SpecialOfferRecord {
                buyer,
                seller,
                seller_concession: seller_concession * priced.units,
                buyer_concession: buyer_concession * priced.units,
            });
        }
        firm.note_capital(factuals, good, priced.units, priced.units * price);
        if transport.is_some() {
            let row = firm.property.entry(good).or_default();
            row.quantity += priced.units;
            spend_named_transport_firm(firm, factuals, ctx.offers, good, priced.cover);
        } else {
            spend_transport_firm(firm, factuals, ctx.offers, priced.cover);
            let row = firm.property.entry(good).or_default();
            row.quantity += priced.units;
            row.reserve += priced.units;
        }
        ctx.book.note_exchange_as(good, priced.units, true, seller.is_firm());
        firm.note_bought(good, priced.units);
        got += priced.units;
    }
    Take { units: got, walk: Walk::Done }
}

/// # Pay From Firm
///
/// Pays `coins` to `seller` from the firm's loose tender.
///
/// Aged units leave before fresh. The firm's offer falls with the coins.
/// Coins received are listed on the seller and are not fresh.
fn pay_from_firm(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, seller: Actor, coins: &[Coin],
) {
    debug_assert!(seller != Actor::Firm(firm.id));
    let buyer = Actor::Firm(firm.id);
    for coin in coins {
        if coin.units <= 0.0 {
            continue;
        }
        let paid_checking = if let Some(bank_id) = firm.checking_bank_account() {
            let paid = pay_via_checking(buyer, seller, coin.currency, coin.units, bank_id, pops, ctx);
            if paid > 0.0 {
                let rem_bal = (firm.checking_balance() - paid).max(0.0);
                firm.set_checking_account(Some(bank_id), rem_bal);
            }
            paid
        } else {
            0.0
        };
        let cash_units = (coin.units - paid_checking).max(0.0);
        if cash_units > 1e-9 {
            let actual = if let Some(row) = firm.property.get_mut(&coin.currency) {
                let take = cash_units.min(row.quantity.max(0.0));
                row.spend_aged_first(take);
                row.quantity -= take;
                row.reserve = (row.reserve - take).max(0.0);
                take
            } else {
                0.0
            };
            if actual > 0.0 {
                reduce_offer_ctx(ctx, buyer, coin.currency, actual);
                credit_good(pops, ctx, seller, coin.currency, actual, false);
                raise_offer_ctx(ctx, seller, coin.currency, actual);
            }
        }
        ctx.book.note_raised(coin.currency, coin.units);
        ctx.book.note_paid(coin.currency, coin.units);
        let seller_id = match seller { Actor::Pop(id) | Actor::Firm(id) => id, _ => 0 };
        ctx.market.record_event(crate::game::market::SimEvent::Trade {
            buyer: firm.id,
            buyer_firm: true,
            seller: seller_id,
            seller_firm: matches!(seller, Actor::Firm(_)),
            good: coin.currency,
            money: coin.units,
        });
    }
}

/// # Buy Transport For Firm
///
/// Buys transport until `gap` cover is on hand, or no offer can add any.
///
/// Offered transport goods are taken most cover per price first. A lower
/// good id breaks a tie. Time and any other good that cannot be bought are
/// left out. Cover still missing after that is bid through [`note_bid`] on
/// the transport good from [`best_transport`], so its makers see a
/// shortage the firm can pay for even when nobody offers it. Returns whether any cover was added.
fn buy_transport_for_firm(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, gap: f64,
) -> bool {
    let (market, factuals) = (ctx.market, ctx.factuals);
    debug_assert!(gap.is_finite() && gap > 0.0);
    let mut left = gap;
    let mut gained = 0.0;
    for good in transport_by_cover_ctx(ctx, Actor::Firm(firm.id)) {
        if left <= 1e-9 {
            break;
        }
        let Some(spec) = factuals.get_good(good) else {
            continue;
        };
        let efficiency = spec.transport_efficiency();
        if !(efficiency.is_finite() && efficiency > 0.0) {
            continue;
        }
        let price = market.price(good);
        if !(price.is_finite() && price > 0.0) {
            continue;
        }
        let step = buy_step(market, factuals, good);
        let raw = (left + TRANSACTION_COST) / efficiency;
        let need = if step >= 1.0 { whole_units_up(raw) } else { grid_up(raw, step) };
        if need + 1e-12 < step {
            continue;
        }
        let before = transport_cover_free(firm, factuals, &[]);
        note_bid(ctx, &*firm, good, need, None);
        firm.note_sought(good, need);
        let take = take_for_firm(firm, pops, ctx, good, need, None);
        let after = transport_cover_free(firm, factuals, &[]);
        let added = (after - before).max(0.0);
        gained += added;
        left = (left - added).max(0.0);
        if matches!(take.walk, Walk::Broke { halt: Halt::Purse, .. }) {
            break;
        }
    }
    if left > 1e-9 && gained <= 1e-9 {
        if let Some(good) = best_transport(market, factuals) {
            let efficiency = factuals.get_good(good).map_or(1.0, |spec| spec.transport_efficiency());
            note_bid(ctx, &*firm, good, (left + TRANSACTION_COST) / efficiency, None);
            firm.note_sought(good, (left + TRANSACTION_COST) / efficiency);
        }
    }
    gained > 1e-9
}

/// # Best Transport
///
/// The transport good with the most cover per price in `factuals`.
///
/// `market` prices the goods. Time, a good that cannot be bought, and a
/// good whose price or efficiency is not positive are left out. A lower
/// good id breaks a tie. Returns that good, or `None` when there is none.
fn best_transport(market: &Market, factuals: &Factuals) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    let mut ids: Vec<usize> = factuals.goods.keys().copied().collect();
    ids.sort_unstable();
    for good in ids {
        let spec = &factuals.goods[&good];
        if good == TIME || !spec.is_transport() || !spec.is_buyable() {
            continue;
        }
        let efficiency = spec.transport_efficiency();
        let price = market.price(good);
        if !(efficiency.is_finite() && efficiency > 0.0 && price.is_finite() && price > 0.0) {
            continue;
        }
        let score = efficiency / price;
        if best.is_none_or(|(_, top)| score > top) {
            best = Some((good, score));
        }
    }
    best.map(|(good, _)| good)
}

/// # Spend Transport Firm
///
/// Spends `cover` of transport from the firm's unreserved goods.
///
/// The least durable transport good goes first. A lower good id breaks a
/// tie. The units are marked spent, and the firm's offer falls with them.
/// The seller does not receive them. A cover of 0 spends nothing.
fn spend_transport_firm(firm: &mut Firm, factuals: &Factuals, offers: &mut [SellOffer], cover: f64) {
    let goods: Vec<usize> = firm
        .property
        .keys()
        .copied()
        .filter(|&good| factuals.get_good(good).is_some_and(|spec| spec.is_transport()))
        .collect();
    let (take, left) = transport_to_spend(
        factuals, goods, cover,
        |good| firm.property.get(&good).map(|row| row.available()).unwrap_or(0.0),
    );
    for (good, units) in take {
        spend_transport_units_firm(firm, offers, good, units);
    }
    debug_assert!(left <= 1e-6, "transport cover was quoted from stock on hand");
}

/// # Spend Named Transport Firm
///
/// Spends `cover` from one transport `good` the firm just received.
///
/// Only that good is spent. A cover of 0 spends nothing.
fn spend_named_transport_firm(
    firm: &mut Firm, factuals: &Factuals, offers: &mut [SellOffer], good: usize, cover: f64,
) {
    let have = firm.property.get(&good).map(|row| row.available()).unwrap_or(0.0);
    let units = named_transport_units(factuals, good, cover, have);
    if units <= 0.0 {
        return;
    }
    spend_transport_units_firm(firm, offers, good, units);
}

/// # Spend Transport Units Firm
///
/// Spends `units` of transport `good` from `firm` to pay a haul.
///
/// Aged units leave before fresh. The units are marked spent, and the
/// firm's offer falls with them. The row must already be there.
fn spend_transport_units_firm(firm: &mut Firm, offers: &mut [SellOffer], good: usize, units: f64) {
    let row = firm.property.get_mut(&good).expect("transport good has a row");
    row.spend_aged_first(units);
    row.quantity -= units;
    row.spent += units;
    debug_assert!(row.quantity + 1e-9 >= row.reserve);
    reduce_offer(offers, Actor::Firm(firm.id), good, units);
}

/// # Luxury Save Days
///
/// Days of basic savings pop `pop` holds after luxury level `level`.
///
/// The first level is 5 days. Each later level adds
/// `config.luxury_save_step_days`, or `config.owner_luxury_save_step_days`
/// when the pop holds a firm share on `market`, since an owner lives off
/// its firm. Returns that total.
pub(crate) fn luxury_save_days(market: &Market, config: &PopConfig, pop: usize, level: f64) -> f64 {
    let step = if market.holds_shares(pop) {
        config.owner_luxury_save_step_days
    } else {
        config.luxury_save_step_days
    };
    5.0 + (level - 1.0) * step
}

/// # Shop One
///
/// One pop's purchases from the open offers in `ctx`.
///
/// Inputs run first. A desire tier runs only when the phase before it
/// finished. Savings after a finished tier is a total in days of basic
/// desires: 1 after basic, 3 after common, and 5 after the first luxury
/// level, plus a step for each luxury level after that, see
/// [`luxury_save_days`]. Yesterday's haul is
/// cleared, then today's cover is added as it is spent. A short haul buys
/// transport and retries before the walk stops. The walk stops when the
/// purse or the haul cannot pay the next purchase, or when a phase is
/// still short. [`Pop::shop_stop`] records which of those it was.
/// Bids and exchanges land in `ctx`.

/// # Shop Phase
///
/// Shops one desire tier then tops savings to `days`.
///
/// Returns false and stores the stop when the tier is short or savings
/// cannot be reached. Returns true when both finish.
fn shop_phase(
    pops: &mut [Pop], buyer_at: usize, claimed: &mut HashMap<usize, f64>, ctx: &mut ShopCtx<'_>,
    tier: usize, level: f64, days: f64,
) -> bool {
    let walk = shop_tier(pops, buyer_at, claimed, ctx, tier, level);
    if !phase_done(&mut pops[buyer_at], walk, tier as u8) {
        return false;
    }
    saved_through(pops, buyer_at, ctx, days)
}

fn shop_one(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>,
) {
    // Yesterday's haul is replaced by the cover this walk spends.
    pops[buyer_at].transport_spent = 0.0;
    pops[buyer_at].transport_purchased = 0.0;
    pops[buyer_at].records.save_target = 0.0;
    // Reserved stock is already spoken for, so the purse cannot spend it.
    let mut claimed: HashMap<usize, f64> = HashMap::default();
    for (&good, row) in &pops[buyer_at].property {
        if row.reserved > 0.0 {
            claimed.insert(good, row.reserved);
        }
    }
    let inputs = shop_inputs(pops, buyer_at, &mut claimed, ctx);
    if inputs.is_broke() {
        note_broke(&mut pops[buyer_at], inputs);
        return;
    }
    if !shop_phase(pops, buyer_at, &mut claimed, ctx, 0, 1.0, 1.0) {
        return;
    }
    if !shop_phase(pops, buyer_at, &mut claimed, ctx, 1, 1.0, 3.0) {
        return;
    }
    let mut level = 1.0;
    while pops[buyer_at].tier_len(2) > 0 {
        let days = luxury_save_days(ctx.market, &ctx.factuals.config.pop, pops[buyer_at].id, level);
        if !shop_phase(pops, buyer_at, &mut claimed, ctx, 2, level, days) {
            return;
        }
        level += 1.0;
    }
    pops[buyer_at].shop_stop = ShopStop::Finished;
}

/// # Phase Done
///
/// Whether `walk` finished a desire tier.
///
/// A purse or haul stop is stored on `pop` and the walk ends. A short tier
/// is stored as [`ShopStop::Short`] for `tier`. A finished tier lets the
/// next phase start. Returns whether it finished.
fn phase_done(pop: &mut Pop, walk: Walk, tier: u8) -> bool {
    match walk {
        Walk::Done => true,
        Walk::Short => {
            pop.shop_stop = ShopStop::Short { tier };
            false
        }
        broke => {
            note_broke(pop, broke);
            false
        }
    }
}

/// # Saved Through
///
/// Whether savings reached `days` of basic desires.
///
/// A purse or haul stop during the buy is stored on the buyer and the walk
/// ends. A target that is still short, with money left, is stored as
/// [`ShopStop::Savings`]. A reached target lets the next phase start.
/// Returns whether the target was reached.
fn saved_through(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, days: f64,
) -> bool {
    match save_days(pops, buyer_at, ctx, days) {
        Walk::Done => true,
        Walk::Short => {
            pops[buyer_at].shop_stop = ShopStop::Savings { days };
            false
        }
        broke => {
            note_broke(&mut pops[buyer_at], broke);
            false
        }
    }
}

/// # Note Broke
///
/// Stores a purse or haul stop on `pop`.
///
/// `walk` is the stop. A walk that is not broke leaves `pop` unchanged.
fn note_broke(pop: &mut Pop, walk: Walk) {
    let Walk::Broke { good, halt } = walk else {
        return;
    };
    pop.shop_stop = match halt {
        Halt::Purse => ShopStop::Purse { good },
        Halt::Transport => ShopStop::Transport { good },
    };
}

/// # Shop Inputs
///
/// Buys job inputs the plan still needs.
///
/// The required inputs the pop's subsistence plan needs, see
/// [`Pop::subsistence_buys`], are bought first, each only as far as the
/// purse covers at its price. Required inputs on every line are bought
/// before any optional. The optionals subsistence seeks, such as tools,
/// come last, also within the purse. Time is not bought. A listed optional is bought only when
/// [`optional_keeps_value`] keeps it. A bucket slot seeks its current good,
/// with reserved units of its other members counted, see
/// [`fold_bucket_claims`]. A gap below one buy step is left, and the walk continues.
/// Returns [`Walk::Broke`] when the purse or the haul cannot pay the next
/// unit. Bids land in `ctx`.
fn shop_inputs(
    pops: &mut [Pop], buyer_at: usize, claimed: &mut HashMap<usize, f64>, ctx: &mut ShopCtx<'_>,
) -> Walk {
    let (market, factuals) = (ctx.market, ctx.factuals);
    // Subsistence buys its required inputs, such as land use, before any line buys.
    let (required, optional) = match &ctx.subsistence {
        Some(cache) => pops[buyer_at].subsistence_buys_in(cache, factuals, market),
        None => pops[buyer_at].subsistence_buys(factuals, market),
    };
    let walk = buy_subsistence(pops, buyer_at, claimed, ctx, &required);
    if walk.is_broke() {
        return walk;
    }
    let lines: Vec<(usize, Option<f64>, Vec<usize>)> = pops[buyer_at]
        .job
        .lines
        .iter()
        .map(|line| (line.process, line.target, line.inputs.clone()))
        .collect();
    // Reserved units of a bucket's other members cover its current good.
    fold_bucket_claims(lines.iter().filter_map(|(process, _, _)| factuals.get_process(*process)), claimed);
    for (process_id, target, _) in &lines {
        let Some(process) = factuals.get_process(*process_id) else {
            continue;
        };
        let iterations = pops[buyer_at].planned_iterations(process, *target, factuals);
        if iterations <= 0.0 {
            continue;
        }
        for input in &process.inputs {
            if input.is_optional()
                || input.good == TIME
                || (!input.is_bucket() && process.self_supplies_labor(input.good, factuals).is_some())
            {
                continue;
            }
            let need = if matches!(input.input_type, InputType::Factor) {
                input.amount
            } else {
                iterations * input.amount
            };
            let walk = buy_pop_slot(pops, buyer_at, claimed, ctx, &input.split, input.good, need);
            if walk.is_broke() {
                return walk;
            }
        }
    }
    for (process_id, target, listed) in &lines {
        let Some(process) = factuals.get_process(*process_id) else {
            continue;
        };
        let iterations = pops[buyer_at].planned_iterations(process, *target, factuals);
        if iterations <= 0.0 {
            continue;
        }
        for input in process.listed_optionals(listed) {
            if !optional_keeps_value(process, input, Some(market)) {
                continue;
            }
            let need = if matches!(input.input_type, InputType::Factor) {
                input.amount
            } else {
                iterations * input.amount
            };
            let walk = buy_pop_slot(pops, buyer_at, claimed, ctx, &input.split, input.good, need);
            if walk.is_broke() {
                return walk;
            }
        }
    }
    buy_subsistence(pops, buyer_at, claimed, ctx, &optional)
}

/// # Buy Subsistence
///
/// Buys each `(good, gap)` in `gaps` for subsistence, on top of the units
/// already claimed.
///
/// Each gap is cut to what the purse covers at [`Market::price`], so a
/// subsistence buy never stops the walk on its own. Returns
/// [`Walk::Broke`] when a buy still cannot pay.
fn buy_subsistence(
    pops: &mut [Pop], buyer_at: usize, claimed: &mut HashMap<usize, f64>, ctx: &mut ShopCtx<'_>,
    gaps: &[(usize, f64)],
) -> Walk {
    let (market, factuals) = (ctx.market, ctx.factuals);
    // The pop shop's cache already holds the options, so they are not
    // collected and sorted again for every buyer.
    let splits = match &ctx.subsistence {
        Some(cache) => slot_splits(cache.options().iter().copied()),
        None => slot_splits(subsistence_options(factuals)),
    };
    for &(good, gap) in gaps {
        let price = market.price(good);
        let mut gap = gap;
        if price > 0.0 {
            gap = gap.min(purse_value(&pops[buyer_at], market, factuals, good, None) / price);
        }
        if gap <= 0.0 {
            continue;
        }
        // A bucket's gap goes first to the members its split names.
        if let Some(split) = splits.get(&good) {
            let step = buy_step(market, factuals, good);
            let buyer = pops[buyer_at].id as u64;
            for (member, units) in split_units(split, gap, step, buyer, factuals.bucket_salt) {
                let before = claimed.get(&member).copied().unwrap_or(0.0);
                let walk = buy_input(pops, buyer_at, claimed, ctx, member, before + units);
                gap -= (claimed.get(&member).copied().unwrap_or(0.0) - before).max(0.0);
                if walk.is_broke() {
                    return walk;
                }
            }
        }
        if gap <= 0.0 {
            continue;
        }
        // A locked current good is not sought. Its split names no locked member.
        if is_locked_bucket_current(factuals, market, good) {
            continue;
        }
        let covered = claimed.get(&good).copied().unwrap_or(0.0);
        let walk = buy_input(pops, buyer_at, claimed, ctx, good, covered + gap);
        if walk.is_broke() {
            return walk;
        }
    }
    Walk::Done
}

/// # Slot Splits
///
/// The day's demand split of each bucket slot among the inputs of
/// `processes`, keyed by its current good, see
/// [`ProcessInput::split`]. A slot with an empty split is left out. When
/// two buckets share a current good the first one found stays. The splits
/// are borrowed from the processes, not copied. Returns that map.
///
/// The split and the claims are kept by good, so a good that is the current
/// good of a bucket slot should not also be a plain input of another line
/// of the same buyer: that line's need would be split over the members too.
/// No world data does this, and nothing checks it.
fn slot_splits<'a>(processes: impl IntoIterator<Item = &'a Process>) -> HashMap<usize, &'a [(usize, f64)]> {
    let mut splits: HashMap<usize, &'a [(usize, f64)]> = HashMap::default();
    for process in processes {
        for input in process.inputs.iter().filter(|input| !input.split.is_empty()) {
            splits.entry(input.good).or_insert(input.split.as_slice());
        }
    }
    splits
}

/// # Locked Bucket Current
///
/// Whether `good` is the current good of a bucket slot in `factuals`
/// that the market's tech has not opened, see
/// [`crate::game::techtree::TechTree::is_good_open`].
///
/// A bucket's current good is locked only when every member is, since
/// [`crate::game::factuals::Factuals::pick_bucket_goods`] moves it to an
/// open member otherwise. Buyers of a slot do not seek such a good.
/// Returns that check.
pub(crate) fn is_locked_bucket_current(factuals: &Factuals, market: &Market, good: usize) -> bool {
    !factuals.is_good_open(good, &[&market.tech])
        && factuals
            .processes
            .values()
            .any(|process| process.inputs.iter().any(|input| input.is_bucket() && input.good == good))
}

/// # Buy Firm Slot
///
/// Buys `need` units of an input slot whose current good is `good`
/// for `firm`.
///
/// A good with no split in `splits` is bought by [`buy_firm_input`] as
/// it is. Otherwise the gap past what is claimed of `good` is split
/// over the members by [`split_units`], and each member's units are bought
/// first. What they bring in is claimed for `good` too, since
/// [`fold_bucket_claims`] counts the slot's units there. `good` then
/// buys the rest, so units a member had no seller for fall back to it the
/// same day. Returns the last [`Walk`].
fn buy_firm_slot(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, claimed: &mut HashMap<usize, f64>,
    splits: &HashMap<usize, &[(usize, f64)]>, good: usize, need: f64,
) -> Walk {
    if let Some(split) = splits.get(&good) {
        let gap = need - claimed.get(&good).copied().unwrap_or(0.0);
        let step = buy_step(ctx.market, ctx.factuals, good);
        // Firms draw apart from pops of the same id.
        let buyer = firm.id as u64 | 1 << 63;
        for (member, units) in split_units(split, gap, step, buyer, ctx.factuals.bucket_salt) {
            let before = claimed.get(&member).copied().unwrap_or(0.0);
            let walk = buy_firm_input(firm, pops, ctx, claimed, member, before + units, true);
            let got = (claimed.get(&member).copied().unwrap_or(0.0) - before).max(0.0);
            if got > 0.0 {
                *claimed.entry(good).or_insert(0.0) += got;
            }
            if walk.is_broke() {
                return walk;
            }
        }
    }
    // A locked current good is not sought. Its split names no locked member.
    if is_locked_bucket_current(ctx.factuals, ctx.market, good) {
        return Walk::Done;
    }
    buy_firm_input(firm, pops, ctx, claimed, good, need, true)
}

/// # Buy Pop Slot
///
/// Buys `need` units of an input slot whose current good is `good`
/// and whose demand split is `split`, for the pop at `buyer_at`.
///
/// The same as [`buy_firm_slot`], with [`buy_input`]: an empty split buys
/// `good` alone. Returns the last [`Walk`].
fn buy_pop_slot(
    pops: &mut [Pop], buyer_at: usize, claimed: &mut HashMap<usize, f64>, ctx: &mut ShopCtx<'_>,
    split: &[(usize, f64)], good: usize, need: f64,
) -> Walk {
    if !split.is_empty() {
        let gap = need - claimed.get(&good).copied().unwrap_or(0.0);
        let step = buy_step(ctx.market, ctx.factuals, good);
        let buyer = pops[buyer_at].id as u64;
        for (member, units) in split_units(split, gap, step, buyer, ctx.factuals.bucket_salt) {
            let before = claimed.get(&member).copied().unwrap_or(0.0);
            let walk = buy_input(pops, buyer_at, claimed, ctx, member, before + units);
            let got = (claimed.get(&member).copied().unwrap_or(0.0) - before).max(0.0);
            if got > 0.0 {
                *claimed.entry(good).or_insert(0.0) += got;
            }
            if walk.is_broke() {
                return walk;
            }
        }
    }
    // A locked current good is not sought. Its split names no locked member.
    if is_locked_bucket_current(ctx.factuals, ctx.market, good) {
        return Walk::Done;
    }
    buy_input(pops, buyer_at, claimed, ctx, good, need)
}

/// # Buy Input
///
/// Buys the gap between `need` and stock already claimed.
///
/// The gap is rounded up to [`buy_step`] with [`grid_up`], which holds a
/// float tolerance, so a fraction of a step is still sought and bought as a
/// whole one, as [`buy_firm_input`] does. The fraction left over stays in
/// the buyer's stock. A gap that is 0 buys nothing. A good that cannot be
/// bought is skipped. Bought units are claimed. Returns [`Walk::Broke`] when the
/// purse or the haul cannot pay the next step. `want` is bid through
/// [`note_bid`] before the take.
fn buy_input(
    pops: &mut [Pop], buyer_at: usize, claimed: &mut HashMap<usize, f64>, ctx: &mut ShopCtx<'_>,
    good: usize, need: f64,
) -> Walk {
    let covered = claimed.get(&good).copied().unwrap_or(0.0);
    let want = grid_up((need - covered).max(0.0), buy_step(ctx.market, ctx.factuals, good));
    if want <= 0.0 || !ctx.factuals.is_for_sale(good) {
        return Walk::Done;
    }
    note_bid(ctx, &pops[buyer_at], good, want, None);
    pops[buyer_at].note_sought(good, want);
    let take = take_recipe_input(pops, buyer_at, ctx, good, want);
    if take.units > 0.0 {
        *claimed.entry(good).or_insert(0.0) += take.units;
    }
    take.walk
}

/// # Shop Tier
///
/// Buys toward one level of desire tier `tier`.
///
/// `level` starts at 1. Every desire is shopped until the purse or the haul stops the walk.
/// Returns [`Walk::Done`] when every desire covers the level, [`Walk::Short`]
/// when money remains and a desire does not, and [`Walk::Broke`] when the
/// purse or the haul cannot pay. An empty tier is done. Bids land in `ctx`.
fn shop_tier(
    pops: &mut [Pop], buyer_at: usize, claimed: &mut HashMap<usize, f64>, ctx: &mut ShopCtx<'_>,
    tier: usize, level: f64,
) -> Walk {
    let count = pops[buyer_at].tier_len(tier);
    let mut short = false;
    for index in 0..count {
        let walk = shop_desire(pops, buyer_at, claimed, ctx, tier, index, level);
        if walk.is_broke() {
            return walk;
        }
        if walk == Walk::Short {
            short = true;
        }
    }
    if short { Walk::Short } else { Walk::Done }
}

/// # Kept Implicit Floor
///
/// Whether `slot`'s [`Desire::minimum`] is at least [`Desire::implicit_minimum`].
///
/// `config` supplies the divisor. Returns that check.
fn kept_implicit_floor(desire: &Desire, slot: usize, config: &PopConfig) -> bool {
    desire.minimum(slot, config) + 1e-12 >= desire.implicit_minimum(config)
}

/// # Later Floor Room
///
/// Cap room above the minimum on later goods that kept the implicit floor.
///
/// `ranked` is the cost order. `from` is the first index to count. `amount`
/// is one level. Time and a good that cannot be bought are left out.
/// Returns that room in satisfaction.
fn later_floor_room(
    desire: &Desire, factuals: &Factuals, ranked: &[(usize, usize, f64, f64)], from: usize,
    amount: f64,
) -> f64 {
    let config = &factuals.config.pop;
    let mut room = 0.0;
    for (slot, good, _, _) in ranked.iter().skip(from) {
        if *good == TIME || !factuals.is_for_sale(*good) {
            continue;
        }
        if !kept_implicit_floor(desire, *slot, config) {
            continue;
        }
        let cap = desire.cap(*slot, config);
        let floor = desire.minimum(*slot, config);
        room += (cap - floor).max(0.0) * amount;
    }
    room
}

/// # Desire Ranked
///
/// The goods of `desire`, cheapest per satisfaction first.
///
/// Each entry is the target's slot, its good, its efficiency, and its cost:
/// the price over the efficiency, the Duckats one unit of satisfaction is
/// worth. With `pop.desire_use_wear` a used target's price is only the
/// share a day wears away, see [`PopConfig::desire_use_wear`]. `market`
/// supplies prices. A missing market prices every good at 1,
/// so the goods rank by efficiency. `skip` flags targets to leave out, by
/// slot, and a slot past its end is kept. A good that kept the implicit
/// floor ranks ahead of one that named a lower minimum when the cost ties,
/// and a lower good id breaks what remains. Shopping and eating both walk a
/// desire in this order, with the shares of [`price_shares`]. Returns the
/// ranked goods.
pub(crate) fn desire_ranked(
    desire: &Desire, factuals: &Factuals, market: Option<&Market>, skip: &[bool],
) -> Vec<(usize, usize, f64, f64)> {
    let config = &factuals.config.pop;
    let mut ranked: Vec<(usize, usize, f64, f64)> = desire
        .target
        .iter()
        .enumerate()
        .filter(|(slot, _)| !skip.get(*slot).copied().unwrap_or(false))
        .map(|(slot, target)| {
            debug_assert!(target.efficiency.is_finite() && target.efficiency > 0.0);
            let mut price = market.map_or(1.0, |market| market.price(target.good));
            if config.desire_use_wear && matches!(target.desire_type, DesireTargetType::Use) {
                let decay = factuals.get_good(target.good).map_or(0.0, |good| good.working_decay());
                price *= crate::game::deal::wear_rate(decay, factuals.config.deal.min_wear);
            }
            (slot, target.good, target.efficiency, price / target.efficiency)
        })
        .collect();
    ranked.sort_by(|left, right| {
        left.3
            .partial_cmp(&right.3)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                let left_kept = kept_implicit_floor(desire, left.0, config);
                let right_kept = kept_implicit_floor(desire, right.0, config);
                right_kept.cmp(&left_kept)
            })
            .then(left.1.cmp(&right.1))
    });
    ranked
}

/// # Price Shares
///
/// Share of one level each good in `ranked` aims at, by price.
///
/// Each good weighs one over its cost per satisfaction, so a good at half
/// the cost weighs twice as much. The shares follow the weights, held
/// between each good's [`Desire::minimum`] and [`Desire::cap`], read with
/// `config`: a good pushed past either bound is fixed there, and the rest
/// of the level is split again among the others by weight. With
/// `buyable_only`, which shopping sets, time and a good that cannot be
/// bought get 0. Eating leaves it off, so every good a pop holds takes a
/// share. Returns the shares in `ranked` order.
fn price_shares(
    desire: &Desire, factuals: &Factuals, config: &PopConfig, ranked: &[(usize, usize, f64, f64)],
    buyable_only: bool,
) -> Vec<f64> {
    let mut shares = vec![0.0; ranked.len()];
    let mut free: Vec<usize> = (0..ranked.len())
        .filter(|&at| !buyable_only || (ranked[at].1 != TIME && factuals.is_for_sale(ranked[at].1)))
        .collect();
    let mut fixed: f64 = 0.0;
    while !free.is_empty() {
        let weight = |at: usize| 1.0 / ranked[at].3.max(1e-12);
        let total: f64 = free.iter().map(|&at| weight(at)).sum();
        let left = (1.0 - fixed).max(0.0);
        let mut below = Vec::new();
        let mut above = Vec::new();
        for &at in &free {
            let share = left * weight(at) / total;
            let slot = ranked[at].0;
            if share < desire.minimum(slot, config) {
                below.push(at);
            } else if share > desire.cap(slot, config) {
                above.push(at);
            }
            shares[at] = share;
        }
        // Raising a good to its minimum takes from the rest, so those go first.
        let pinned = if !below.is_empty() { below } else { above };
        if pinned.is_empty() {
            break;
        }
        for &at in &pinned {
            let slot = ranked[at].0;
            let bound = if shares[at] < desire.minimum(slot, config) {
                desire.minimum(slot, config)
            } else {
                desire.cap(slot, config)
            };
            shares[at] = bound;
            fixed += bound;
        }
        free.retain(|at| !pinned.contains(at));
    }
    shares
}

/// # Shop Desire
///
/// Covers one level of one desire from holdings, then from the open offers.
///
/// With `pop.desire_share_by_price`, each good aims at its share from
/// [`price_shares`], cheapest first, plus what earlier goods missed, up to
/// its cap. A good that runs short passes its miss on to the next. What
/// the morning reserve set aside for a good counts toward that good's aim,
/// see [`Pop::cover_slot`]. What the walk claims and buys is added to that
/// cover with [`note_cover`], so eating takes the goods the shop meant for
/// this desire.
///
/// Either way, a level still short then gets a second walk. Each good is
/// tried again in the same [`desire_ranked`] order, cheapest per
/// satisfaction first, with no cap and nothing held back for another
/// good's minimum, for whatever the level still needs. A pop wants a mix, but takes one good when the others cannot be
/// had. The second walk ends when the level is covered, when no offer is
/// left for any good (an absolute shortage, which is still sought), or when
/// the purse or the haul cannot pay ([`Walk::Broke`]). It runs without
/// `desire_share_by_price` too, since it only fills what the first walk left.
///
/// Without that setting the first walk is the minimum rule below. Goods
/// are taken lowest cost per satisfaction first. A good that kept
/// the implicit floor ranks ahead of one that named a lower minimum when
/// that cost ties, and a lower good id breaks what remains. Satisfaction
/// already on the desire, and the morning reserve, count before a purchase.
/// The best good aims at its cap, limited by the level still needed. Each
/// other good aims at its minimum. A miss against that aim, not against
/// the overshoot, is added to the next good's minimum. A minimum under
/// the implicit share is not aimed. Goods that kept the floor take that
/// share, cheapest first, up to their caps. The lower minimum takes it
/// only when those goods cannot. Time and a good that cannot be bought
/// are skipped. Returns whether the level was covered. A buy is bid
/// through [`note_bid`] before the take.

/// # Desire Walk Setup
///
/// Ranked goods, price shares, and the declined floor amount for one desire level.
///
/// `desire` is the desire. `amount` is its level amount. `factuals` supplies
/// the config and sale rules. `market` prices the goods. The best good is
/// skipped when summing declined floors, matching the first walk in
/// [`shop_desire`]. Shares are empty when `desire_share_by_price` is off.
/// Returns the ranked list, the shares, and the total declined satisfaction.
pub(crate) fn desire_walk_setup(
    desire: &Desire, amount: f64, factuals: &Factuals, market: Option<&Market>, skip: &[bool],
    buyable_only: bool,
) -> (Vec<(usize, usize, f64, f64)>, Vec<f64>, f64) {
    let config = &factuals.config.pop;
    let ranked = desire_ranked(desire, factuals, market, skip);
    // The best good takes its cap, so only a later good can decline its floor.
    let mut declined = 0.0;
    let mut seen_best = false;
    for (slot, good, _, _) in &ranked {
        if *good == TIME || !factuals.is_for_sale(*good) {
            continue;
        }
        if !seen_best {
            seen_best = true;
            continue;
        }
        let implicit = desire.implicit_minimum(config);
        let floor = desire.minimum(*slot, config);
        if floor < implicit {
            declined += (implicit - floor) * amount;
        }
    }
    let by_price = config.desire_share_by_price;
    let shares = if by_price {
        price_shares(desire, factuals, config, &ranked, buyable_only)
    } else {
        Vec::new()
    };
    (ranked, shares, declined)
}


/// # First Pass Aim
///
/// Satisfaction one ranked good should still cover on the first shopping walk.
///
/// `by_price` chooses the price-share path. `shares`, `carry`, `best`, and
/// `declined` are the walk state. `covered_by` is what this good already
/// covers. `remaining` is what the level still needs. `amount` is the level.
/// `slot` picks the target. Returns the aim and the updated declined amount.
fn first_pass_aim(
    desire: &Desire, config: &PopConfig, by_price: bool, shares: &[f64], idx: usize,
    slot: usize, amount: f64, carry: f64, best: bool, declined: f64,
    covered_by: f64, remaining: f64, ranked: &[(usize, usize, f64, f64)],
    factuals: &Factuals,
) -> (f64, f64) {
    if by_price {
        let cap_sat = amount * desire.cap(slot, config);
        let aim = ((shares[idx] * amount + carry).min(cap_sat) - covered_by).max(0.0).min(remaining);
        (aim, declined)
    } else {
        let cap_sat = amount * desire.cap(slot, config);
        let min_sat = amount * desire.minimum(slot, config);
        let base = if best {
            cap_sat.min(remaining)
        } else {
            (min_sat + carry).min(cap_sat).min(remaining)
        };
        let room = (cap_sat - base).max(0.0).min((remaining - base).max(0.0));
        let mut boost = 0.0;
        let mut declined = declined;
        if !best && declined > 1e-12 && room > 0.0 {
            if kept_implicit_floor(desire, slot, config) {
                boost = declined.min(room);
            } else {
                let later = later_floor_room(desire, factuals, ranked, idx + 1, amount);
                if declined > later + 1e-12 {
                    boost = (declined - later).min(room);
                }
            }
            declined = (declined - boost).max(0.0);
        }
        (base + boost, declined)
    }
}


/// # Execute Aim
///
/// Claims on-hand stock and buys the gap for one good's aim.
///
/// `needed` is the units the aim still wants. `sought_adjust` is subtracted
/// from the units noted as sought (0 on the first walk, the earlier miss on
/// the second). Returns the satisfaction covered by this step and the walk
/// result. Claimed stock is updated. The caller updates cover and gain.
fn execute_aim(
    pops: &mut [Pop], buyer_at: usize, claimed: &mut HashMap<usize, f64>, ctx: &mut ShopCtx<'_>,
    good: usize, efficiency: f64, needed: f64, sought_adjust: f64,
) -> (f64, f64, f64, Walk) {
    let (market, factuals) = (ctx.market, ctx.factuals);
    let held = claim_on_hand(&mut pops[buyer_at], ctx.offers, claimed, good, needed);
    let buy = satisfaction_buy(needed, held, buy_step(market, factuals, good));
    let take = if buy > 0.0 {
        note_bid(ctx, &pops[buyer_at], good, (buy - sought_adjust).max(0.0), None);
        pops[buyer_at].note_sought(good, (buy - sought_adjust).max(0.0));
        take_from_offers(pops, buyer_at, ctx, good, buy, false, None)
    } else {
        Take { units: 0.0, walk: Walk::Done }
    };
    if take.units > 0.0 {
        *claimed.entry(good).or_insert(0.0) += take.units;
    }
    let covered = (held + take.units) * efficiency;
    (covered, buy, take.units, take.walk)
}


/// # Smooth Rate
///
/// Blends `today` into the optional rate at `slot` with `weight`.
pub(crate) fn smooth_rate(slot: &mut Option<f64>, today: f64, weight: f64) {
    *slot = Some(slot.map_or(today, |prior| prior + weight * (today - prior)));
}

fn shop_desire(
    pops: &mut [Pop], buyer_at: usize, claimed: &mut HashMap<usize, f64>, ctx: &mut ShopCtx<'_>,
    tier: usize, index: usize, level: f64,
) -> Walk {
    let (market, factuals) = (ctx.market, ctx.factuals);
    let amount = pops[buyer_at].desires[tier][index].amount;
    debug_assert!(amount.is_finite() && amount > 0.0);
    if pops[buyer_at].desires[tier][index].target.is_empty() {
        return Walk::Short;
    }
    let config = &factuals.config.pop;
    let desire = &pops[buyer_at].desires[tier][index];
    let (ranked, shares, mut declined) = desire_walk_setup(desire, amount, factuals, Some(market), &[], true);
    let by_price = config.desire_share_by_price;
    // What the morning reserve set aside for each good counts toward that good's aim.
    let have: Vec<f64> = ranked
        .iter()
        .map(|&(slot, ..)| pops[buyer_at].cover_slot(tier, index, level, slot))
        .collect();
    let mut covered_by = have.clone();
    let mut missed = vec![0.0; ranked.len()];
    let mut gained = 0.0;
    let mut carry = 0.0;
    let mut best = true;
    // First pass respects share caps and declined floors. Second pass fills the rest past caps.
    for pass in 0..2 {
        for idx in 0..ranked.len() {
            let (slot, good, efficiency, _) = ranked[idx];
            let credit = level_credit(&pops[buyer_at], tier, index, level);
            let remaining = amount - credit - gained;
            if remaining <= 1e-9 {
                break;
            }
            if good == TIME || !factuals.is_for_sale(good) {
                continue;
            }
            let (needed, aim) = if pass == 0 {
                let (aim, new_declined) = first_pass_aim(
                    &pops[buyer_at].desires[tier][index], config, by_price, &shares, idx,
                    slot, amount, carry, best, declined, covered_by[idx], remaining, &ranked, factuals,
                );
                declined = new_declined;
                best = false;
                if aim <= 1e-12 {
                    continue;
                }
                (aim / efficiency, aim)
            } else {
                (remaining / efficiency, 0.0)
            };
            let adjust = if pass == 0 { 0.0 } else { missed[idx] };
            let (covered, buy, taken, walk) = execute_aim(
                pops, buyer_at, claimed, ctx, good, efficiency, needed, adjust,
            );
            if pass == 0 {
                missed[idx] = (buy - taken).max(0.0);
                carry = (aim - covered).max(0.0);
            }
            gained += covered;
            covered_by[idx] += covered;
            if walk.is_broke() {
                note_cover(&mut pops[buyer_at], tier, index, level, &ranked, &have, &covered_by);
                return walk;
            }
        }
    }
    note_cover(&mut pops[buyer_at], tier, index, level, &ranked, &have, &covered_by);
    let credit = level_credit(&pops[buyer_at], tier, index, level);
    if credit + gained + 1e-9 >= amount { Walk::Done } else { Walk::Short }
}

/// # Note Cover
///
/// Adds what a shop claimed and bought to the goods set aside for one desire.
///
/// `ranked` is [`desire_ranked`]. `have` is what each good already covered
/// before the shop, and `covered` what it covers now, in `ranked` order. The
/// difference goes to [`Pop::add_cover`], so eating reads the goods this
/// shop meant for the desire.
fn note_cover(
    pop: &mut Pop, tier: usize, index: usize, level: f64, ranked: &[(usize, usize, f64, f64)],
    have: &[f64], covered: &[f64],
) {
    for (at, &(slot, ..)) in ranked.iter().enumerate() {
        pop.add_cover(tier, index, level, slot, covered[at] - have[at]);
    }
}

/// # Level Credit
///
/// Satisfaction already covering this level of one desire.
///
/// `tier`, `index`, and `level` pick the desire. Earlier levels consume
/// the desire's stored satisfaction through [`Pop::open_credit`]. The
/// morning reserve of this same level adds [`Pop::desire_hold_at`].
/// Returns that sum.
fn level_credit(pop: &Pop, tier: usize, index: usize, level: f64) -> f64 {
    pop.open_credit(tier, index, level) + pop.desire_hold_at(tier, index, level)
}

/// # Save Days
///
/// Tops savings up to `days` of basic desires, in total.
///
/// One day is [`Pop::day_savings`]. Currency already saved counts.
/// A more durable tender is bought into savings first, paid with strictly
/// less durable loose tender. Loose tender is then parked, least durable
/// first. [`Pop::effective_savings`] becomes that saved value. A day that
/// costs nothing is already reached. Returns
/// [`Walk::Done`] when the total was reached, [`Walk::Short`] when it was
/// not and the purse can still pay, and [`Walk::Broke`] when a purchase
/// cannot be paid. Currency bids land in `ctx`.
fn save_days(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, days: f64,
) -> Walk {
    let market = ctx.market;
    debug_assert!(days.is_finite() && days > 0.0);
    let target = days * pops[buyer_at].day_savings(market);
    pops[buyer_at].records.save_target = target;
    let auction = auction_savings(&pops[buyer_at], market, ctx.factuals);
    if target <= 0.0 || savings_held(&pops[buyer_at], market) + auction + 1e-9 >= target {
        set_effective(pops, buyer_at, market);
        return Walk::Done;
    }
    let walk = buy_durable(pops, buyer_at, ctx, target);
    park_loose(pops, buyer_at, ctx, target);
    set_effective(pops, buyer_at, market);
    if walk.is_broke() {
        return walk;
    }
    if savings_held(&pops[buyer_at], market) + auction_savings(&pops[buyer_at], market, ctx.factuals) + 1e-9 >= target {
        Walk::Done
    } else {
        Walk::Short
    }
}

/// # Buy Durable
///
/// Buys a more durable currency into savings, up to `target`.
///
/// The most durable tender is tried first. The bid is [`units_to_cover`].
/// Payment is loose tender strictly less durable than the currency bought.
/// The units land in savings, not in property. A currency that is not
/// offered, or that the purse cannot start,
/// is skipped. A purse or haul stop ends the buy. `want` is bid through
/// [`note_bid`] before the take. Returns that stop, or [`Walk::Done`] when every
/// currency has been tried.
fn buy_durable(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, target: f64,
) -> Walk {
    let (market, factuals) = (ctx.market, ctx.factuals);
    let mut currencies = market.currencies.clone();
    currencies.sort_by(|&left, &right| {
        factuals.durability(right)
            .partial_cmp(&factuals.durability(left))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(left.cmp(&right))
    });
    for currency in currencies {
        let held = savings_held(&pops[buyer_at], market);
        if held + 1e-9 >= target {
            break;
        }
        let rank = factuals.durability(currency);
        let purse = purse_value(&pops[buyer_at], market, factuals, currency, Some(rank));
        let price = market.price(currency);
        if purse <= 0.0 || !(price.is_finite() && price > 0.0) {
            continue;
        }
        let affordable = units_affordable(purse, price, CURRENCY_STEP);
        let want = units_to_cover(target - held, price, affordable);
        if want <= 0.0 {
            continue;
        }
        note_bid(ctx, &pops[buyer_at], currency, want, Some(rank));
        pops[buyer_at].note_sought(currency, want);
        let take = take_from_offers(pops, buyer_at, ctx, currency, want, true, Some(rank));
        if take.walk.is_broke() {
            return take.walk;
        }
    }
    Walk::Done
}

/// # Park Loose
///
/// Moves loose tender into savings until `target`, or until the purse is short.
///
/// Tender is parked least durable first. A lower good id breaks a tie.
/// The amount is [`units_to_cover`]. The offer falls with the quantity.
/// Aged units leave before fresh.
fn park_loose(pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, target: f64) {
    let (market, factuals) = (ctx.market, ctx.factuals);
    for currency in tender_order(market, factuals) {
        let held = savings_held(&pops[buyer_at], market);
        if held + 1e-9 >= target {
            break;
        }
        let price = market.price(currency);
        if !(price.is_finite() && price > 0.0) {
            continue;
        }
        let have = grid_down(pops[buyer_at].available(currency), CURRENCY_STEP);
        let take = units_to_cover(target - held, price, have);
        if take <= 0.0 {
            continue;
        }
        let buyer_id = pops[buyer_at].id;
        pops[buyer_at].move_to_savings(currency, take);
        reduce_offer_ctx(ctx, Actor::Pop(buyer_id), currency, take);
    }
}

/// # Set Effective
///
/// Stores [`savings_held`] on the buyer's [`Pop::effective_savings`].
fn set_effective(pops: &mut [Pop], buyer_at: usize, market: &Market) {
    pops[buyer_at].effective_savings = savings_held(&pops[buyer_at], market);
}

/// # Savings Held
///
/// Currency already saved plus the pop's bank deposits, at [`Market::price`].
///
/// Deposits are real coin held inside a bank firm and cached on
/// [`Pop::bank_deposits`] by the bank phase. The cache is counted here and
/// is never added to the pop's property, so no coin is double counted. A
/// deposit is not repriced: it is held in the principal coin, whose value
/// is fixed at 1.
fn savings_held(pop: &Pop, market: &Market) -> f64 {
    savings_primary(pop, market) + pop.bank_deposits()
}

/// # Savings Primary
///
/// Currency already saved, at [`Market::price`].
fn savings_primary(pop: &Pop, market: &Market) -> f64 {
    pop.savings
        .iter()
        .map(|(&good, &amount)| {
            debug_assert!(amount.is_finite() && amount >= 0.0);
            amount * market.price(good)
        })
        .sum()
}

/// Auction goods held, valued at market, scaled by time preference.
///
/// Counts as savings so a holder can spend coin without falling below
/// their reserve. `factuals` says which goods are auctioned.
/// Max share of the savings reserve that may sit in auction goods.
///
/// Hard ceiling is 0.85. Time preference scales it. A net horizon around
/// 50 days (preference 50/75) drives the share to 0. Longer horizons
/// raise it toward the ceiling.
pub fn asset_reserve_share(time_preference: f64, base_horizon: f64) -> f64 {
    let net = base_horizon * time_preference;
    if net <= 50.0 {
        return 0.0;
    }
    let t = ((net - 50.0) / 50.0).clamp(0.0, 1.0);
    0.85 * t
}

pub fn auction_savings(pop: &Pop, market: &Market, factuals: &crate::game::factuals::Factuals) -> f64 {
    let share = asset_reserve_share(pop.time_preference, 75.0);
    if share <= 0.0 {
        return 0.0;
    }
    let value: f64 = pop.property.iter()
        .filter(|(good, _)| factuals.get_good(**good).is_some_and(|g| g.is_auctioned()))
        .map(|(&good, row)| row.quantity * market.price(good))
        .sum();
    value * share
}


/// Tender the buyer hands over in one meeting.
struct Coin {
    currency: usize,
    units: f64,
}

/// One meeting that fits the purse and the haul.
struct Priced {
    units: f64,
    coins: Vec<Coin>,
    cover: f64,
}

/// What one meeting with the chosen seller can do.
enum Meeting {
    /// Buy these units.
    Take(Priced),
    /// The next step cannot be paid.
    Halt(Halt),
    /// Nothing further is bought, and the walk continues.
    Stop,
}

/// # Take From Offers
///
/// Buys up to `want` of `good` from other pops.
///
/// `want` is already on [`buy_step`]. Each meeting picks one seller at
/// random, weighted by the units that seller still offers, and takes as
/// many of those units as the bid, the purse, and the haul allow. A
/// further meeting, with its own flat transport cost, runs while `want`
/// remains. A haul that cannot move the next meeting buys transport
/// through [`buy_transport_cover`] and tries the meeting again. A
/// transport good's own meeting is only the flat fee, paid from the units
/// just bought. `into_savings` stores the units in savings. Otherwise a
/// good that is not transport is reserved property, and it is not fresh.
/// Bought transport stays unreserved so it can pay a haul. `below` spends
/// only tender strictly less durable than that. The bill and each currency
/// amount are truncated to [`CURRENCY_STEP`]. A bill that truncates to 0
/// buys nothing. The seller's coins are listed. The buyer spends the
/// haul. Completed units and the tender that paid for them are added to
/// `ctx`. Returns the units moved. [`Walk::Broke`] means the next step
/// could not be paid.
fn take_from_offers(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, good: usize, want: f64,
    into_savings: bool, below: Option<f64>,
) -> Take {
    take_from_offers_as(pops, buyer_at, ctx, good, want, into_savings, below, false)
}

/// # Take Recipe Input
///
/// [`take_from_offers`] for a recipe input of the pop at `buyer_at`, see
/// [`buy_input`]: the take may bump its bid mid-day, see [`bump_bid`].
/// Returns the units moved and how the take ended.
fn take_recipe_input(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, good: usize, want: f64,
) -> Take {
    take_from_offers_as(pops, buyer_at, ctx, good, want, false, None, true)
}

/// # Take From Offers As
///
/// [`take_from_offers`], with `recipe` set when the take buys a recipe
/// input. Returns the units moved and how the take ended.
#[allow(clippy::too_many_arguments)]
fn take_from_offers_as(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, good: usize, want: f64,
    into_savings: bool, below: Option<f64>, recipe: bool,
) -> Take {
    let mut terms = pop_terms(pops, buyer_at, ctx, good);
    if let Some(terms) = terms.as_mut() {
        terms.recipe = recipe;
    }
    let take = take_pop_meetings(pops, buyer_at, ctx, good, want, into_savings, below, &mut terms);
    if let Some(terms) = &terms {
        let buyer = Actor::Pop(pops[buyer_at].id);
        settle_terms(ctx, &pops[buyer_at], buyer, good, want, &take, terms, below);
    }
    take
}

/// # Take Pop Meetings
///
/// The meetings of [`take_from_offers`]. `terms` is the buyer's bid under
/// `deal.enabled`, see [`pick_deal`], and `None` buys at the market price.
/// Returns the units moved and how the take ended.
#[allow(clippy::too_many_arguments)]
fn take_pop_meetings(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, good: usize, want: f64,
    into_savings: bool, below: Option<f64>, terms: &mut Option<Terms>,
) -> Take {
    let (market, factuals) = (ctx.market, ctx.factuals);
    let step = buy_step(market, factuals, good);
    if want <= 0.0 || step <= 0.0 {
        return Take { units: 0.0, walk: Walk::Done };
    }
    let market_price = market.price(good);
    if !(market_price.is_finite() && market_price > 0.0) {
        return Take { units: 0.0, walk: Walk::Done };
    }
    let transport = factuals.get_good(good).filter(|spec| spec.is_transport());
    let mut got = 0.0;
    while got + 1e-12 < want {
        let buyer = Actor::Pop(pops[buyer_at].id);
        let before = RefusalMark::of(ctx, buyer, good, terms);
        let picked = pick_deal(ctx, &pops[buyer_at], below, good, buyer, step, None, terms);
        let picked = second_try_pop(pops, buyer_at, ctx, good, step, below, terms, picked, before);
        let (seller, room, price, seller_concession, buyer_concession) = match picked {
            Pick::Meet { seller, room, price, seller_concession, buyer_concession } => (seller, room, price, seller_concession, buyer_concession),
            Pick::Empty | Pick::PricedOut { .. } => return Take { units: got, walk: Walk::Done },
            Pick::Broke => return Take { units: got, walk: Walk::Broke { good, halt: Halt::Purse } },
        };
        let quote = Quote { stock: &pops[buyer_at], market, factuals, good, price, step, below };
        let limit = (want - got).min(room);
        let priced = match quote.meeting(limit) {
            Meeting::Stop => return Take { units: got, walk: Walk::Done },
            Meeting::Halt(Halt::Transport) => {
                let gap = if transport.is_some() { 0.0 } else { quote.haul_gap(limit) };
                if gap <= 1e-9 || !buy_transport_cover(pops, buyer_at, ctx, gap) {
                    return Take {
                        units: got,
                        walk: Walk::Broke { good, halt: Halt::Transport },
                    };
                }
                continue;
            }
            Meeting::Halt(halt) => {
                return Take { units: got, walk: Walk::Broke { good, halt } };
            }
            Meeting::Take(priced) => priced,
        };
        if priced.units + 1e-12 < step {
            return Take { units: got, walk: Walk::Done };
        }
        pay_coins(pops, buyer_at, seller, ctx, &priced.coins);
        pull_from_seller(pops, ctx, seller, good, priced.units, price);
        ctx.book.deal.note_trade(good, priced.units, price);
        ctx.book.deal.note_deal(buyer, seller, good, priced.units, price);
        if seller_concession.abs() > 1e-12 || buyer_concession.abs() > 1e-12 {
            ctx.book.special_offers.push(crate::game::relations::SpecialOfferRecord {
                buyer,
                seller,
                seller_concession: seller_concession * priced.units,
                buyer_concession: buyer_concession * priced.units,
            });
        }
        if let Some(spec) = transport {
            pops[buyer_at].transport_purchased += spec.transport_cover(priced.units);
            let row = pops[buyer_at].property.entry(good).or_default();
            row.quantity += priced.units;
            // The order pays its own flat fee. The rest stays free to haul.
            spend_named_transport(&mut pops[buyer_at], factuals, ctx.offers, good, priced.cover);
        } else {
            spend_transport(&mut pops[buyer_at], factuals, ctx.offers, priced.cover);
            if into_savings {
                *pops[buyer_at].savings.entry(good).or_insert(0.0) += priced.units;
            } else {
                let row = pops[buyer_at].property.entry(good).or_default();
                row.quantity += priced.units;
                row.reserved += priced.units;
            }
        }
        ctx.book.note_exchange_as(good, priced.units, false, seller.is_firm());
        pops[buyer_at].note_bought(good, priced.units);
        got += priced.units;
    }
    Take { units: got, walk: Walk::Done }
}

/// # Pick Seller
///
/// One seller of `good`, weighted by the units still offered.
///
/// An offer of another good, the buyer's own offer, and an offer with no whole
/// `step` left are left out. The weight is the remaining amount. `rng` draws
/// the roll. Returns the seller and the units of that offer on the grid,
/// or nothing when no offer qualifies.
pub(crate) fn pick_seller_with_relations<'o>(
    offers: impl IntoIterator<Item = &'o SellOffer>, good: usize, buyer: Actor, step: f64, rng: &mut dyn RngCore,
    prefer: Option<Actor>, relations: &crate::game::relations::RelationsStore, loyalty_weight: f64,
) -> Option<(Actor, f64)> {
    let mut choices = Vec::new();
    let mut total = 0.0;
    for offer in offers {
        if offer.good != good || offer.seller == buyer || offer.amount <= 0.0 {
            continue;
        }
        if prefer.is_some_and(|wanted| offer.seller != wanted) {
            continue;
        }
        let room = grid_down(offer.amount, step);
        if room + 1e-12 < step {
            continue;
        }
        let aff = relations.affinity(buyer, offer.seller);
        let weight = offer.amount * (1.0 + aff * loyalty_weight).clamp(0.15, 2.5);
        choices.push((offer.seller, weight, room));
        total += weight;
    }
    if choices.is_empty() || total <= 0.0 {
        return None;
    }
    let mut cursor = (rng.next_u64() as f64) / (u64::MAX as f64) * total;
    for (index, &(seller, weight, room)) in choices.iter().enumerate() {
        cursor -= weight;
        if cursor <= 0.0 || index + 1 == choices.len() {
            return Some((seller, room));
        }
    }
    None
}

pub(crate) fn pick_seller<'o>(
    offers: impl IntoIterator<Item = &'o SellOffer>, good: usize, buyer: Actor, step: f64, rng: &mut dyn RngCore,
    prefer: Option<Actor>,
) -> Option<(Actor, f64)> {
    let mut choices = Vec::new();
    let mut total = 0.0;
    for offer in offers {
        if offer.good != good || offer.seller == buyer || offer.amount <= 0.0 {
            continue;
        }
        if prefer.is_some_and(|wanted| offer.seller != wanted) {
            continue;
        }
        let room = grid_down(offer.amount, step);
        if room + 1e-12 < step {
            continue;
        }
        choices.push((offer.seller, offer.amount, room));
        total += offer.amount;
    }
    if choices.is_empty() || total <= 0.0 {
        return None;
    }
    let mut cursor = (rng.next_u64() as f64) / (u64::MAX as f64) * total;
    for (index, &(seller, weight, room)) in choices.iter().enumerate() {
        cursor -= weight;
        if cursor <= 0.0 || index + 1 == choices.len() {
            return Some((seller, room));
        }
    }
    None
}

/// One buyer's bid for one take of a good while `deal.enabled` is on.
struct Terms {
    /// The bid: the market price times one plus the bid differential and
    /// any wealth bonus, rounded up to the tick, see [`crate::game::deal::bid_price`].
    bid: f64,
    /// Meetings struck so far in this take. The first `deal.random_tries` draw
    /// their seller at random, the rest go to the lowest ask the bid meets.
    meetings: u32,
    /// The take ended with sellers on offer but no ask the bid could meet.
    priced_out: bool,
    /// The take ended with no seller left to meet, none having refused.
    empty: bool,
    /// The take buys a recipe input, see [`buy_input`] and
    /// [`buy_firm_input`], so it may bump its bid mid-day, see [`bump_bid`].
    recipe: bool,
    /// The take already bumped its bid once, so it does not bump again.
    bumped: bool,
}

/// The seller one meeting goes to.
enum Pick {
    /// Meet `seller`, which still offers `room` units on the step, at `price`.
    Meet { seller: Actor, room: f64, price: f64, seller_concession: f64, buyer_concession: f64 },
    /// No seller offers the good.
    Empty,
    /// No ask the bid can meet is left. `cheapest` is the lowest ask on
    /// offer, with its seller, when there is one.
    PricedOut { cheapest: Option<(Actor, f64)> },
    /// No ask the bid can meet is left, and the buyer's purse cannot pay one
    /// step at the market price: the take stops on the purse.
    Broke,
}

/// # Deal Terms
///
/// A buyer's terms for one take of `good`.
///
/// `book` holds its differentials and `actor` is the buyer. A good with no
/// bid differential yet draws one from 0 to `deal.bid_start_max`, see
/// [`crate::game::deal::start_draw`]. `bonus` is the buyer's wealth bonus.
/// With `deal.enabled` off, or for a currency, there are no terms and the
/// take meets at the market price. Returns those terms.
fn deal_terms(
    book: &mut crate::game::deal::DealBook, actor: Actor, good: usize, bonus: f64, ctx: &ShopCtx<'_>,
) -> Option<Terms> {
    let config = &ctx.factuals.config.deal;
    if !config.enabled || ctx.market.is_currency(ctx.factuals, good) {
        return None;
    }
    let tick = ctx.factuals.config.market.price_tick;
    let price = ctx.market.price(good);
    // Seed the absolute bid from the market price on first use, then
    // step it on outcomes. The differential is kept only as the step
    // source; the posted price is the absolute.
    let abs = *book.bid_abs.entry(good).or_insert_with(|| {
        let diff = *book
            .bid
            .entry(good)
            .or_insert_with(|| crate::game::deal::start_draw(actor, good, true, config.bid_start_max));
        crate::game::deal::bid_price(price, diff, 0.0, tick)
    });
    let bid = crate::game::deal::on_grid(abs * (1.0 + bonus), tick, true);
    Some(Terms { bid, meetings: 0, priced_out: false, empty: false, recipe: false, bumped: false })
}

/// # Pop Terms
///
/// [`deal_terms`] for the pop at `buyer_at`, with the wealth bonus its coin
/// in the principal currency earns against [`Market::deal_mean_coin`], see
/// [`crate::game::deal::wealth_bonus`]. Returns those terms.
fn pop_terms(pops: &mut [Pop], buyer_at: usize, ctx: &ShopCtx<'_>, good: usize) -> Option<Terms> {
    let config = &ctx.factuals.config.deal;
    let coin = ctx.market.principal().map_or(0.0, |principal| pops[buyer_at].holding(principal));
    let bonus = crate::game::deal::wealth_bonus(coin, ctx.market.deal_mean_coin, config.wealth_bonus_rate, config.wealth_bonus_max);
    let actor = Actor::Pop(pops[buyer_at].id);
    deal_terms(&mut pops[buyer_at].deal, actor, good, bonus, ctx)
}

/// # Firm Terms
///
/// [`deal_terms`] for `firm`, which earns no wealth bonus. Returns those terms.
fn firm_terms(firm: &mut Firm, ctx: &ShopCtx<'_>, good: usize) -> Option<Terms> {
    let actor = Actor::Firm(firm.id);
    deal_terms(&mut firm.deal, actor, good, 0.0, ctx)
}

/// The deal records of priced-out takes before one meeting, so a refusal a
/// mid-day bump then clears can be taken back, see [`second_try`].
struct RefusalMark {
    priced_out_takes: u64,
    /// The try the priced-out pick was counted at, and the counts there
    /// before it.
    at: usize,
    tries_at: u64,
    misses_at: u64,
    refused: crate::game::util::HashSet<(Actor, usize)>,
    seller_gaps: HashMap<(Actor, usize), f64>,
    buyer_gap: Option<f64>,
    buyer_seen: bool,
}

impl RefusalMark {
    /// # Of
    ///
    /// The records on `ctx` before `buyer` meets a seller of `good`, with
    /// `terms` the take's bid, whose meetings say which try the pick is.
    /// Returns them.
    fn of(ctx: &ShopCtx<'_>, buyer: Actor, good: usize, terms: &Option<Terms>) -> Self {
        let deal = &ctx.book.deal;
        let outcome = deal.outcomes.get(&(buyer, good));
        let tries = terms.as_ref().map_or(0, |terms| terms.meetings);
        let at = tries.min(ctx.factuals.config.deal.random_tries) as usize;
        Self {
            priced_out_takes: deal.priced_out_takes,
            at,
            tries_at: deal.tries.get(at).copied().unwrap_or(0),
            misses_at: deal.misses.get(at).copied().unwrap_or(0),
            refused: deal.refused.clone(),
            seller_gaps: deal.seller_gaps.clone(),
            buyer_gap: outcome.and_then(|outcome| outcome.gap),
            buyer_seen: outcome.is_some(),
        }
    }

    /// # Restore
    ///
    /// Takes back the priced-out pick's records, so they are as they were
    /// before it, except an outcome row that did not exist before, which
    /// stays with no gap, and the retry's own meeting, which stays counted.
    /// `buyer` and `good` name the buyer's outcome.
    fn restore(self, ctx: &mut ShopCtx<'_>, buyer: Actor, good: usize) {
        let deal = &mut ctx.book.deal;
        deal.priced_out_takes = self.priced_out_takes;
        if let Some(tries) = deal.tries.get_mut(self.at) {
            *tries = self.tries_at + tries.saturating_sub(self.tries_at + 1);
        }
        if let Some(misses) = deal.misses.get_mut(self.at) {
            *misses = self.misses_at;
        }
        deal.refused = self.refused;
        deal.seller_gaps = self.seller_gaps;
        if let Some(outcome) = deal.outcomes.get_mut(&(buyer, good)) {
            outcome.gap = if self.buyer_seen { self.buyer_gap } else { None };
        }
    }
}

/// # Producer Ceiling
///
/// The recipe break-even ceiling of `processes` for input `good`, see
/// [`crate::game::market::input_ceiling`], read from `book`. `time_price`
/// is a pop's time price by process, empty for a firm. Returns the
/// ceiling, or `None` when no line needs the good.
fn producer_ceiling(
    processes: Vec<usize>, time_price: HashMap<usize, f64>, book: &crate::game::deal::DealBook, good: usize,
    ctx: &ShopCtx<'_>,
) -> Option<f64> {
    let producer = crate::game::market::Producer {
        processes,
        chronic: crate::game::util::HashSet::default(),
        aggression: 0.0,
        fire_sale: false,
        time_price,
        labor_yield: HashMap::default(),
        reserve_boost: 1.0,
    };
    crate::game::market::input_ceiling(&producer, good, book, ctx.market, ctx.factuals)
}

/// # Bump Bid
///
/// The bid a priced-out recipe-input take raises to on its second try:
/// one tick over the cheapest ask, `cheapest`, on the price grid.
///
/// Returns it only when all of these hold:
/// - the take buys a recipe input and has not bumped yet,
/// - the cheapest ask is over the bid, so price, not the purse, priced it out,
/// - the bumped bid is at most `ceiling`, the recipe's break-even for the
///   input, so the product stays profitable at the new ask,
/// - the purse, `stock` less `below`, pays one `step` at the meet price of
///   the bumped bid and the cheapest ask.
///
/// The bump lives only in the take's [`Terms::bid`]; the stored bid,
/// [`crate::game::deal::DealBook::bid_abs`], is not touched, so it does not
/// carry into later days except through the prices actually paid.
fn bump_bid(
    ctx: &ShopCtx<'_>, stock: &dyn Stock, below: Option<f64>, good: usize, step: f64, terms: &Terms,
    cheapest: Option<(Actor, f64)>, ceiling: Option<f64>,
) -> Option<f64> {
    if !terms.recipe || terms.bumped {
        return None;
    }
    let (_, ask) = cheapest?;
    if !(ask.is_finite() && ask > terms.bid + 1e-12) {
        return None;
    }
    let ceiling = ceiling.filter(|ceiling| ceiling.is_finite())?;
    let tick = ctx.factuals.config.market.price_tick;
    let bumped = if tick > 0.0 {
        crate::game::deal::on_grid(ask + tick, tick, true)
    } else {
        ask
    };
    if bumped > ceiling + 1e-12 {
        return None;
    }
    let meet = crate::game::deal::meet_price(bumped, ask, tick);
    let purse = purse_value(stock, ctx.market, ctx.factuals, good, below);
    if step <= 0.0 || units_affordable(purse, meet, step) + 1e-12 < step {
        return None;
    }
    Some(bumped)
}

/// # Second Try
///
/// The second try of a recipe-input take that `picked` priced out.
///
/// When [`bump_bid`] allows it, the take's bid rises to one tick over the
/// cheapest ask and the meeting is picked again, once. A retry that meets
/// a seller clears the refusal the first pick noted, back to `before`, and
/// clears [`Terms::priced_out`], so settling sees a take that bought. Any
/// other pick, or a bump that is not allowed, leaves `picked` as it was.
/// `again` picks the retry. Returns the pick to use.
#[allow(clippy::too_many_arguments)]
fn second_try(
    ctx: &mut ShopCtx<'_>, buyer: Actor, good: usize, terms: &mut Option<Terms>, picked: Pick,
    before: RefusalMark, bumped: Option<f64>,
    again: impl FnOnce(&mut ShopCtx<'_>, &mut Option<Terms>) -> Pick,
) -> Pick {
    let Pick::PricedOut { .. } = picked else {
        return picked;
    };
    let Some(new_bid) = bumped else {
        return picked;
    };
    let Some(terms_mut) = terms.as_mut() else {
        return picked;
    };
    terms_mut.bid = new_bid;
    terms_mut.bumped = true;
    let retry = again(ctx, terms);
    if matches!(retry, Pick::Meet { .. }) {
        before.restore(ctx, buyer, good);
        if let Some(terms_mut) = terms.as_mut() {
            terms_mut.priced_out = false;
        }
    }
    retry
}

/// # Second Try Pop
///
/// [`second_try`] for the pop at `buyer_at`, whose ceiling is its own
/// recipes' [`producer_ceiling`]. Returns the pick to use.
#[allow(clippy::too_many_arguments)]
fn second_try_pop(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, good: usize, step: f64, below: Option<f64>,
    terms: &mut Option<Terms>, picked: Pick, before: RefusalMark,
) -> Pick {
    let Pick::PricedOut { cheapest } = picked else {
        return picked;
    };
    let Some(current) = terms.as_ref().filter(|terms| terms.recipe && !terms.bumped) else {
        return picked;
    };
    let pop = &pops[buyer_at];
    let processes: Vec<usize> = pop.job.lines.iter().map(|line| line.process).collect();
    let time_price: HashMap<usize, f64> = pop
        .job
        .lines
        .iter()
        .enumerate()
        .rev()
        .map(|(at, line)| (line.process, pop.ask_time_price(at, ctx.factuals, Some(ctx.market))))
        .collect();
    let ceiling = producer_ceiling(processes, time_price, &pop.deal, good, ctx);
    let bumped = bump_bid(ctx, pop, below, good, step, current, cheapest, ceiling);
    let buyer = Actor::Pop(pop.id);
    second_try(ctx, buyer, good, terms, picked, before, bumped, |ctx, terms| {
        pick_deal(ctx, &pops[buyer_at], below, good, buyer, step, None, terms)
    })
}

/// # Second Try Firm
///
/// [`second_try`] for `firm`, whose ceiling is its own lines'
/// [`producer_ceiling`]. Returns the pick to use.
#[allow(clippy::too_many_arguments)]
fn second_try_firm(
    firm: &mut Firm, ctx: &mut ShopCtx<'_>, good: usize, step: f64, terms: &mut Option<Terms>, picked: Pick,
    before: RefusalMark,
) -> Pick {
    let Pick::PricedOut { cheapest } = picked else {
        return picked;
    };
    let Some(current) = terms.as_ref().filter(|terms| terms.recipe && !terms.bumped) else {
        return picked;
    };
    let processes: Vec<usize> = firm.production_lines().map(|line| line.process).collect();
    let ceiling = producer_ceiling(processes, HashMap::default(), &firm.deal, good, ctx);
    let bumped = bump_bid(ctx, &*firm, None, good, step, current, cheapest, ceiling);
    let buyer = Actor::Firm(firm.id);
    second_try(ctx, buyer, good, terms, picked, before, bumped, |ctx, terms| {
        pick_deal(ctx, &*firm, None, good, buyer, step, None, terms)
    })
}

/// # Pick Deal
///
/// The seller of `good` the next meeting goes to, and the price.
///
/// With no `terms`, or a `prefer`red seller, it is [`pick_seller`] at the
/// market price. Otherwise only an ask the bid can meet is a choice: its
/// price is at most the bid, and the buyer's purse, `stock` less `below`,
/// pays the meet price, see [`crate::game::deal::meet_price`], for one
/// `step`. A seller with no whole `step` left, and the buyer's own offer, are
/// left out. The first `deal.random_tries` meetings of a take draw a seller
/// at random among the choices, weighted by
/// [`crate::game::deal::pick_weight`] of its ask in [`Market::deal_asks`]
/// and the units it still offers, and the rest go to the lowest ask. A
/// meeting always strikes, so no seller is turned away for its price.
///
/// With sellers on offer but no choice the take is priced out: the want
/// stays unmet and shopping goes on to the next good. Only the cheapest ask
/// on offer is noted as refused, with its gap over the bid for
/// [`crate::game::deal::fail_step`], when that ask is over the bid. A buyer
/// whose purse cannot pay one `step` at the market price, with no choice, is
/// [`Pick::Broke`], so the purse stop is the one it always was. With no
/// seller at all the take is empty. Each meeting and priced-out take is
/// counted on the book. A meeting struck with an ask far under the bid notes
/// the buyer overbid. Returns the pick.
fn pick_deal(
    ctx: &mut ShopCtx<'_>, stock: &dyn Stock, below: Option<f64>, good: usize, buyer: Actor, step: f64,
    prefer: Option<Actor>, terms: &mut Option<Terms>,
) -> Pick {
    let price = ctx.market.price(good);
    // Only this good's offers, in list order.
    ctx.index.sync(ctx.offers);
    let Some(terms) = terms.as_mut().filter(|_| prefer.is_none()) else {
        let offers: &[SellOffer] = ctx.offers;
        let mine = ctx.index.of_good(good).iter().map(|&at| &offers[at]);
        return match pick_seller_with_relations(
            mine,
            good,
            buyer,
            step,
            ctx.rng,
            prefer,
            &ctx.market.relations,
            ctx.factuals.config.relations.loyalty_weight,
        ) {
            Some((seller, room)) => Pick::Meet { seller, room, price, seller_concession: 0.0, buyer_concession: 0.0 },
            None => Pick::Empty,
        };
    };
    let config = &ctx.factuals.config.deal;
    let tick = ctx.factuals.config.market.price_tick;
    let purse = purse_value(stock, ctx.market, ctx.factuals, good, below);
    // The sellers with a whole step left, the ones whose ask the bid can meet,
    // and the cheapest ask of all.
    let mut sellers = 0usize;
    let mut choices: Vec<(Actor, f64, f64)> = Vec::new();
    let mut cheapest: Option<(Actor, f64)> = None;
    ctx.index.read_asks(ctx.offers, ctx.market, good, price, tick);
    for &at in ctx.index.of_good(good) {
        let offer = &ctx.offers[at];
        if offer.good != good || offer.seller == buyer || offer.amount <= 0.0 {
            continue;
        }
        let room = grid_down(offer.amount, step);
        if room + 1e-12 < step {
            continue;
        }
        sellers += 1;
        let ask = ctx.index.ask_at(at);
        if cheapest.is_none_or(|(_, low)| ask < low) {
            cheapest = Some((offer.seller, ask));
        }
        let meet = crate::game::deal::meet_price(terms.bid, ask, tick);
        if terms.bid + 1e-12 >= ask && units_affordable(purse, meet, step) + 1e-12 >= step {
            choices.push((offer.seller, room, ask));
        }
    }
    let at = terms.meetings.min(config.random_tries) as usize;
    if sellers == 0 {
        terms.empty = true;
        return Pick::Empty;
    }
    if choices.is_empty() {
        // A purse that cannot pay one step at the market price stops the walk.
        if units_affordable(purse, price, step) + 1e-12 < step && grid_down(step * price, CURRENCY_STEP) > 0.0 {
            return Pick::Broke;
        }
        terms.priced_out = true;
        ctx.book.deal.priced_out_takes += 1;
        ctx.book.deal.note_try(at, true);
        // Only the cheapest ask is refused, and only when it is over the bid.
        if let Some((seller, ask)) = cheapest {
            if price > 0.0 && ask > terms.bid {
                ctx.book.deal.refused.insert((seller, good));
                ctx.book.deal.note_refusal(buyer, seller, good, (ask - terms.bid) / price);
            }
        }
        return Pick::PricedOut { cheapest };
    }
    let rel_cfg = &ctx.factuals.config.relations;
    let chosen = if terms.meetings < config.random_tries {
        let weights: Vec<f64> = choices
            .iter()
            .map(|&(seller, room, ask)| {
                let base = crate::game::deal::pick_weight(ask, price, room, config.pick_price_slope, config.pick_price_floor);
                let aff = ctx.market.relations.affinity(buyer, seller);
                let mult = (1.0 + aff * rel_cfg.loyalty_weight).clamp(0.15, 2.5);
                base * mult
            })
            .collect();
        let total: f64 = weights.iter().sum();
        let mut cursor = (ctx.rng.next_u64() as f64) / (u64::MAX as f64) * total;
        let mut chosen = choices.len() - 1;
        for (index, weight) in weights.iter().enumerate() {
            cursor -= weight;
            if cursor <= 0.0 {
                chosen = index;
                break;
            }
        }
        chosen
    } else {
        // Lowest effective ask factoring buyer-seller affinity (loyalty).
        let mut best = 0;
        let mut best_aff = ctx.market.relations.affinity(buyer, choices[0].0);
        let mut best_eff = choices[0].2 * (1.0 - best_aff * rel_cfg.loyalty_price_bias).clamp(0.85, 1.15);
        for (index, choice) in choices.iter().enumerate().skip(1) {
            let aff = ctx.market.relations.affinity(buyer, choice.0);
            let eff = choice.2 * (1.0 - aff * rel_cfg.loyalty_price_bias).clamp(0.85, 1.15);
            if eff + 1e-12 < best_eff || ((eff - best_eff).abs() <= 1e-12 && aff > best_aff + 1e-12) {
                best = index;
                best_aff = aff;
                best_eff = eff;
            }
        }
        best
    };
    terms.meetings += 1;
    let (seller, room, ask) = choices[chosen];
    let base_meet = crate::game::deal::meet_price(terms.bid, ask, tick);
    let spread = (terms.bid - ask).max(0.0);
    let max_tilt = ctx.factuals.config.relations.special_offer_max_tilt.clamp(0.0, 1.0);
    let buyer_tilt = match buyer {
        Actor::Firm(id) => ctx.market.special_offer_tilt.get(&id).copied().unwrap_or(0.0),
        _ => 0.0,
    };
    let seller_tilt = match seller {
        Actor::Firm(id) => ctx.market.special_offer_tilt.get(&id).copied().unwrap_or(0.0),
        _ => 0.0,
    };
    let (meet, seller_concession, buyer_concession) = if spread > 1e-12
        && max_tilt > 0.0
        && (buyer_tilt.abs() > 1e-12 || seller_tilt.abs() > 1e-12)
    {
        let net_shift = (buyer_tilt - seller_tilt).clamp(-max_tilt, max_tilt);
        let candidate = crate::game::deal::on_grid(
            (base_meet + net_shift * spread * 0.5).clamp(ask, terms.bid),
            tick,
            false,
        );
        if units_affordable(purse, candidate, step) + 1e-12 >= step {
            (candidate, seller_tilt * spread * 0.5, buyer_tilt * spread * 0.5)
        } else {
            (base_meet, 0.0, 0.0)
        }
    } else {
        (base_meet, 0.0, 0.0)
    };
    ctx.book.deal.note_try(at, false);
    // A bid far over the ask pays half the excess too much. The buyer takes a
    // small step down for it, see `deal.overbid_margin`.
    if price > 0.0 && (terms.bid - ask) / price > config.overbid_margin + 1e-12 {
        ctx.book.deal.note_overbid(buyer, good);
    }
    Pick::Meet { seller, room, price: meet, seller_concession, buyer_concession }
}

/// # Settle Terms
///
/// Books how one take under `terms` ended.
///
/// `stock` is the buyer, `actor` its id, and `want` the units it sought.
/// The purse, see [`purse_value`] with `below`, can pay the bid when it
/// covers one buy step at it. A priced-out take records its bid as a
/// would-pay bid and the units it still wanted, and, when the purse can
/// pay the bid, a stand-in bid and a raise. A take that found no seller at
/// all records a stand-in bid when the purse can pay it, and notes that no
/// seller was found, which raises the bid by the most if the buyer bought
/// nothing all day. Any take that bought units notes it. A take whose purse
/// could pay its bid, or that bought units, adds `want` and the units it
/// bought to the buyer's fill for the day.
#[allow(clippy::too_many_arguments)]
fn settle_terms(
    ctx: &mut ShopCtx<'_>, stock: &dyn Stock, actor: Actor, good: usize, want: f64, take: &Take, terms: &Terms,
    below: Option<f64>,
) {
    let step = buy_step(ctx.market, ctx.factuals, good);
    let purse = purse_value(stock, ctx.market, ctx.factuals, good, below);
    let affordable = step > 0.0 && units_affordable(purse, terms.bid, step) + 1e-12 >= step;
    let deal = &mut ctx.book.deal;
    if terms.priced_out {
        let row = deal.priced_out.entry(good).or_insert((0.0, 0.0, 0));
        row.0 += (want - take.units).max(0.0);
        row.1 += terms.bid;
        row.2 += 1;
        if affordable {
            let row = deal.stand_in.entry(good).or_insert((0.0, 0));
            row.0 += terms.bid;
            row.1 += 1;
            deal.outcomes.entry((actor, good)).or_default().raise = true;
        } else if purse > 0.0 && take.units + 1e-9 < want {
            // Cannot pay the bid, but has coin. Post what one unit of
            // that coin would buy at, so the book still sees a buyer.
            let row = deal.stand_in.entry(good).or_insert((0.0, 0));
            row.0 += purse;
            row.1 += 1;
        }
    } else if terms.empty && take.units + 1e-9 < want {
        if affordable {
            let row = deal.stand_in.entry(good).or_insert((0.0, 0));
            row.0 += terms.bid;
            row.1 += 1;
            // The take met no seller. If the buyer bought nothing all day it
            // raises its bid by the most.
            deal.outcomes.entry((actor, good)).or_default().no_seller = true;
        } else if purse > 0.0 {
            let row = deal.stand_in.entry(good).or_insert((0.0, 0));
            row.0 += purse;
            row.1 += 1;
        }
    }
    if take.units > 1e-9 {
        deal.outcomes.entry((actor, good)).or_default().bought = true;
    }
    if affordable || take.units > 1e-9 {
        let row = deal.outcomes.entry((actor, good)).or_default();
        row.wanted += want.max(0.0);
        row.got += take.units.max(0.0);
    }
}

/// One buyer's terms for meetings that buy `good`.
///
/// `price` and `step` are the good's market price and buy grid. `below`
/// spends only tender strictly less durable than that. The good being
/// bought is never spent as tender.
struct Quote<'a> {
    stock: &'a dyn Stock,
    market: &'a Market,
    factuals: &'a Factuals,
    good: usize,
    price: f64,
    step: f64,
    below: Option<f64>,
}

impl Quote<'_> {
    /// # Meeting
    ///
    /// The most of the good one meeting can buy, up to `limit`.
    ///
    /// `limit` is the bid still open and the seller's remaining offer, already
    /// on the step. The purse caps that, least durable tender first. When the
    /// world has a transport good, the haul caps it further: one flat fee for
    /// the meeting plus bulk of the units and of the tender that pays for
    /// them. Buying transport itself costs only that flat fee, and the units
    /// being bought count toward it. A quantity whose goods bill truncates to
    /// 0 buys nothing, so the haul is first tried on the smallest quantity
    /// whose bill is at least one [`CURRENCY_STEP`]. A next step the purse
    /// cannot pay is [`Halt::Purse`].
    /// A next step the haul cannot move is [`Halt::Transport`]. Returns that
    /// meeting.
    fn meeting(&self, limit: f64) -> Meeting {
        let step = self.step;
        let room_cap = grid_down(limit, step);
        if room_cap + 1e-12 < step {
            return Meeting::Stop;
        }
        let afford = self.affordable();
        if afford + 1e-12 < step {
            let bill = grid_down(step * self.price, CURRENCY_STEP);
            if bill <= 0.0 {
                return Meeting::Stop;
            }
            return Meeting::Halt(Halt::Purse);
        }
        let cap = grid_down(room_cap.min(afford), step);
        if cap + 1e-12 < step {
            return Meeting::Stop;
        }
        if let Ok(priced) = self.priced(cap) {
            return Meeting::Take(priced);
        }
        // A world with no transport good does not shrink a bill the purse was quoted as covering.
        if !self.factuals.has_transport() {
            let bill = grid_down(cap * self.price, CURRENCY_STEP);
            if bill <= 0.0 {
                return Meeting::Stop;
            }
            return Meeting::Halt(Halt::Purse);
        }
        // The smallest quantity whose bill is at least one coin step.
        let one = grid_up(CURRENCY_STEP / self.price, step).max(step).min(cap);
        if let Err(halt) = self.priced(one) {
            // A goods bill that truncates to nothing is not a failed purse.
            if grid_down(one * self.price, CURRENCY_STEP) <= 0.0 {
                return Meeting::Stop;
            }
            return Meeting::Halt(halt);
        }
        match self.largest_haul(cap) {
            Some(priced) => Meeting::Take(priced),
            None => Meeting::Halt(Halt::Transport),
        }
    }

    /// # Affordable
    ///
    /// Units of the good the buyer's purse can pay, on the step.
    ///
    /// The purse is [`purse_value`] under these terms. Returns
    /// [`units_affordable`] for it.
    fn affordable(&self) -> f64 {
        let purse = purse_value(self.stock, self.market, self.factuals, self.good, self.below);
        units_affordable(purse, self.price, self.step)
    }

    /// # Largest Haul
    ///
    /// The largest multiple of the step, up to `cap`, whose purse and haul both fit.
    ///
    /// The search treats a miss as every larger quantity missing too. One step
    /// is the smallest candidate. Returns that purchase, or nothing when none fit.
    fn largest_haul(&self, cap: f64) -> Option<Priced> {
        let max_steps = grid_steps(cap, self.step);
        if max_steps == 0 {
            return None;
        }
        let mut best = None;
        let mut lo = 1u64;
        let mut hi = max_steps;
        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let units = grid_down((mid as f64) * self.step, self.step).min(cap);
            if let Ok(priced) = self.priced(units) {
                best = Some(priced);
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }
        best
    }

    /// # Priced
    ///
    /// The coins and haul for buying `units` of the good, when both fit.
    ///
    /// The coins are [`Self::coins_for`]. The haul is [`Self::haul`] for
    /// those units and those coins. Cover still on hand has to meet it.
    /// Returns that purchase. A non-positive quantity, a bill that truncates
    /// to 0, or a purse that cannot cover it is [`Halt::Purse`]. A haul that
    /// cannot move it is [`Halt::Transport`].
    fn priced(&self, units: f64) -> Result<Priced, Halt> {
        if !units.is_finite() || units <= 0.0 {
            return Err(Halt::Purse);
        }
        let coins = self.coins_for(units).ok_or(Halt::Purse)?;
        let (cover, free) = self.haul(units, &coins);
        if cover > 0.0 && free + 1e-9 < cover {
            return Err(Halt::Transport);
        }
        Ok(Priced { units, coins, cover })
    }

    /// # Haul Gap
    ///
    /// Cover still missing for one meeting.
    ///
    /// `limit` is the units still wanted and still offered. The purse caps
    /// that, on the step. The haul is [`Self::haul`] for those units. Cover
    /// already on hand is subtracted. Returns the positive gap, or 0 when the
    /// meeting is not short of haul.
    fn haul_gap(&self, limit: f64) -> f64 {
        let room_cap = grid_down(limit, self.step);
        if room_cap + 1e-12 < self.step {
            return 0.0;
        }
        let cap = grid_down(room_cap.min(self.affordable()), self.step);
        if cap + 1e-12 < self.step {
            return 0.0;
        }
        let Some(coins) = self.coins_for(cap) else {
            return 0.0;
        };
        let (cover, free) = self.haul(cap, &coins);
        (cover - free).max(0.0)
    }

    /// # Coins For
    ///
    /// The loose tender that pays for `units` of the good.
    ///
    /// The goods bill is truncated to [`CURRENCY_STEP`] and planned through
    /// [`plan_payment`]. Returns those coins, or nothing when the bill
    /// truncates to 0 or the purse cannot cover it.
    fn coins_for(&self, units: f64) -> Option<Vec<Coin>> {
        let bill = grid_down(units * self.price, CURRENCY_STEP);
        if bill <= 0.0 {
            return None;
        }
        plan_payment(self.stock, self.market, self.factuals, bill, self.good, self.below)
    }

    /// # Haul
    ///
    /// The cover a meeting for `units` paid with `coins` spends, and the cover that can pay it.
    ///
    /// Returns [`purchase_cover`] and [`cover_on_hand`], in that order.
    fn haul(&self, units: f64, coins: &[Coin]) -> (f64, f64) {
        let cover = purchase_cover(self.factuals, self.market.friction, self.good, units, coins);
        let free = cover_on_hand(self.stock, self.factuals, self.good, units, coins);
        (cover, free)
    }
}

/// # Grid Steps
///
/// How many `step` units fit in `amount`.
///
/// A non-positive amount or step is 0. The count is
/// `(amount / step + 1e-9).floor`. A count past `u64` saturates. Returns
/// that count.
fn grid_steps(amount: f64, step: f64) -> u64 {
    if amount <= 0.0 || step <= 0.0 || !amount.is_finite() {
        return 0;
    }
    let n = (amount / step + 1e-9).floor();
    if n >= u64::MAX as f64 {
        u64::MAX
    } else {
        n as u64
    }
}

/// # Buy Transport Cover
///
/// Buys transport until `gap` cover is on hand, or no offer can add any.
///
/// Offered transport goods are taken most cover per price first. A lower
/// good id breaks a tie. Time and any other good that cannot be bought are
/// left out. One order is large enough for the gap still open and for
/// [`TRANSACTION_COST`], rounded up to the good's buy step. The purchase
/// goes through [`take_from_offers`]. A good the purse cannot start is
/// skipped. Returns whether any cover was added.
fn buy_transport_cover(
    pops: &mut [Pop], buyer_at: usize, ctx: &mut ShopCtx<'_>, gap: f64,
) -> bool {
    let (market, factuals) = (ctx.market, ctx.factuals);
    debug_assert!(gap.is_finite() && gap > 0.0);
    let mut left = gap;
    let mut gained = 0.0;
    for good in transport_by_cover_ctx(ctx, Actor::Pop(pops[buyer_at].id)) {
        if left <= 1e-9 {
            break;
        }
        let Some(spec) = factuals.get_good(good) else {
            continue;
        };
        let efficiency = spec.transport_efficiency();
        if !(efficiency.is_finite() && efficiency > 0.0) {
            continue;
        }
        let price = market.price(good);
        if !(price.is_finite() && price > 0.0) {
            continue;
        }
        let step = buy_step(market, factuals, good);
        let raw = (left + TRANSACTION_COST) / efficiency;
        let need = if step >= 1.0 {
            whole_units_up(raw)
        } else {
            grid_up(raw, step)
        };
        if need + 1e-12 < step {
            continue;
        }
        let before = transport_cover_free(&pops[buyer_at], factuals, &[]);
        note_bid(ctx, &pops[buyer_at], good, need, None);
        pops[buyer_at].note_sought(good, need);
        let take = take_from_offers(pops, buyer_at, ctx, good, need, false, None);
        let after = transport_cover_free(&pops[buyer_at], factuals, &[]);
        let added = (after - before).max(0.0);
        gained += added;
        left = (left - added).max(0.0);
        if matches!(take.walk, Walk::Broke { halt: Halt::Purse, .. }) {
            break;
        }
    }
    gained > 1e-9
}

/// # Transport By Cover
///
/// Offered transport goods, most cover per price first.
///
/// `buyer` does not count its own offer. A good that cannot be bought,
/// or whose price or efficiency is not positive, is left out. A lower good
/// id breaks a tie. Returns that order, each good once.
///
/// Only the goods listed in the day's [`OfferIndex`] are checked, each
/// through its own offers. The order is set by cover per price and good id
/// alone, so it is the one a scan of every offer gives.
fn transport_by_cover_ctx(ctx: &mut ShopCtx<'_>, buyer: Actor) -> Vec<usize> {
    let (market, factuals) = (ctx.market, ctx.factuals);
    ctx.index.sync(ctx.offers);
    let offers: &[SellOffer] = ctx.offers;
    let mut goods: Vec<usize> = Vec::new();
    for good in ctx.index.listed_goods() {
        let Some(spec) = factuals.get_good(good) else {
            continue;
        };
        if !spec.is_transport() || !spec.is_buyable() {
            continue;
        }
        let open = ctx.index.of_good(good).iter().any(|&at| offers[at].seller != buyer && offers[at].amount > 0.0);
        if !open {
            continue;
        }
        let efficiency = spec.transport_efficiency();
        let price = market.price(good);
        if !(efficiency.is_finite() && efficiency > 0.0 && price.is_finite() && price > 0.0) {
            continue;
        }
        goods.push(good);
    }
    sort_by_cover(&mut goods, market, factuals);
    goods
}

/// Sorts transport `goods` most cover per price first, a lower good id
/// first on a tie.
fn sort_by_cover(goods: &mut [usize], market: &Market, factuals: &Factuals) {
    goods.sort_by(|&left, &right| {
        let score = |good: usize| {
            let efficiency = factuals
                .get_good(good)
                .map(|spec| spec.transport_efficiency())
                .unwrap_or(0.0);
            efficiency / market.price(good)
        };
        score(right)
            .partial_cmp(&score(left))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(left.cmp(&right))
    });
}

/// # Purchase Cover
///
/// Haul cover one meeting spends to buy `units` of `good`.
///
/// A transport good costs [`TRANSACTION_COST`] and no bulk. Any other
/// good uses [`basket_bill`]. A world with no transport good costs
/// nothing. Returns that cover.
fn purchase_cover(
    factuals: &Factuals, friction: f64, good: usize, units: f64, coins: &[Coin],
) -> f64 {
    if !factuals.has_transport() {
        return 0.0;
    }
    if factuals.get_good(good).is_some_and(|spec| spec.is_transport()) {
        return TRANSACTION_COST;
    }
    basket_bill(factuals, friction, good, units, coins)
}

/// # Cover On Hand
///
/// Transport cover that can pay for buying `units` of `good`.
///
/// [`transport_cover_free`] is the stock after `coins` leave. When `good`
/// is transport, the units being bought add their cover too, so the order
/// can pay its own flat fee. Returns that cover.
fn cover_on_hand(
    stock: &dyn Stock, factuals: &Factuals, good: usize, units: f64, coins: &[Coin],
) -> f64 {
    let free = transport_cover_free(stock, factuals, coins);
    let incoming = factuals
        .get_good(good)
        .filter(|spec| spec.is_transport())
        .map(|spec| spec.transport_cover(units))
        .unwrap_or(0.0);
    free + incoming
}

/// # Basket Bill
///
/// Transport cover for moving `units` of `good` and the `coins` that pay for it.
///
/// Both sides of the basket count. [`transport_bill`] decides the cover.
/// Returns that cover.
fn basket_bill(factuals: &Factuals, friction: f64, good: usize, units: f64, coins: &[Coin]) -> f64 {
    let mut basket = HashMap::default();
    if units != 0.0 {
        basket.insert(good, units);
    }
    for coin in coins {
        if coin.units != 0.0 {
            *basket.entry(coin.currency).or_insert(0.0) += coin.units;
        }
    }
    transport_bill(factuals, friction, &basket)
}

/// # Transport Bill
///
/// Cover the buyer spends to move `basket` once.
///
/// `basket` maps a good to the units of it that change hands. `friction`
/// is the market's bulk multiplier. A world with no transport good costs
/// nothing. Otherwise the cost is [`TRANSACTION_COST`] plus
/// [`BULK_HAUL_SHARE`] of bulk times `friction`, and not below
/// [`TRANSACTION_COST`]. An immobile good adds no bulk. `friction` below 0
/// counts as 0. Negative bulk cannot pull the cost under the flat fee.
/// Returns that cover.
fn transport_bill(factuals: &Factuals, friction: f64, basket: &HashMap<usize, f64>) -> f64 {
    if !factuals.has_transport() {
        return 0.0;
    }
    let mut bulk = 0.0;
    for (&good, &qty) in basket {
        if qty == 0.0 {
            continue;
        }
        let Some(spec) = factuals.get_good(good) else {
            continue;
        };
        if spec.is_immobile() {
            continue;
        }
        bulk += spec.bulk() * qty.abs();
    }
    let flat = TRANSACTION_COST;
    let hauled = bulk * BULK_HAUL_SHARE * friction.max(0.0);
    (flat + hauled).max(flat)
}

/// # Transport Cover Free
///
/// Unreserved transport cover on `pop`, after `coins` leave.
///
/// A coin that is itself transport is taken out of the stock it would
/// spend. Other coins stay. Each transport good contributes its available
/// units times its efficiency. Returns that cover.
fn transport_cover_free(stock: &dyn Stock, factuals: &Factuals, coins: &[Coin]) -> f64 {
    let mut leaving = HashMap::default();
    for coin in coins {
        if factuals.get_good(coin.currency).is_some_and(|good| good.is_transport()) {
            *leaving.entry(coin.currency).or_insert(0.0) += coin.units;
        }
    }
    let mut cover = 0.0;
    for (good, available) in stock.stacks() {
        let Some(spec) = factuals.get_good(good) else {
            continue;
        };
        if !spec.is_transport() {
            continue;
        }
        let gone = leaving.get(&good).copied().unwrap_or(0.0);
        let free = (available - gone).max(0.0);
        cover += spec.transport_cover(free);
    }
    cover
}

/// # Plan Payment
///
/// The loose tender that pays `bill`.
///
/// Tender is taken least durable first. A lower good id breaks a tie.
/// `skip_good` is not spent. `below` keeps tender that is at least that
/// durable. Each currency spends [`units_to_cover`] of what is still
/// unpaid, and does not pass the stack on hand. A stack that cannot
/// finish the bill leaves the rest for the next currency. Returns those
/// coins when they cover `bill`, and nothing when they leave any of it.
fn plan_payment(
    stock: &dyn Stock, market: &Market, factuals: &Factuals, bill: f64, skip_good: usize,
    below: Option<f64>,
) -> Option<Vec<Coin>> {
    let mut left = bill;
    let mut coins = Vec::new();
    for currency in tender_order(market, factuals) {
        if currency == skip_good {
            continue;
        }
        if let Some(limit) = below {
            if factuals.durability(currency) + 1e-12 >= limit {
                continue;
            }
        }
        if left <= 1e-9 {
            break;
        }
        let have = grid_down(stock.available(currency) + stock.checking_available(currency, market), CURRENCY_STEP);
        if have <= 0.0 {
            continue;
        }
        let price = market.price(currency);
        if !(price.is_finite() && price > 0.0) {
            continue;
        }
        let spend = units_to_cover(left, price, have);
        if spend <= 0.0 {
            continue;
        }
        coins.push(Coin { currency, units: spend });
        left -= spend * price;
    }
    (left <= 1e-9).then_some(coins)
}

/// # Pay Coins
///
/// Pays `coins` to `seller` from the buyer's loose tender.
///
/// Aged units leave before fresh. The buyer's offer falls with the coins.
/// Coins received are listed on the seller and are not fresh.
/// # Find Firm In Context
///
/// Looks up firm [id] in ctx.firms_before or ctx.firms_after.
fn find_firm_in_ctx<'a>(ctx: &'a ShopCtx<'_>, id: usize) -> Option<&'a Firm> {
    ctx.firms_before
        .iter()
        .find(|f| f.id == id)
        .or_else(|| ctx.firms_after.iter().find(|f| f.id == id))
}

/// # Find Firm In Context Mut
///
/// Mutably looks up firm [id] in ctx.firms_before or ctx.firms_after.
fn find_firm_in_ctx_mut<'a>(ctx: &'a mut ShopCtx<'_>, id: usize) -> Option<&'a mut Firm> {
    if let Some(pos) = ctx.firms_before.iter().position(|f| f.id == id) {
        return Some(&mut ctx.firms_before[pos]);
    }
    if let Some(pos) = ctx.firms_after.iter().position(|f| f.id == id) {
        return Some(&mut ctx.firms_after[pos]);
    }
    None
}

/// # Pay Via Checking
///
/// Pays up to [want] of [currency] from [buyer]'s primary checking account at
/// [buyer_bank_id] to [seller]. Bookkeeping layer over existing payments:
/// same-bank transfers debit and credit instantly with no coin movement;
/// cross-bank transfers debit and credit instantly and record a daily net
/// settlement position; payments to recipients without checking transfer
/// ordinary coin from the paying bank. Returns the amount paid from checking.
fn pay_via_checking(
    buyer: Actor,
    seller: Actor,
    currency: usize,
    want: f64,
    buyer_bank_id: usize,
    pops: &mut [Pop],
    ctx: &mut ShopCtx<'_>,
) -> f64 {
    if ctx.market.principal() != Some(currency) || want <= 1e-9 {
        return 0.0;
    }
    let Some(bal) = find_firm_in_ctx(ctx, buyer_bank_id)
        .and_then(|f| f.checking_bank())
        .filter(|cb| cb.enabled && !cb.closing)
        .map(|cb| cb.balance_of(buyer))
    else {
        return 0.0;
    };
    if bal <= 1e-9 {
        return 0.0;
    }

    // Paying the checking bank host firm itself: debit deposit, coin stays in bank.
    if seller == Actor::Firm(buyer_bank_id) {
        let pay = want.min(bal);
        if let Some(bank_firm) = find_firm_in_ctx_mut(ctx, buyer_bank_id) {
            if let Some(cb) = bank_firm.checking_bank_mut() {
                let debited = cb.debit_deposit(buyer, pay);
                cb.transfers_today = cb.transfers_today.saturating_add(1);
                cb.transfer_volume_today += debited;
                return debited;
            }
        }
        return 0.0;
    }

    let seller_bank_id = match seller {
        Actor::Pop(pid) => pops.iter().find(|p| p.id == pid).and_then(|p| p.checking_bank()),
        Actor::Firm(fid) => find_firm_in_ctx(ctx, fid).and_then(|f| f.checking_bank_account()),
        _ => None,
    };

    // Case 1: Same checking bank — instant book transfer, coin stays in bank.
    if seller_bank_id == Some(buyer_bank_id) {
        let pay = want.min(bal);
        let new_seller_bal = if let Some(bank_firm) = find_firm_in_ctx_mut(ctx, buyer_bank_id) {
            if let Some(cb) = bank_firm.checking_bank_mut() {
                let debited = cb.debit_deposit(buyer, pay);
                cb.credit_deposit(seller, debited);
                cb.transfers_today = cb.transfers_today.saturating_add(1);
                cb.transfer_volume_today += debited;
                Some((debited, cb.balance_of(seller)))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((debited, sbal)) = new_seller_bal {
            match seller {
                Actor::Pop(pid) => {
                    if let Some(p) = pops.iter_mut().find(|p| p.id == pid) {
                        p.set_checking_account(Some(buyer_bank_id), sbal);
                    }
                }
                Actor::Firm(fid) => {
                    if let Some(f) = find_firm_in_ctx_mut(ctx, fid) {
                        f.set_checking_account(Some(buyer_bank_id), sbal);
                    }
                }
                _ => {}
            }
            return debited;
        }
        return 0.0;
    }

    // Case 2: Another open checking bank — instant credit + daily net settlement position.
    if let Some(other_bank_id) = seller_bank_id {
        let other_open = find_firm_in_ctx(ctx, other_bank_id)
            .and_then(|f| f.checking_bank())
            .is_some_and(|cb| cb.enabled && !cb.closing);
        if other_open {
            let pay = want.min(bal);
            let debited = if let Some(payer_bank) = find_firm_in_ctx_mut(ctx, buyer_bank_id) {
                if let Some(cb) = payer_bank.checking_bank_mut() {
                    let d = cb.debit_deposit(buyer, pay);
                    if d > 0.0 {
                        *cb.net_due.entry(other_bank_id).or_insert(0.0) += d;
                        cb.transfers_today = cb.transfers_today.saturating_add(1);
                        cb.transfer_volume_today += d;
                    }
                    d
                } else {
                    0.0
                }
            } else {
                0.0
            };
            if debited > 0.0 {
                let sbal = if let Some(payee_bank) = find_firm_in_ctx_mut(ctx, other_bank_id) {
                    if let Some(cb) = payee_bank.checking_bank_mut() {
                        cb.credit_deposit(seller, debited);
                        cb.transfers_today = cb.transfers_today.saturating_add(1);
                        cb.transfer_volume_today += debited;
                        cb.balance_of(seller)
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                match seller {
                    Actor::Pop(pid) => {
                        if let Some(p) = pops.iter_mut().find(|p| p.id == pid) {
                            p.set_checking_account(Some(other_bank_id), sbal);
                        }
                    }
                    Actor::Firm(fid) => {
                        if let Some(f) = find_firm_in_ctx_mut(ctx, fid) {
                            f.set_checking_account(Some(other_bank_id), sbal);
                        }
                    }
                    _ => {}
                }
                return debited;
            }
            return 0.0;
        }
    }

    // Case 3: Recipient without checking — paying bank transfers ordinary coin to recipient.
    let bank_cash = find_firm_in_ctx(ctx, buyer_bank_id)
        .map(|f| f.holding(currency).max(0.0))
        .unwrap_or(0.0);
    let pay = want.min(bal).min(bank_cash);
    if pay <= 1e-9 {
        return 0.0;
    }
    let moved = if let Some(payer_bank) = find_firm_in_ctx_mut(ctx, buyer_bank_id) {
        let m = payer_bank.release_good(currency, pay);
        if m > 0.0 {
            if let Some(cb) = payer_bank.checking_bank_mut() {
                cb.debit_deposit(buyer, m);
                cb.transfers_today = cb.transfers_today.saturating_add(1);
                cb.transfer_volume_today += m;
            }
        }
        m
    } else {
        0.0
    };
    if moved > 0.0 {
        reduce_offer_ctx(ctx, Actor::Firm(buyer_bank_id), currency, moved);
        credit_good(pops, ctx, seller, currency, moved, false);
        raise_offer_ctx(ctx, seller, currency, moved);
    }
    moved
}

fn pay_coins(
    pops: &mut [Pop], buyer_at: usize, seller: Actor, ctx: &mut ShopCtx<'_>, coins: &[Coin],
) {
    debug_assert!(seller != Actor::Pop(pops[buyer_at].id));
    let buyer = Actor::Pop(pops[buyer_at].id);
    for coin in coins {
        if coin.units <= 0.0 {
            continue;
        }
        let paid_checking = if let Some(bank_id) = pops[buyer_at].checking_bank() {
            let paid = pay_via_checking(buyer, seller, coin.currency, coin.units, bank_id, pops, ctx);
            if paid > 0.0 {
                let rem_bal = (pops[buyer_at].checking_balance() - paid).max(0.0);
                pops[buyer_at].set_checking_account(Some(bank_id), rem_bal);
            }
            paid
        } else {
            0.0
        };
        let cash_units = (coin.units - paid_checking).max(0.0);
        if cash_units > 1e-9 {
            let actual = if let Some(row) = pops[buyer_at].property.get_mut(&coin.currency) {
                let take = cash_units.min(row.quantity.max(0.0));
                row.spend_aged_first(take);
                row.quantity -= take;
                take
            } else {
                0.0
            };
            if actual > 0.0 {
                reduce_offer_ctx(ctx, buyer, coin.currency, actual);
                credit_good(pops, ctx, seller, coin.currency, actual, false);
                raise_offer_ctx(ctx, seller, coin.currency, actual);
            }
        }
        ctx.book.note_raised(coin.currency, coin.units);
        ctx.book.note_paid(coin.currency, coin.units);
        let seller_id = match seller { Actor::Pop(id) | Actor::Firm(id) => id, _ => 0 };
        ctx.market.record_event(crate::game::market::SimEvent::Trade {
            buyer: pops[buyer_at].id,
            buyer_firm: false,
            seller: seller_id,
            seller_firm: matches!(seller, Actor::Firm(_)),
            good: coin.currency,
            money: coin.units,
        });
    }
}

/// # Spend Transport
///
/// Spends `cover` of transport from the buyer's unreserved goods.
///
/// The least durable transport good goes first. A lower good id breaks a
/// tie. Each good is spent through [`spend_transport_units`]. The seller
/// does not receive them. `cover` is added to
/// [`Pop::transport_spent`]. A cover of 0 spends nothing.

/// # Transport To Spend
///
/// Units of each transport good to spend against `cover`, least durable first.
///
/// `goods` are the transport goods the actor holds. `available` returns
/// units on hand. Returns the (good, units) pairs and the cover left.
fn transport_to_spend(
    factuals: &Factuals, mut goods: Vec<usize>, cover: f64,
    mut available: impl FnMut(usize) -> f64,
) -> (Vec<(usize, f64)>, f64) {
    debug_assert!(cover.is_finite() && cover >= 0.0);
    if cover <= 0.0 {
        return (Vec::new(), 0.0);
    }
    goods.sort_by(|&left, &right| {
        factuals.durability(left)
            .partial_cmp(&factuals.durability(right))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(left.cmp(&right))
    });
    let mut left = cover;
    let mut take = Vec::new();
    for good in goods {
        if left <= 1e-12 {
            break;
        }
        let Some(spec) = factuals.get_good(good) else {
            continue;
        };
        let efficiency = spec.transport_efficiency();
        if !(efficiency.is_finite() && efficiency > 0.0) {
            continue;
        }
        let have = available(good);
        if have <= 0.0 {
            continue;
        }
        let units = (left / efficiency).min(have);
        if units <= 0.0 {
            continue;
        }
        take.push((good, units));
        left -= spec.transport_cover(units);
    }
    (take, left)
}

fn spend_transport(pop: &mut Pop, factuals: &Factuals, offers: &mut [SellOffer], cover: f64) {
    let goods: Vec<usize> = pop
        .property
        .keys()
        .copied()
        .filter(|&good| factuals.get_good(good).is_some_and(|spec| spec.is_transport()))
        .collect();
    let (take, left) = transport_to_spend(factuals, goods, cover, |good| pop.available(good));
    for (good, units) in take {
        spend_transport_units(pop, offers, good, units);
    }
    debug_assert!(left <= 1e-6, "transport cover was quoted from stock on hand");
    if cover > 0.0 {
        pop.transport_spent += cover;
    }
}

/// # Spend Named Transport
///
/// Spends `cover` from one transport `good` the buyer just received.
///
/// Only that good is spent, through [`spend_transport_units`]. The cover
/// actually taken is added to [`Pop::transport_spent`]. A cover of 0 spends nothing.

/// # Named Transport Units
///
/// Units of one transport `good` to spend against `cover`.
///
/// Returns 0 when the good is missing, has no efficiency, or has none on hand.
fn named_transport_units(
    factuals: &Factuals, good: usize, cover: f64, available: f64,
) -> f64 {
    if cover <= 0.0 {
        return 0.0;
    }
    let Some(spec) = factuals.get_good(good) else {
        return 0.0;
    };
    let efficiency = spec.transport_efficiency();
    if !(efficiency.is_finite() && efficiency > 0.0) {
        return 0.0;
    }
    (cover / efficiency).min(available).max(0.0)
}

fn spend_named_transport(
    pop: &mut Pop, factuals: &Factuals, offers: &mut [SellOffer], good: usize, cover: f64,
) {
    let units = named_transport_units(factuals, good, cover, pop.available(good));
    if units <= 0.0 {
        return;
    }
    spend_transport_units(pop, offers, good, units);
    if let Some(spec) = factuals.get_good(good) {
        pop.transport_spent += spec.transport_cover(units);
    }
}

/// # Spend Transport Units
///
/// Spends `units` of transport `good` from `pop` to pay a haul.
///
/// Aged units leave before fresh. The units are marked spent, and `pop`'s
/// offer falls with them. The row must already be there.
fn spend_transport_units(pop: &mut Pop, offers: &mut [SellOffer], good: usize, units: f64) {
    let row = pop.property.get_mut(&good).expect("transport good has a row");
    row.spend_aged_first(units);
    row.quantity -= units;
    row.spent += units;
    debug_assert!(row.quantity + 1e-9 >= row.reserved);
    reduce_offer(offers, Actor::Pop(pop.id), good, units);
}

/// # Pull From Seller
///
/// Removes `units` of `good` from `seller` and from that offer.
///
/// Aged units leave before fresh. The row must already be there. A firm
/// books the sale at `price`, what the units traded at.
fn pull_from_seller(
    pops: &mut [Pop], ctx: &mut ShopCtx<'_>, seller: Actor, good: usize, units: f64, price: f64,
) {
    match seller {
        Actor::Pop(id) => {
            let seller_at = pops
                .iter()
                .position(|pop| pop.id == id)
                .expect("seller is in the market");
            let row = pops[seller_at]
                .property
                .get_mut(&good)
                .expect("offered good has a row");
            row.spend_aged_first(units);
            row.quantity -= units;
            // Planning reads this after record keeping clears the other flows.
            row.sold += units;
            debug_assert!(row.quantity + 1e-9 >= row.reserved);
        }
        Actor::Firm(id) => {
            let firm = firm_mut(ctx, id);
            {
                let row = firm.property.get_mut(&good).expect("offered good has a row");
                row.spend_aged_first(units);
                row.quantity -= units;
                row.sold += units;
                debug_assert!(row.quantity + 1e-9 >= row.reserve);
            }
            firm.budget.sold_value += units * price;
        }
        Actor::Nation(id) => {
            let nation = ctx
                .nation
                .as_deref_mut()
                .filter(|n| n.id == id)
                .expect("seller is in the market");
            let taken = nation.pay_out(good, units);
            debug_assert!((taken - units).abs() <= 1e-6);
        }
        Actor::Institution(_) => panic!("seller is in the market"),
    }
    reduce_offer_ctx(ctx, seller, good, units);
}

/// # Credit Good
///
/// Adds `units` of `good` to `actor`'s property.
///
/// `sold` also adds them to that row's sales. The units are not fresh.
/// A pop or firm that is not in the market panics.
fn credit_good(
    pops: &mut [Pop], ctx: &mut ShopCtx<'_>, actor: Actor, good: usize, units: f64, sold: bool,
) {
    match actor {
        Actor::Pop(id) => {
            let pop = pops
                .iter_mut()
                .find(|pop| pop.id == id)
                .expect("seller is in the market");
            let row = pop.property.entry(good).or_default();
            row.quantity += units;
            if sold {
                row.sold += units;
            }
        }
        Actor::Firm(id) => {
            let firm = firm_mut(ctx, id);
            let row = firm.property.entry(good).or_default();
            row.quantity += units;
            if sold {
                row.sold += units;
            }
        }
        Actor::Nation(id) => {
            let nation = ctx
                .nation
                .as_deref_mut()
                .filter(|n| n.id == id)
                .expect("seller is in the market");
            nation.receive(good, units);
        }
        Actor::Institution(_) => panic!("seller is in the market"),
    }
}

/// # Firm Mut
///
/// The firm `id` in this shop's firm slices.
///
/// The buyer firm is in neither slice. A missing firm panics. Returns that firm.
fn firm_mut<'a>(ctx: &'a mut ShopCtx<'_>, id: usize) -> &'a mut Firm {
    if let Some(index) = ctx.firms_before.iter().position(|firm| firm.id == id) {
        return &mut ctx.firms_before[index];
    }
    let index = ctx
        .firms_after
        .iter()
        .position(|firm| firm.id == id)
        .expect("seller is in the market");
    &mut ctx.firms_after[index]
}

/// # Claim On Hand
///
/// Claims up to `units` of unclaimed `good` the buyer already holds.
///
/// Claimed stock is reserved, and its offer falls by the same amount.
/// Stock reserved before this walk is not claimed twice. Returns the units
/// claimed.
fn claim_on_hand(
    pop: &mut Pop, offers: &mut [SellOffer], claimed: &mut HashMap<usize, f64>, good: usize,
    units: f64,
) -> f64 {
    if units <= 0.0 {
        return 0.0;
    }
    let held = pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0);
    let spoken = claimed.get(&good).copied().unwrap_or(0.0);
    let take = units.min((held - spoken).max(0.0));
    if take <= 0.0 {
        return 0.0;
    }
    *claimed.entry(good).or_insert(0.0) += take;
    pop.property.get_mut(&good).expect("held good has a row").reserved += take;
    reduce_offer(offers, Actor::Pop(pop.id), good, take);
    take
}

/// # Purse Value
///
/// Loose tender the buyer can spend, at [`Market::price`].
///
/// `skip_good` is left out. `below` leaves out tender that is at least that
/// durable. Each stack is truncated to [`CURRENCY_STEP`] before it is priced.
fn purse_value(
    stock: &dyn Stock, market: &Market, factuals: &Factuals, skip_good: usize, below: Option<f64>,
) -> f64 {
    let mut value = 0.0;
    for &currency in &market.currencies {
        if currency == skip_good {
            continue;
        }
        if let Some(limit) = below {
            if factuals.durability(currency) + 1e-12 >= limit {
                continue;
            }
        }
        let have = grid_down(stock.available(currency), CURRENCY_STEP);
        if have <= 0.0 {
            continue;
        }
        value += have * market.price(currency);
    }
    value
}

/// # Units Affordable
///
/// How many units at `price` the `purse` can pay, on `step`.
///
/// The bill for those units is truncated to [`CURRENCY_STEP`]. A purse that
/// cannot cover that bill steps back one grid. A non-positive price buys
/// nothing.
fn units_affordable(purse: f64, price: f64, step: f64) -> f64 {
    if !(price.is_finite() && price > 0.0) || purse <= 0.0 || step <= 0.0 {
        return 0.0;
    }
    let mut units = grid_down(purse / price, step);
    let bill = grid_down(units * price, CURRENCY_STEP);
    if bill <= 0.0 {
        return 0.0;
    }
    if purse + 1e-9 < bill {
        units = grid_down((units - step).max(0.0), step);
    }
    units
}

/// # Tender Order
///
/// The market's currencies, least durable first.
///
/// A lower good id breaks a tie. Returns that order.
fn tender_order(market: &Market, factuals: &Factuals) -> Vec<usize> {
    let mut ids = market.currencies.clone();
    ids.sort_by(|&left, &right| {
        factuals.durability(left)
            .partial_cmp(&factuals.durability(right))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(left.cmp(&right))
    });
    ids
}

/// # Is Currency
///
/// Whether `good` is a currency of `market`, see [`Market::is_currency`].
///
/// No market has no currency. Returns that check.
pub(crate) fn is_currency(market: Option<&Market>, factuals: &Factuals, good: usize) -> bool {
    market.is_some_and(|market| market.is_currency(factuals, good))
}

/// # Buy Step
///
/// The grid `good` is bought on.
///
/// A currency of `market`, see [`Market::is_currency`], uses
/// [`CURRENCY_STEP`]. Any other good uses 1. Returns that step.
pub(crate) fn buy_step(market: &Market, factuals: &Factuals, good: usize) -> f64 {
    if market.is_currency(factuals, good) {
        CURRENCY_STEP
    } else {
        1.0
    }
}

/// # Satisfaction Buy
///
/// Units to buy so held stock reaches `needed`.
///
/// `needed` is the aimed satisfaction divided by efficiency. `held` is
/// unclaimed stock already covering that aim. The buy is the positive gap
/// times one plus [`BUY_OVERSHOOT`], rounded up. Stock that already meets
/// the aim buys nothing. `step` is 1 for a whole good and [`CURRENCY_STEP`]
/// for a currency. A whole good uses [`whole_units_up`]. Returns that buy.
fn satisfaction_buy(needed: f64, held: f64, step: f64) -> f64 {
    let gap = needed - held;
    if gap <= 1e-12 {
        return 0.0;
    }
    let bumped = gap * (1.0 + BUY_OVERSHOOT);
    if step >= 1.0 {
        whole_units_up(bumped)
    } else {
        grid_up(bumped, step)
    }
}

/// # Grid Down
///
/// Truncates `amount` down to a multiple of `step`.
///
/// A non-positive amount is 0. The multiple is
/// `(amount / step + 1e-9).floor() * step`. When that multiple sits more
/// than a hair above `amount`, the previous step is used. A multiple a
/// hair above `amount` from float rounding is kept as `amount`. The result
/// is not above `amount`.
pub(crate) fn grid_down(amount: f64, step: f64) -> f64 {
    if amount <= 0.0 || step <= 0.0 {
        return 0.0;
    }
    let n = (amount / step + 1e-9).floor();
    let out = n * step;
    // n * step can sit a hair above amount from float rounding. That is
    // still this step. A larger gap means the step is not on hand.
    if out > amount + 1e-9 * step {
        ((n - 1.0).max(0.0) * step).min(amount).max(0.0)
    } else {
        // The step can sit a hair above amount. Never return more than amount.
        out.min(amount).max(0.0)
    }
}

/// # Units To Cover
///
/// How many units at `price` cover `value` from `have`.
///
/// `have` is already on the [`CURRENCY_STEP`] grid. The count rounds up to
/// that step so the priced units reach `value`, and one further step is
/// added when the multiple still prices under `value`. The count does not
/// pass `have`. A non-positive value, or nothing on hand, returns 0.
/// Returns that count.
fn units_to_cover(value: f64, price: f64, have: f64) -> f64 {
    debug_assert!(value.is_finite());
    debug_assert!(price.is_finite() && price > 0.0);
    debug_assert!(have.is_finite() && have >= 0.0);
    if value <= 0.0 || have <= 0.0 {
        return 0.0;
    }
    let mut units = grid_up(value / price, CURRENCY_STEP).min(have);
    if units * price + 1e-9 < value && units + CURRENCY_STEP <= have + 1e-12 {
        units += CURRENCY_STEP;
    }
    debug_assert!(units.is_finite() && units >= 0.0 && units <= have + 1e-12);
    units
}

/// # Grid Up
///
/// Rounds `amount` up to a multiple of `step`.
///
/// A non-positive amount is 0. The multiple is
/// `(amount / step - 1e-9).ceil() * step`. A whole multiple stays put.
fn grid_up(amount: f64, step: f64) -> f64 {
    if amount <= 0.0 || step <= 0.0 {
        return 0.0;
    }
    let n = (amount / step - 1e-9).ceil();
    (n * step).max(0.0)
}

/// # Reduce Offer
///
/// Lowers the offer of `good` from `pop` by `units`.
///
/// An offer that is not listed stays absent. The amount does not fall
/// below 0.
fn reduce_offer(offers: &mut [SellOffer], seller: Actor, good: usize, units: f64) {
    if let Some(offer) = offers
        .iter_mut()
        .find(|offer| offer.seller == seller && offer.good == good)
    {
        offer.amount = (offer.amount - units).max(0.0);
    }
}

/// [`reduce_offer`] through the day's [`OfferIndex`]: the same first
/// listed offer of `good` from `seller` is lowered.
fn reduce_offer_ctx(ctx: &mut ShopCtx<'_>, seller: Actor, good: usize, units: f64) {
    ctx.index.sync(ctx.offers);
    if let Some(&at) = ctx.index.of_seller(seller, good).first() {
        let offer = &mut ctx.offers[at];
        offer.amount = (offer.amount - units).max(0.0);
    }
}

/// [`raise_offer`] through the day's [`OfferIndex`]: the same first listed
/// offer of `good` from `seller` grows, or a new offer is appended, which
/// the next [`OfferIndex::sync`] picks up.
fn raise_offer_ctx(ctx: &mut ShopCtx<'_>, seller: Actor, good: usize, units: f64) {
    ctx.index.sync(ctx.offers);
    if let Some(&at) = ctx.index.of_seller(seller, good).first() {
        ctx.offers[at].amount += units;
    } else {
        ctx.offers.push(SellOffer { seller, good, amount: units });
    }
}

/// # Raise Offer
///
/// Adds `units` of `good` to `pop`'s offer.
///
/// An offer that is already listed grows. Otherwise a new offer is posted.
fn raise_offer(offers: &mut Vec<SellOffer>, seller: Actor, good: usize, units: f64) {
    if let Some(offer) = offers
        .iter_mut()
        .find(|offer| offer.seller == seller && offer.good == good)
    {
        offer.amount += units;
    } else {
        offers.push(SellOffer { seller, good, amount: units });
    }
}

/// One job line while its next target is chosen.
pub(crate) struct LinePlan {
    pub(crate) index: usize,
    /// Profit per time of the line's recipe, see [`line_value`].
    pub(crate) value: f64,
    /// Profit per time at what the line sells, see [`Pop::line_per_time`].
    pub(crate) earned: f64,
    /// Whether the line may take more time: it is not held and the bar did not hold it.
    pub(crate) open: bool,
    /// Whether more of the line's output is sought than offered.
    pub(crate) short: bool,
    /// Whole steps of the morning grant. Never a fraction of a step.
    pub(crate) steps: i32,
    pub(crate) time_per: f64,
    pub(crate) direction: i32,
    /// Whole steps the line moves in `direction`, from [`sized_steps`].
    pub(crate) size: i32,
    /// Whole steps the line never goes under, see [`Pop::labor_keep`]. 0 sets
    /// no floor.
    pub(crate) floor: i32,
    /// What the line's time is worth elsewhere, [`Pop::time_price`] with the
    /// line left out. Growth must beat it and a step down follows from a
    /// line that pays far less than it.
    pub(crate) bar: f64,
}

/// # Household Floor Steps
///
/// The whole plan steps one household's worth of a pop's time takes.
///
/// `step_share` is `pop.plan_step_share` and `households` the pop's
/// household count. A pop's grant is the time of all its households, so one
/// household is the grant over the count: the grant's whole steps over the
/// count, rounded up, at least 1 and at most every step. A count under 1
/// counts as 1. Returns those steps.
pub(crate) fn household_floor_steps(step_share: f64, households: f64) -> i32 {
    let cap = (1.0 / step_share).round() as i32;
    let per = (cap as f64 / households.max(1.0)).ceil() as i32;
    per.clamp(1, cap.max(1))
}

/// # Keeper Floor Steps
///
/// The whole plan steps a labor keeper's line never ends under.
///
/// `household` is one household's share of the grant in steps, see
/// [`household_floor_steps`]. `units` is the labor a day the keeper holds
/// for, `pop.keeper_sought_share` of what buyers recently sought, and
/// `per_step` the units one step makes, see [`step_units`]. The floor is the
/// steps that make `units`, at least one, and never more than `household`.
/// A step that makes nothing keeps the household floor. Returns that.
pub(crate) fn keeper_floor_steps(household: i32, units: f64, per_step: f64) -> i32 {
    if !(per_step > 0.0) || !units.is_finite() {
        return household;
    }
    let needed = ((units.max(0.0) / per_step) - 1e-9).ceil().max(1.0);
    let needed = if needed > i32::MAX as f64 { i32::MAX } else { needed as i32 };
    household.min(needed.max(1))
}

/// # Owner Floor Steps
///
/// The whole plan steps an owner's line of its own firms' labor never ends
/// under.
///
/// `units` is the labor a day the firms need at least: one buy step for each
/// firm. `step`, `time_per`, `amount` and `made_per_time` size one step as
/// [`step_units`] does. The floor is the steps that make `units`, rounded up,
/// and at least `min_steps` (`pop.craft_min_steps`), at most `cap`, every step
/// of the grant. A line with no step units gets `min_steps`. Returns those
/// steps.
pub(crate) fn owner_floor_steps(
    step: f64, time_per: f64, amount: f64, made_per_time: Option<f64>, units: f64, min_steps: i32, cap: i32,
) -> i32 {
    let per_step = step_units(step, time_per, amount, made_per_time);
    let needed = if per_step > 0.0 && units > 0.0 { (units / per_step - 1e-9).ceil() as i32 } else { 0 };
    needed.max(min_steps).clamp(0, cap.max(0))
}

/// # Step Units
///
/// Units of its first output one step of a job line makes.
///
/// `step` is the time in one step, `time_per` the time one run takes, and
/// `amount` the recipe's units per run. `made_per_time` is
/// [`Pop::made_per_time`] for the line: the units it has been making per
/// unit of time, optional inputs and skill included. A positive rate gives
/// `step` times that rate. Otherwise the recipe gives `step / time_per`
/// runs of `amount`. A run that takes no time makes no step units.
/// Returns that count.
pub(crate) fn step_units(step: f64, time_per: f64, amount: f64, made_per_time: Option<f64>) -> f64 {
    if time_per <= 0.0 {
        return 0.0;
    }
    match made_per_time {
        Some(rate) if rate > 0.0 => step * rate,
        _ => step / time_per * amount,
    }
}

/// # Sized Steps
///
/// How many whole steps a job line moves today.
///
/// `steps` is the line's current steps and `direction` its answer, +1 to
/// grow, -1 to shrink, 0 to hold. `units_per_step` is the output one step
/// makes. `sold` is the units of that output the pop sold yesterday, and
/// `row` is the output's market row. `max_steps` is the most it may move.
///
/// A line growing aims at `sold` plus its share of the unmet bids. Its
/// share is `sold` over `volume`, and 0 when nothing traded, so a quiet
/// day does not point the line at the whole pile. A line shrinking aims
/// at `sold`. The aim in steps is that output over `units_per_step`. The
/// line closes [`PLAN_GAP_STEP`] of the gap, at least 1 when the gap is
/// at least 1, and never more than `max_steps`. A hold, no market row,
/// no output per step, or a line growing from no steps moves 1. Returns
/// that count.
pub(crate) fn sized_steps(
    steps: i32, direction: i32, units_per_step: f64, sold: f64, row: Option<&MarketGood>, max_steps: i32,
) -> i32 {
    let Some(row) = row else {
        return 1;
    };
    // A line with no time restarts on one step and grows from what it sells.
    if direction == 0 || units_per_step <= 0.0 || (direction > 0 && steps == 0) {
        return 1;
    }
    let aim = if direction > 0 {
        // Share of the traded volume. Nothing traded means no claim on the
        // unmet pile: aim at own sales only.
        let share = if row.volume > 1e-9 { (sold / row.volume).min(1.0) } else { 0.0 };
        let unmet = (row.sought - row.volume).max(0.0);
        sold + share * unmet
    } else {
        sold
    };
    let aim_steps = (aim / units_per_step - 1e-9).ceil().max(0.0);
    let gap = if direction > 0 { aim_steps - steps as f64 } else { steps as f64 - aim_steps };
    if gap < 1.0 {
        return 0;
    }
    let raw = (gap * crate::game::config::PLAN_GAP_STEP).max(1.0).min(gap);
    (raw.min(max_steps as f64) as i32).clamp(1, max_steps.max(1))
}

/// Grow and decline votes for one job line.
///
/// A check is +1, -1, or 0 when it stays quiet. `tally` sums them.
/// `direction` is +1 to expand, -1 to contract, and 0 to hold, after the
/// time-price bar. `barred` means that bar turned an expansion into a hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlanVotes {
    /// The recipe earns more than it spends, per unit of time.
    pub profit: i32,
    /// The market is taking the good.
    pub salability: i32,
    /// The offer is short, or the posted supply dwarfs the sale.
    pub demand: i32,
    /// This pop's sales against the run and the stock.
    ///
    /// A finish under [`PLAN_RUN_NEAR`] of the ask votes to contract.
    pub luck: i32,
    /// Use covered the inputs and the rot.
    pub decay: i32,
    /// Surviving output is still worth more than the stock lost to price.
    pub durability: i32,
    /// The trend, and one contract vote for each day basic needs are unmet.
    pub living: i32,
    /// A share at 0% wants time. Both shares at 0% add two more.
    pub idle: i32,
    /// The sum of the checks.
    pub tally: i32,
    /// The step after the time-price bar.
    pub direction: i32,
    /// An expansion the time-price bar returned to a hold.
    pub barred: bool,
}

/// # Plan Votes
///
/// The grow and decline checks for one job line.
///
/// `pop` supplies the output's stock, consumption, rot, living samples, and
/// the craft and labor time already on the job. `process` is the recipe.
/// `line` supplies the iterations asked, the iterations finished, and this
/// line's target. `market` prices the goods and supplies salability.
/// `factuals` supplies the default
/// salability and the other lines' processes. `bar` is the line's
/// [`Pop::time_price`] with the line left out. The votes are profit,
/// salability, existing demand, luck, decay, price durability, living,
/// and idle job shares.
/// Demand is [`offer_demand`]. Luck is [`sell_luck`], and a finish under
/// [`PLAN_RUN_NEAR`] of the ask votes to contract. That line does not
/// expand. Living is [`living_vote`]. Each vote is +1, -1,
/// or silent, except an idle share. A craft share at 0% and a labor share
/// at 0% each add one expand vote on a line in that share. Both add two.
/// A total above 1 expands. A total below -1 contracts. A total between
/// them holds.
/// A line whose first output is a currency of `market`, see
/// [`Market::is_currency`], is always taken: the coin it made counts as sold
/// with no stock left over, and salability and demand stay silent, since the
/// book for a currency is offers with no bids.
/// An expansion whose `pay` does not beat `bar` holds; `pay` is the line's
/// profit per time at what it can expect to sell, [`Pop::line_per_time`],
/// and `None` uses the recipe's profit per time. An expansion of a share
/// that is still at 0% is kept. Returns those votes and that step.
pub fn plan_votes(
    pop: &Pop, process: &Process, line: &JobLine, market: Option<&Market>,
    factuals: &Factuals, bar: f64, pay: Option<f64>,
) -> PlanVotes {
    debug_assert!(line.attempted.is_finite() && line.attempted >= 0.0);
    debug_assert!(line.completed.is_finite() && line.completed >= 0.0);
    debug_assert!(bar.is_finite());
    let profit = line_value(process, market, factuals).per_time;
    // The largest non-time output is the good these votes measure.
    let mut output_good = None;
    let mut output_amount = 0.0;
    for row in &process.outputs {
        if row.good == TIME {
            continue;
        }
        if output_good.is_none() || row.amount > output_amount {
            output_good = Some(row.good);
            output_amount = row.amount;
        }
    }
    // Units finished: the iterations times the recipe amount.
    let output = line.completed * output_amount;
    let price = output_good.map(|good| market_price(market, good)).unwrap_or(1.0);
    // Inputs spent by those iterations, priced in the output good.
    let input_value = spent_input_value(process, market, factuals, line.completed);
    let input_cost = if price > 0.0 { input_value / price } else { 0.0 };
    let held = output_good.and_then(|good| pop.property.get(&good));
    let consumed = held.map(|row| row.consumed).unwrap_or(0.0);
    let decay_losses = held.map(|row| row.lost).unwrap_or(0.0);
    let stock = held.map(|row| row.quantity).unwrap_or(0.0);
    let row = output_good.and_then(|good| market.and_then(|market| market.goods.get(&good)));
    let salability = row
        .map(|good| good.salability)
        .unwrap_or(factuals.config.market.salability_default);
    let sought = row.map(|good| good.sought).unwrap_or(0.0);
    let offered = row.map(|good| good.offered).unwrap_or(0.0);
    let traded = row.map(|good| good.volume).unwrap_or(0.0);
    // A currency is always taken, so what a line made of it counts as sold
    // and no pile of it is unsold stock.
    let makes_coin = output_good.is_some_and(|good| is_currency(market, factuals, good));
    let (sold, stock) = if makes_coin {
        (output, 0.0)
    } else {
        (held.map(|row| row.sold).unwrap_or(0.0), stock)
    };
    // No earlier price is stored, so a price move cannot change the tally yet.
    let price_change = 0.0;

    // Profit: the recipe earns more than it spends. A loss should not gain time.
    let profit_vote = if profit > 0.0 {
        1
    } else if profit < 0.0 {
        -1
    } else {
        0
    };
    // Salability: the market is taking the good. A missing record uses the config default.
    let salability_vote = if makes_coin {
        0
    } else if salability > PLAN_SALABILITY_YAY {
        1
    } else if salability < PLAN_SALABILITY_NAY {
        -1
    } else {
        0
    };
    let demand_vote = if makes_coin { 0 } else { offer_demand(sought, offered, traded) };
    // Under the share, luck nays. At the share the sales check stands.
    let missed = line.attempted > 0.0 && line.completed < line.attempted * PLAN_RUN_NEAR;
    let mut luck_vote = sell_luck(output, sold, stock);
    if missed {
        luck_vote = -1;
    }
    // Decay: use covered the inputs and the rot. Uncovered rot destroyed wealth.
    let decay = consumed - input_cost - decay_losses;
    let decay_vote = if decay > 0.0 {
        1
    } else if decay < 0.0 {
        -1
    } else {
        0
    };
    // Durability: surviving output is still worth more than the stock lost to price.
    let durability = price_change * stock + price * (output - decay_losses);
    let durability_vote = if durability > 0.0 {
        1
    } else if durability < 0.0 {
        -1
    } else {
        0
    };
    let living_vote = living_vote(pop);
    // A share at 0% adds one expand vote on a line in that share. Both add two.
    let (craft_idle, labor_idle) = pop.idle_shares(factuals, line, process);
    let line_idle = if process.is_labor() { labor_idle } else { craft_idle };
    let mut idle_vote = 0;
    if line_idle {
        idle_vote += 1;
        if craft_idle && labor_idle {
            idle_vote += 2;
        }
    }
    let tally = profit_vote + salability_vote + demand_vote + luck_vote + decay_vote
        + durability_vote + living_vote + idle_vote;
    // One vote is not a reason to move. Two in the same direction are.
    let mut direction = if tally > 1 {
        1
    } else if tally < -1 {
        -1
    } else {
        0
    };
    // Expansion has to beat subsistence per unit of time. A share at 0% keeps its expansion.
    let barred = direction > 0 && pay.unwrap_or(profit) <= bar && !line_idle;
    if barred {
        direction = 0;
    }
    // A short finish does not take a larger target. A contraction still does.
    if missed && direction > 0 {
        direction = 0;
    }
    PlanVotes {
        profit: profit_vote,
        salability: salability_vote,
        demand: demand_vote,
        luck: luck_vote,
        decay: decay_vote,
        durability: durability_vote,
        living: living_vote,
        idle: idle_vote,
        tally,
        direction,
        barred,
    }
}

/// # Dear Targets
///
/// Which goods of `desire` a pop should sell rather than keep.
///
/// `factuals` supplies `pop.swap_price_share` and which goods are for
/// sale. `market` supplies prices and yesterday's offers. A good's cost is
/// its price over its efficiency, the Duckats one unit of satisfaction is
/// worth. A target is dear when another target that is for sale, is not
/// time, and was offered on `market` yesterday costs at most
/// `swap_price_share` of it. Time is never dear. Returns one flag per
/// target, in stored order.
pub(crate) fn dear_targets(desire: &Desire, factuals: &Factuals, market: &Market) -> Vec<bool> {
    let share = factuals.config.pop.swap_price_share;
    let cost = |target: &crate::game::desire::DesireTarget| market.price(target.good) / target.efficiency;
    let cheapest = desire
        .target
        .iter()
        .filter(|target| {
            target.good != TIME
                && factuals.is_for_sale(target.good)
                && market.goods.get(&target.good).is_some_and(|row| row.offered > 0.0)
        })
        .map(cost)
        .fold(f64::INFINITY, f64::min);
    desire
        .target
        .iter()
        .map(|target| {
            target.good != TIME && cheapest.is_finite() && cheapest <= share * cost(target) + 1e-12
        })
        .collect()
}

/// # Judge Craft
///
/// Adds today to one job line's sales window and judges a full window.
///
/// `window` is the line's [`Pop::craft_window`]. `config` supplies the
/// `pop.craft_*` keys. `day` is the units the line made today, its
/// iterations finished times its first output's amount, the units of
/// that output the pop sold, and the units of it the pop still holds. `barred` is whether subsistence held back an
/// expansion. The steps and vote are the line's whole time steps and its
/// answer from [`plan_votes`]. `floor` is the fewest steps a cut leaves.
///
/// A day that made nothing and sold nothing is not added. Until the window
/// holds `craft_window_days` days, the steps and vote are returned as they
/// are. A full window is emptied and judged on its totals. A window that
/// made nothing but sold at least what the pop still holds has sold out
/// its pile: it counts as selling well. Any other window that made nothing
/// returns the steps and vote as they are. Sales under `craft_sold_share`
/// of what was made cut the steps. The share cut is the larger of
/// `craft_cut` and `craft_unsold_cut` times the share of what was made that
/// did not sell. The cut is at least one step, it stops at `floor` or the
/// steps the line had, whichever is lower, and the vote becomes a hold. Sales of at least `craft_recover_share` of
/// what was made turn a hold or a cut into a step up, unless `barred`.
/// Returns the steps, the vote, and the [`CraftVerdict`].
pub(crate) fn judge_craft(
    window: &mut Vec<(f64, f64)>,
    config: &PopConfig,
    day: (f64, f64, f64),
    barred: bool,
    (steps, direction): (i32, i32),
    floor: i32,
) -> (i32, i32, CraftVerdict) {
    let (made, sold, held) = day;
    if made <= 0.0 && sold <= 0.0 {
        return (steps, direction, CraftVerdict::Open);
    }
    window.push((made, sold));
    if window.len() < config.craft_window_days as usize {
        return (steps, direction, CraftVerdict::Open);
    }
    let made: f64 = window.iter().map(|day| day.0).sum();
    let sold: f64 = window.iter().map(|day| day.1).sum();
    window.clear();
    if made <= 0.0 {
        if sold > 0.0 && sold + 1e-9 >= held {
            let direction = if barred { direction } else { direction.max(1) };
            return (steps, direction, CraftVerdict::Sold);
        }
        return (steps, direction, CraftVerdict::Open);
    }
    if sold + 1e-9 < config.craft_sold_share * made {
        // Trim toward sales instead of halving. A weak window closes a
        // quarter of the gap to what sold, at least one step, and never
        // more than a quarter of the line. The old 50% cut was the down
        // leg of the saw.
        let sold_steps = if made > 1e-9 {
            ((sold / made) * steps as f64).floor() as i32
        } else {
            0
        };
        let gap = (steps - sold_steps).max(0);
        let trim = ((gap as f64 * crate::game::config::PLAN_GAP_STEP).ceil() as i32)
            .clamp(1, ((steps as f64 * crate::game::config::PLAN_GAP_STEP).ceil() as i32).max(1));
        return ((steps - trim).max(floor.min(steps)), 0, CraftVerdict::Cut);
    }
    if sold + 1e-9 >= config.craft_recover_share * made {
        let direction = if barred { direction } else { direction.max(1) };
        return (steps, direction, CraftVerdict::Sold);
    }
    (steps, direction, CraftVerdict::Open)
}

/// What [`judge_craft`] decided about a job line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CraftVerdict {
    /// No full window, or one that neither cut nor sold well.
    Open,
    /// A window that sold too little cut the line.
    Cut,
    /// A window sold at least `pop.craft_recover_share` of what it made.
    Sold,
}

/// # Offer Demand
///
/// Whether the book is short or glutted.
///
/// `sought` and `offered` are the good's posted bid and offer. `traded`
/// is the units exchanged. An offer above [`PLAN_OFFER_DWARF`] times
/// `traded` votes to contract, and so does a posted offer with no
/// exchange. Otherwise a bid above `traded` votes to expand, and a bid
/// the volume covered votes to contract. No offer and no bids stay quiet.
/// Returns +1, -1, or 0.
fn offer_demand(sought: f64, offered: f64, traded: f64) -> i32 {
    debug_assert!(sought.is_finite() && sought >= 0.0);
    debug_assert!(offered.is_finite() && offered >= 0.0);
    debug_assert!(traded.is_finite() && traded >= 0.0);
    // A posted pile many times the sale is a glut. An unfilled bid does not outvote it.
    if offered > 0.0 && offered > traded * PLAN_OFFER_DWARF {
        return -1;
    }
    if sought > traded {
        1
    } else if sought > 0.0 {
        -1
    } else {
        0
    }
}

/// # Sell Luck
///
/// This pop's sales against the run and the stock.
///
/// `output` is the units the line finished. `sold` is the units of that
/// good this pop sold. `stock` is what it still holds. No finished output
/// stays quiet. Sales of at least [`PLAN_SELL_YAY`] of the run vote to
/// expand when `stock` is at most [`PLAN_STOCK_COVER`] times those sales.
/// Sales under [`PLAN_SELL_NAY`] of the run vote to contract. A stock past
/// that cover votes to contract. No sales vote to contract when the stock
/// is larger than the run, and stay quiet when it is not. Returns +1, -1,
/// or 0.
fn sell_luck(output: f64, sold: f64, stock: f64) -> i32 {
    debug_assert!(output.is_finite() && output >= 0.0);
    debug_assert!(sold.is_finite() && sold >= 0.0);
    debug_assert!(stock.is_finite() && stock >= 0.0);
    if output <= 0.0 {
        return 0;
    }
    if sold <= 0.0 {
        // One unsold run is not a warehouse. A pile older than that run is.
        return if stock > output { -1 } else { 0 };
    }
    let rate = sold / output;
    let heavy = stock > sold * PLAN_STOCK_COVER;
    if heavy || rate < PLAN_SELL_NAY {
        -1
    } else if rate >= PLAN_SELL_YAY {
        1
    } else {
        0
    }
}

/// # Living Trend
///
/// Today against the mean of the earlier samples.
///
/// `samples` are the recent readings, oldest first, with today last.
/// Fewer than two readings stays quiet. The mean is the readings before
/// today. Today a full [`PLAN_SOL_VOTE`] point or more above that mean
/// votes to expand, once. Each full point below that mean votes to
/// contract, and the vote stops at [`PLAN_SOL_NAY_CAP`]. A smaller gap
/// stays quiet. Returns that vote.
fn living_trend(samples: &VecDeque<f64>) -> i32 {
    if samples.len() < 2 {
        return 0;
    }
    let today = samples[samples.len() - 1];
    let earlier = samples.len() - 1;
    let mean = samples.iter().take(earlier).sum::<f64>() / earlier as f64;
    let gap = today - mean;
    if !today.is_finite() || !mean.is_finite() || !gap.is_finite() {
        return 0;
    }
    if gap >= PLAN_SOL_VOTE {
        1
    } else if gap <= -PLAN_SOL_VOTE {
        let points = (gap / PLAN_SOL_VOTE).trunc() as i32;
        points.max(-PLAN_SOL_NAY_CAP)
    } else {
        0
    }
}

/// # Living Vote
///
/// The trend, and one contract vote for each day basic needs are unmet.
///
/// `pop` supplies the recent readings, [`Pop::basic_living_potential`],
/// and [`Pop::days_below_basic`]. The trend is [`living_trend`]. Today at
/// that potential or above, or a reading that is not finite, returns the
/// trend. A finite reading below the potential drops an expand vote and
/// subtracts one vote for each day in that count. Returns that vote.
fn living_vote(pop: &Pop) -> i32 {
    let trend = living_trend(&pop.sol_samples);
    let today = pop.recorded_living().unwrap_or(f64::NAN);
    let basic = pop.basic_living_potential();
    if !today.is_finite() || !basic.is_finite() || today >= basic {
        return trend;
    }
    trend.min(0).saturating_sub(pop.days_below_basic)
}

