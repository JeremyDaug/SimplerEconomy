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
            auction_records: std::collections::HashMap::new(),
            foundings: Vec::new(),
            tech: crate::game::techtree::TechState::default(),
            tech_spread: std::collections::BTreeMap::new(),
            tech_unlocks: Vec::new(),
            desire_techs: std::collections::BTreeSet::new(),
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
        let mut paid = HashMap::new();
        for pop in pops.iter_mut() {
            pop.records.owner_pay = 0.0;
        }
        // No firm's buffer holds more than its share of the coin on the
        // market, so the buffers together never ask for more coin than exists.
        let live = firms.iter().filter(|firm| !firm.is_dead()).count().max(1);
        let reserve_cap = factuals.config.firm.reserve_coin_share * coin_total(pops, firms, &tender) / live as f64;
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
            let cap = firms[firm_at].wage_cap(&factuals.config.firm);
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
                // Dividend follows shares, not the ownership fraction.
                let share_holders = crate::game::share::share_holders(firm_id, pops);
                let outstanding: f64 = share_holders.iter().map(|(_, n)| n).sum();
                let share_frac = if outstanding > 0.0 {
                    share_holders.iter().find(|(id, _)| *id == pop).map(|(_, n)| n / outstanding).unwrap_or(fraction)
                } else {
                    fraction
                };
                let dividend = pay_tender(
                    &mut firms[firm_at],
                    &mut pops[pop_at],
                    &tender,
                    crate::game::share::round_coin(share_frac * profit * profit_share),
                    &mut paid,
                );
                firms[firm_at].budget.dividend += dividend;
                pops[pop_at].records.owner_pay += dividend;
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
            let realized = firms[firm_at].day_cost().unwrap_or(0.0);
            let reserve = buffer_reserve(buffer_days * buffer_cost + capital, reserve_cap, floor_days * realized);
            firms[firm_at].reserve_target = reserve + held;
            // Coin an owner paid in for new lines stays for them, and so does
            // coin the firm set aside for its goal, see
            // [`crate::game::firm::Firm::fund_goal`].
            let kept = firms[firm_at].line_fund + firms[firm_at].plan.fund;
            let margin = firms[firm_at].average_margin();
            let keep = held + reserve + kept;
            let ratio = if keep > 1e-9 {
                purse / keep
            } else if purse > 1e-9 {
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
            let excess = excess_payout(purse, keep, margin, profit_multiple, share, smooth);
            for &(pop, fraction) in holders.iter().filter(|_| excess > 0.0) {
                let Some(pop_at) = pops.iter().position(|pop_row| pop_row.id == pop) else {
                    continue;
                };
                let share_holders = crate::game::share::share_holders(firm_id, pops);
                let outstanding: f64 = share_holders.iter().map(|(_, n)| n).sum();
                let share_frac = if outstanding > 0.0 {
                    share_holders.iter().find(|(id, _)| *id == pop).map(|(_, n)| n / outstanding).unwrap_or(fraction)
                } else {
                    fraction
                };
                let dividend = pay_tender(
                    &mut firms[firm_at],
                    &mut pops[pop_at],
                    &tender,
                    crate::game::share::round_coin(share_frac * excess),
                    &mut paid,
                );
                firms[firm_at].budget.dividend += dividend;
                pops[pop_at].records.owner_pay += dividend;
            }
            let smooth_days = factuals.config.firm.dividend_smooth_days as usize;
            firms[firm_at].record_dividend(smooth_days);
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
        // An auctioned good never reaches the open market, and neither does an
        // untradeable good, such as a skill: its holders keep it, and it has no
        // offer, row or hard share in the book.
        offers.retain(|offer| !factuals.is_auctioned(offer.good) && !factuals.is_untradeable(offer.good));
        // Only whole buy steps exist to the market: a fraction stays with its
        // holder.
        let raw_offered = posted_offers(&offers);
        self.whole_offers(factuals, &mut offers);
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
        let mut firm_order: Vec<usize> = (0..firms.len()).collect();
        firm_order.shuffle(rng);
        // One index of the offers for every shop of the day, so each meeting
        // reads only its good's offers.
        let mut offer_index = crate::game::pop::OfferIndex::default();
        for index in firm_order {
            let (before, rest) = firms.split_at_mut(index);
            let (firm, after) = rest.split_first_mut().expect("firm index is in range");
            book.absorb(firm.market_day_with(self, factuals, &mut offers, &mut offer_index, pops, before, after, rng));
        }
        // Pops shop the offers. A buy takes another actor's goods.
        book.absorb(crate::game::pop::buy_from_offers_with(pops, firms, self, factuals, &mut offers, &mut offer_index, rng));
        // Each buyer and seller moves its differential on how the day went.
        self.settle_deals(factuals, pops, firms, &posted, &offers, &book.deal);
        // Auctioned goods clear once at the end of the day.
        crate::game::market_day::run_day_phase(self, factuals, pops, firms, rng);
        // Keep auction volume across consolidate, which resets the row.
        // Only auctioned goods. A regular good still holds yesterday's
        // volume here, and saving that would overwrite today's trades.
        let auction_volume: std::collections::HashMap<usize, f64> = self.goods.iter()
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
        let mut producers: HashMap<Actor, Option<Producer>> = HashMap::new();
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
        let mut short_durable: HashMap<(Actor, usize), (f64, f64)> = HashMap::new();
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
        self.deal_stats = DealStats {
            tries: day.tries.clone(),
            misses: day.misses.clone(),
            priced_out: day.priced_out_takes,
            stand_in_goods: 0,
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
    /// at least 0. Each good's smoothed sought, [`MarketGood::sought_avg`],
    /// moves the same way toward what was sought, and its want gap,
    /// [`MarketGood::want_gap`], toward what was wanted less what traded.
    /// `pressure` is `market.pressure_decay` and
    /// `market.chronic_pressure_per_firm`: a short day adds the share of what
    /// was sought that was not offered to [`MarketGood::shortage_pressure`],
    /// any other day multiplies it by the decay, and each chronically short
    /// firm adds its share either way.
    fn consolidate(
        &mut self, offered: &HashMap<usize, f64>, pop_offered: &HashMap<usize, f64>,
        firm_offered: &HashMap<usize, f64>, book: &ShopBook, window: f64, pressure: (f64, f64),
    ) {
        let (decay, chronic_per_firm) = pressure;
        for row in self.goods.values_mut() {
            row.offered = 0.0;
            row.pop_offered = 0.0;
            row.firm_offered = 0.0;
            row.sought = 0.0;
            row.pop_sought = 0.0;
            row.firm_sought = 0.0;
            row.wanted = 0.0;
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
        for (&good, &amount) in &book.wanted {
            if amount > 0.0 {
                self.goods.entry(good).or_default().wanted = amount;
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
            row.shortage_pressure = if row.sought > row.offered + 1e-9 {
                row.shortage_pressure + (row.sought - row.offered) / row.sought
            } else {
                row.shortage_pressure * decay.clamp(0.0, 1.0)
            } + chronic_per_firm.max(0.0) * row.chronic_firms as f64;
            row.sought_avg += (row.sought - row.sought_avg) / window.max(1.0);
            let wanted_gap = (row.wanted.max(row.sought) - row.volume).max(0.0);
            row.want_gap += (wanted_gap - row.want_gap) / window.max(1.0);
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
            let Some(firm) = firms.get(&id) else { continue; };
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
    /// the highest ask standing, or the market price when none stands, and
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
        let (pull_rate, _pull_cap) = (factuals.config.deal.pull_rate, factuals.config.deal.pull_cap);
        let _damp = factuals.config.market.no_trade_damp;
        let core_weight = factuals.config.market.core_weight;
        let mut moves: Vec<(usize, f64, f64, bool)> = Vec::new();
        let mut damped: Vec<usize> = Vec::new();
        // The highest ask standing for each good this morning. A price that
        // moves to an unmet ask goes to the highest, so the cheapest seller
        // alone does not drag it down.
        let mut highest_ask: HashMap<usize, f64> = HashMap::new();
        for (&(_, good), &ask) in &self.deal_asks {
            let row = highest_ask.entry(good).or_insert(ask);
            *row = row.max(ask);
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
                // Independent pricing. The market price is the average of
                // the prices that cleared today, or the book midpoint when
                // nothing cleared. The core step is set aside; the book
                // leads.
                let traded = (row.volume > 0.0 && row.deal.traded_value > 0.0)
                    .then(|| row.deal.traded_value / row.volume);
                let bid = row.deal.stand_in_bid.filter(|b| *b > 0.0);
                let ask = highest_ask.get(&good).copied();
                let next = if let Some(avg) = traded {
                    avg
                } else {
                    match (bid, ask) {
                        (Some(bid), Some(ask)) => (bid + ask) / 2.0,
                        (Some(bid), None) => bid,
                        (None, Some(ask)) => ask,
                        // Offered and unsought with no book: fall, so a
                        // price above every buyer does not hold forever.
                        (None, None) if row.offered > 0.0 && row.sought <= 0.0 => {
                            // No bid at all: fall by the deal step max so a
                            // price above every buyer reaches them in weeks,
                            // not a year.
                            morning * (1.0 - factuals.config.deal.step_max.max(fall))
                        }
                        (None, None) => morning,
                    }
                };
                let core = 0.0;
                let eff_term = 0.0;
                moves.push((good, core, eff_term, traded.is_none() && bid.is_some()));
                if deal_on && row.deal.buyable && row.volume <= 0.0 && next != morning {
                    damped.push(good);
                }
                Some(next)
            };
            if let Some(amv) = next {
                let morning = if opening { amv } else { self.price(good) };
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
    /// of `good` one iteration makes. A subsistence process gives its time
    /// in household-days, so its time counts at [`Process::time_scale`].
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
                let price = self.price(input.good);
                // Capital is not consumed. Charge its use wear, its decay
                // rate when it has no wear, floored at 0.01, so even free
                // capital repays over 100 days.
                let charge = if matches!(input.input_type, InputType::Capital) {
                    let wear = factuals.get_good(input.good).map_or(0.0, |good| good.working_decay());
                    price * deal::wear_rate(wear, 0.01)
                } else if input.good == TIME {
                    // A subsistence process counts time in household-days.
                    price * process.time_scale(factuals)
                } else {
                    price
                };
                cost += input.amount * charge;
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

    /// # Demand Gap
    ///
    /// Units a day of `good` buyers want and do not get: the gap founders,
    /// firms and pops weigh a new line by.
    ///
    /// The larger of the smoothed unmet demand, what was sought past what was
    /// offered today, the units priced-out buyers still wanted today, see
    /// [`DealGood::priced_out`], and the units the live firms sought and did
    /// not get, [`MarketGood::firm_gap`]. These measure the same missing
    /// units from different sides, so the largest stands for them. On top
    /// comes `want_weight`, `firm.select_want_weight`, of the want buyers
    /// could not pay for past the unmet demand, [`MarketGood::want_gap`], so a
    /// bid a purse caps still hints at demand. A good with no row has no
    /// gap. Returns that, at least 0.
    pub fn demand_gap(&self, good: usize, want_weight: f64) -> f64 {
        let Some(row) = self.goods.get(&good) else {
            return 0.0;
        };
        let seen = row.unmet.max(row.sought - row.offered).max(row.deal.priced_out).max(row.firm_gap).max(0.0);
        let hinted = want_weight.max(0.0) * (row.want_gap - row.unmet).max(0.0);
        seen + hinted
    }

    /// # Expected Price
    ///
    /// The price a new seller of `good` can expect.
    ///
    /// The market price, or the mean bid of today's priced-out buyers,
    /// [`DealGood::would_pay`], when some were priced out and it is higher.
    /// Returns that.
    pub fn expected_price(&self, good: usize) -> f64 {
        let price = self.price(good);
        match self.goods.get(&good) {
            Some(row) if row.deal.priced_out > 0.0 => row.deal.would_pay.map_or(price, |bid| price.max(bid)),
            _ => price,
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

/// What deal settling reads of a producer beside its book.
struct Producer {
    /// The processes of its lines.
    processes: Vec<usize>,
    /// Inputs it is chronically short of, see [`Firm::chronic`]. A pop has
    /// none.
    chronic: HashSet<usize>,
    /// Its aggression, from -1 to 1, which leans its margin.
    aggression: f64,
    /// Whether it could not fund a run today and sells its stock off with
    /// whole cuts.
    fire_sale: bool,
    /// The internal price of one unit of time for each of its processes, see
    /// [`Pop::time_price`], priced without that process's own line. A firm
    /// holds no time and has none, so its time costs nothing.
    time_price: HashMap<usize, f64>,
    /// Units a pop's labor process makes per unit of time, see
    /// [`Pop::labor_yield`], by process. [`break_even`] spreads a labor
    /// run's cost over this many units a unit of time, not the recipe's
    /// static output. A firm and a pop's other lines have none.
    labor_yield: HashMap<usize, f64>,
    /// How much harder it raises a short input bid from coin over its
    /// reserve, see [`deal::reserve_boost`]. 1 is no boost, and a pop has
    /// none.
    reserve_boost: f64,
}

impl Producer {
    /// # Time Price For
    ///
    /// The internal price of one unit of time on process `process`. Returns
    /// it from [`Self::time_price`], or 0 for a process it has none for.
    fn time_price_for(&self, process: usize) -> f64 {
        self.time_price.get(&process).copied().unwrap_or(0.0)
    }
}

/// # Producer Of
///
/// What deal settling reads of `actor` beside its book.
///
/// A pop gives the processes of its job's lines, its aggression and, for
/// each line, the internal price of its time without that line, see
/// [`Pop::time_price`] on `market` with `factuals`. A firm gives its lines'
/// processes, the inputs it is chronically short of, see [`Firm::chronic`],
/// its aggression, and whether it is starving, see [`Firm::starve_days`], no
/// time price, and its
/// [`deal::reserve_boost`] from its coin, [`crate::game::pop::firm_purse`],
/// over [`Firm::reserve_target`]. `pop_at` and
/// `firm_at` find the actor in `pops` and `firms`. Returns that, or `None`
/// for an actor in neither.
fn producer_of(
    pops: &[Pop], firms: &[Firm], pop_at: &HashMap<usize, usize>, firm_at: &HashMap<usize, usize>, actor: Actor,
    market: &Market, factuals: &Factuals,
) -> Option<Producer> {
    match actor {
        Actor::Pop(id) => pop_at.get(&id).map(|&at| {
            let pop = &pops[at];
            Producer {
                processes: pop.job.lines.iter().map(|line| line.process).collect(),
                chronic: HashSet::new(),
                aggression: pop.personality.aggression,
                fire_sale: false,
                time_price: pop
                    .job
                    .lines
                    .iter()
                    .enumerate()
                    .rev()
                    .map(|(at, line)| (line.process, pop.ask_time_price(at, factuals, Some(market))))
                    .collect(),
                labor_yield: pop
                    .job
                    .lines
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, line)| factuals.get_process(line.process).is_some_and(|process| process.is_labor()))
                    .map(|(at, line)| (line.process, pop.labor_yield(at)))
                    .collect(),
                reserve_boost: 1.0,
            }
        }),
        Actor::Firm(id) => firm_at.get(&id).map(|&at| {
            let firm = &firms[at];
            Producer {
                processes: firm.production_line.iter().map(|line| line.process).collect(),
                chronic: firm.chronic_inputs(),
                aggression: firm.personality.aggression,
                fire_sale: firm.starve_days > 0,
                time_price: HashMap::new(),
                labor_yield: HashMap::new(),
                reserve_boost: deal::reserve_boost(
                    crate::game::pop::firm_purse(firm, market, factuals),
                    firm.reserve_target,
                    factuals.config.deal.reserve_bid_rate,
                    factuals.config.deal.reserve_bid_max,
                ),
            }
        }),
        _ => None,
    }
}

/// # Deal Book
///
/// The deal book of `actor`, found in `pops` or `firms` through `pop_at`
/// and `firm_at`. Returns it, or `None` for an actor in neither.
fn deal_book<'a>(
    pops: &'a mut [Pop], firms: &'a mut [Firm], pop_at: &HashMap<usize, usize>, firm_at: &HashMap<usize, usize>,
    actor: Actor,
) -> Option<&'a mut deal::DealBook> {
    match actor {
        Actor::Pop(id) => pop_at.get(&id).map(|&at| &mut pops[at].deal),
        Actor::Firm(id) => firm_at.get(&id).map(|&at| &mut firms[at].deal),
        _ => None,
    }
}

/// # Run Cost
///
/// What one run of `process` costs a producer at its own realized prices,
/// before wages.
///
/// Each required input used up, destroyed or consumed, costs its amount at
/// the recent price `book` paid for it, [`deal::DealBook::paid_price`], or
/// the `market` price for a good it has not bought. Capital costs its
/// amount at that price times its wear a run, see [`deal::wear_rate`], at
/// least `deal.min_wear`. Required time costs its amount at `time_price`,
/// the producer's internal price of time, see [`Producer::time_price_for`],
/// which is 0 for a firm. Factors, optional inputs and the slot that takes
/// `skip` are left out. A bucket slot costs its current good, see
/// [`crate::game::process::ProcessInput::good`]. `factuals` supplies the
/// goods. Returns that cost.
fn run_cost(
    process: &Process, skip: Option<usize>, book: &deal::DealBook, market: &Market, factuals: &Factuals, time_price: f64,
) -> f64 {
    let min_wear = factuals.config.deal.min_wear;
    process
        .inputs
        .iter()
        .filter(|input| !input.is_optional() && !skip.is_some_and(|good| input.holds_good(good)))
        .map(|input| {
            if input.good == TIME {
                return input.amount * time_price.max(0.0);
            }
            let price = book.paid_price.get(&input.good).copied().unwrap_or_else(|| market.price(input.good));
            match input.input_type {
                InputType::Destroyed | InputType::Consumed => input.amount * price,
                InputType::Capital => {
                    let decay = factuals.get_good(input.good).map_or(0.0, |spec| spec.working_decay());
                    input.amount * price * deal::wear_rate(decay, min_wear)
                }
                InputType::Factor => 0.0,
            }
        })
        .sum()
}

/// # Break Even
///
/// What one unit of `good` costs `producer` to make by its own recipes, at
/// its own realized prices.
///
/// For each of its processes that puts out `good`, the cost is
/// [`run_cost`] over the units of `good` a run makes, with the time the run
/// takes at the producer's time price for that process. The owner wage is
/// left out: it is paid out of margin, capped by it, see
/// [`Firm::wage_cap`], so counting it as a cost too would charge it twice.
/// `book` holds its recent
/// paid prices and `market` prices the goods it has not bought. A pop's
/// labor line that spends only time costs that time, so its break-even is
/// the time a unit takes times the pop's time price. A pop's labor process
/// spreads that cost over the units its line makes per unit of time, see
/// [`Producer::labor_yield`] and [`Pop::labor_yield`], times the run's
/// time, not over the recipe's static output: the price is per unit of
/// time, so dividing by a static 0.75 charged an unskilled unit a third
/// over its time and a skilled one several times over. The pop's time
/// price for the line is [`Pop::ask_time_price`]. Returns the lowest such
/// cost, or `None` when no line makes the good or the cost is not above 0,
/// as for a labor line of a pop whose time has no other use.
fn break_even(producer: &Producer, good: usize, book: &deal::DealBook, market: &Market, factuals: &Factuals) -> Option<f64> {
    let mut best: Option<f64> = None;
    for &id in &producer.processes {
        let Some(process) = factuals.get_process(id) else {
            continue;
        };
        let made: f64 = process.outputs.iter().filter(|row| row.good == good).map(|row| row.amount).sum();
        if made <= 0.0 {
            continue;
        }
        let first = process.outputs.first().is_some_and(|row| row.good == good);
        let made = match producer.labor_yield.get(&id) {
            Some(&rate) if first && process.is_labor() && process.required_time() > 0.0 => rate * process.required_time(),
            _ => made,
        };
        let time_price = producer.time_price_for(id);
        let unit = run_cost(process, None, book, market, factuals, time_price) / made;
        best = Some(best.map_or(unit, |low: f64| low.min(unit)));
    }
    best.filter(|cost| cost.is_finite() && *cost > 1e-12)
}

/// # Durable Input
///
/// Whether `good` is a capital or factor input, required or optional, of
/// any of `producer`'s processes, any member of a bucket slot included. `factuals` supplies the processes.
/// Returns that.
fn durable_input(producer: &Producer, good: usize, factuals: &Factuals) -> bool {
    producer.processes.iter().filter_map(|&id| factuals.get_process(id)).any(|process| {
        process.inputs.iter().any(|input| {
            input.holds_good(good) && matches!(input.input_type, InputType::Capital | InputType::Factor)
        })
    })
}

/// # Input Ceiling
///
/// The most `producer`'s output leaves to pay for one unit of input `good`:
/// the soft ceiling on its bid.
///
/// For each of its processes that needs `good` as a required input, any
/// member of a bucket slot included, priced at its own wear, a run's
/// revenue is each output's amount at the recent price `book` sold it at,
/// [`deal::DealBook::sale_price`], or the `market` price for one it has not
/// sold. Off that come the other inputs, [`run_cost`] without `good` and
/// with the run's time at the producer's time price. The owner wage is paid
/// out of margin and is not taken off here. What is left is split over
/// the input's amount, or for capital over its amount times its wear a run,
/// see [`deal::wear_rate`]. An optional capital input is worth what its
/// effects add to a run instead, the margin with it over the margin without
/// it at market prices, with the slot's effects scaled by the efficiency of
/// `good`, see [`crate::game::pop::optional_gain`], split the
/// same way over its wear. So a capital input's ceiling is the margin it
/// enables over its working life, the runs one unit lasts. Time and factors
/// have no ceiling. `factuals`
/// supplies the processes and goods. Returns the highest such ceiling, which
/// can be 0 or less, or `None` when no line needs the good.
fn input_ceiling(producer: &Producer, good: usize, book: &deal::DealBook, market: &Market, factuals: &Factuals) -> Option<f64> {
    let mut best: Option<f64> = None;
    for &id in &producer.processes {
        let Some(process) = factuals.get_process(id) else {
            continue;
        };
        let Some(input) = process.inputs.iter().find(|input| {
            input.holds_good(good)
                && good != TIME
                && (!input.is_optional() || matches!(input.input_type, InputType::Capital))
                && input.amount > 0.0
                && !matches!(input.input_type, InputType::Factor)
        }) else {
            continue;
        };
        if input.is_optional() {
            let decay = factuals.get_good(good).map_or(0.0, |spec| spec.working_decay());
            let units = input.amount * deal::wear_rate(decay, factuals.config.deal.min_wear);
            let ceiling = crate::game::pop::optional_gain(process, input, good, Some(market)) / units;
            best = Some(best.map_or(ceiling, |high: f64| high.max(ceiling)));
            continue;
        }
        let revenue: f64 = process
            .outputs
            .iter()
            .map(|row| row.amount * book.sale_price.get(&row.good).copied().unwrap_or_else(|| market.price(row.good)))
            .sum();
        let time_price = producer.time_price_for(id);
        let left = revenue - run_cost(process, Some(good), book, market, factuals, time_price);
        let units = match input.input_type {
            InputType::Capital => {
                let decay = factuals.get_good(good).map_or(0.0, |spec| spec.working_decay());
                input.amount * deal::wear_rate(decay, factuals.config.deal.min_wear)
            }
            _ => input.amount,
        };
        let ceiling = left / units;
        best = Some(best.map_or(ceiling, |high: f64| high.max(ceiling)));
    }
    best
}

/// # Tender Value
///
/// The value of the tender `firm` holds.
///
/// `tender` is each currency and its price, from
/// [`Market::payment_tender`]. Each currency's quantity on the firm, 0 when
/// it holds none, times its price. Returns the sum.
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
pub(crate) fn firm_profit(firm: &Firm) -> f64 {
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

/// # Coin Total
///
/// The value of all the tender `pops` and `firms` hold.
///
/// `tender` is each currency and its price, from
/// [`Market::payment_tender`]. Dead firms count, since their coin is still
/// on the market until they are wound up. Returns that sum.
fn coin_total(pops: &[Pop], firms: &[Firm], tender: &[(usize, f64)]) -> f64 {
    let in_pops: f64 = pops
        .iter()
        .map(|pop| {
            tender
                .iter()
                .map(|(good, price)| pop.property.get(good).map_or(0.0, |row| row.quantity) * price)
                .sum::<f64>()
        })
        .sum();
    let in_firms: f64 = firms.iter().map(|firm| tender_value(firm, tender)).sum();
    in_pops + in_firms
}

/// # Planned Runs
///
/// Each of `firm`'s lines with the runs a day of its plan asks for.
///
/// A line's runs are its target, or what it attempted when it has none,
/// and the first line runs at least `floor`. `factuals` supplies the
/// processes, and a line whose process is missing is left out. Returns
/// each line's process and runs.
fn planned_runs<'a>(firm: &Firm, factuals: &'a Factuals, floor: f64) -> Vec<(&'a Process, f64)> {
    firm.production_line
        .iter()
        .enumerate()
        .filter_map(|(at, line)| {
            let process = factuals.get_process(line.process)?;
            let mut runs = line.target.unwrap_or(line.attempted).max(0.0);
            if at == 0 {
                runs = runs.max(floor);
            }
            Some((process, runs))
        })
        .collect()
}

/// # Own Price
///
/// What one unit of `good` costs `firm` by its own quotes.
///
/// The higher of its recent paid price,
/// [`deal::DealBook::paid_price`], and its standing bid,
/// [`deal::DealBook::bid_abs`], so a firm raising its bid to find a good it
/// is short of holds coin for that bid. A good it has neither for takes the
/// `market` price. Returns that price.
fn own_price(firm: &Firm, market: &Market, good: usize) -> f64 {
    let book = &firm.deal;
    match (book.paid_price.get(&good), book.bid_abs.get(&good)) {
        (None, None) => market.price(good),
        (paid, bid) => paid.copied().unwrap_or(0.0).max(bid.copied().unwrap_or(0.0)),
    }
}

/// # Reserve Day Cost
///
/// What a day of `firm`'s planned runs costs it at its own prices.
///
/// The runs are [`planned_runs`] with `floor`. Each required input a run
/// destroys or consumes costs its amount at [`own_price`], and capital its
/// amount at that price times its wear a run, see [`deal::wear_rate`], at
/// least `deal.min_wear`. Time, factors and optional inputs cost nothing,
/// as in [`run_cost`] for a firm. A price spike on a good the firm neither
/// buys nor bids for does not size it. The units its own lines make for
/// each other, see [`Firm::own_supply`], are not bought, so they come off
/// at the same prices. `factuals` supplies the processes and goods.
/// Returns that cost, at least 0.
fn reserve_day_cost(firm: &Firm, factuals: &Factuals, market: &Market, floor: f64) -> f64 {
    let min_wear = factuals.config.deal.min_wear;
    let mut cost = 0.0;
    for (process, runs) in planned_runs(firm, factuals, floor) {
        for input in &process.inputs {
            if input.is_optional() || input.good == TIME {
                continue;
            }
            let price = own_price(firm, market, input.good);
            cost += runs * match input.input_type {
                InputType::Destroyed | InputType::Consumed => input.amount * price,
                InputType::Capital => {
                    let decay = factuals.get_good(input.good).map_or(0.0, |spec| spec.working_decay());
                    input.amount * price * deal::wear_rate(decay, min_wear)
                }
                InputType::Factor => 0.0,
            };
        }
    }
    let own: f64 = firm.own_supply(factuals).iter().map(|(&good, &units)| units * own_price(firm, market, good)).sum();
    (cost - own).max(0.0)
}

/// # Capital Gap Cost
///
/// The coin `firm` needs to buy the capital its planned runs lack.
///
/// The runs are [`planned_runs`] with `floor`. Each required
/// [`InputType::Capital`] input needs its amount a run, summed over the
/// lines by good, and a required [`InputType::Factor`] needs its amount
/// once. What the firm holds comes off, and the units still missing are
/// priced at [`own_price`]. A good that is not for sale adds nothing.
/// Returns the sum.
fn capital_gap_cost(firm: &Firm, factuals: &Factuals, market: &Market, floor: f64) -> f64 {
    let mut need: HashMap<usize, f64> = HashMap::new();
    for (process, runs) in planned_runs(firm, factuals, floor) {
        if runs <= 0.0 {
            continue;
        }
        for input in &process.inputs {
            if input.is_optional() || input.good == TIME {
                continue;
            }
            match input.input_type {
                InputType::Capital => *need.entry(input.good).or_insert(0.0) += runs * input.amount,
                InputType::Factor => {
                    let row = need.entry(input.good).or_insert(0.0);
                    *row = row.max(input.amount);
                }
                _ => {}
            }
        }
    }
    need.into_iter()
        .filter(|(good, _)| factuals.is_for_sale(*good))
        .map(|(good, units)| {
            let gap = (units - firm.holding(good)).max(0.0);
            gap * own_price(firm, market, good)
        })
        .sum()
}

/// # Buffer Reserve
///
/// The coin a firm keeps back before it pays out its excess, without its
/// held starting capital.
///
/// `want` is the buffer the firm's costs ask for, its buffer days of
/// running cost plus the capital its runs lack. `cap` is its share of the
/// coin on the market, `firm.reserve_coin_share` of all coin over the live
/// firms, and `floor` is `firm.reserve_floor_days` of its realized running
/// cost. The want is held to the cap, the floor then lifts it back up to
/// what the firm actually spends, and the result is never below 0. Returns
/// that buffer.
pub(crate) fn buffer_reserve(want: f64, cap: f64, floor: f64) -> f64 {
    want.min(cap).max(floor).max(0.0)
}

/// # Excess Share
///
/// The share of its excess coin a firm pays out today by the share rule.
///
/// `ratio` is its purse over what it keeps, and `days_over` the days in a row
/// that ratio was over `firm.excess_over_ratio`, see
/// [`crate::game::firm::Firm::days_over`]. The share is
/// `firm.excess_share_base` plus `firm.excess_share_ratio` times the ratio
/// less 1, plus `firm.excess_share_day` for each day over up to
/// `firm.excess_share_days_max`, held from the base to
/// `firm.excess_share_max`. So a purse far over what it keeps, or one that
/// stays over, pays out faster. Returns that share.
pub(crate) fn excess_share(ratio: f64, days_over: u32, config: &crate::game::config::FirmConfig) -> f64 {
    let base = config.excess_share_base.clamp(0.0, 1.0);
    let top = config.excess_share_max.clamp(base, 1.0);
    let days = days_over.min(config.excess_share_days_max) as f64;
    let raw = base + config.excess_share_ratio.max(0.0) * (ratio - 1.0) + config.excess_share_day.max(0.0) * days;
    if raw.is_nan() {
        return base;
    }
    raw.clamp(base, top)
}

/// # Excess Payout
///
/// The excess dividend a firm pays its owners today.
///
/// `purse` is its tender, `kept` the coin it keeps back, its held starting
/// capital, buffer and kept funds. `margin` is its recent realized margin a
/// day, sales less inputs, rot and wear, see
/// [`crate::game::firm::Firm::average_margin`], and `None` when it keeps
/// none. `multiple` is `firm.excess_profit_multiple`, `share` the day's
/// excess share, see [`excess_share`], and `smooth` its average dividend a
/// day, see [`crate::game::firm::Firm::average_dividend`].
///
/// The excess is the purse over what is kept, at least 0. Today pays the
/// largest of `multiple` times the margin, a margin of 0 or less or none
/// paying nothing this way, `share` of the excess, and `smooth`, so a firm
/// that has been paying keeps paying on a slow day, and never more than the
/// excess. Returns that payout.
pub(crate) fn excess_payout(purse: f64, kept: f64, margin: Option<f64>, multiple: f64, share: f64, smooth: f64) -> f64 {
    let excess = (purse - kept).max(0.0);
    let profit_cap = multiple.max(0.0) * margin.unwrap_or(0.0).max(0.0);
    excess.min(profit_cap.max(share.clamp(0.0, 1.0) * excess).max(smooth.max(0.0)))
}

/// # Pressure Factor
///
/// The factor a good's shortage pressure puts on selection scores.
///
/// One plus `pressure` over `market.pressure_score_scale`, at most
/// `market.pressure_score_max` and at least 1. `config` is the market
/// config. Returns that factor.
pub(crate) fn pressure_factor(pressure: f64, config: &crate::game::config::MarketConfig) -> f64 {
    let scale = config.pressure_score_scale.max(1e-9);
    (1.0 + pressure.max(0.0) / scale).min(config.pressure_score_max.max(1.0)).max(1.0)
}

/// One candidate's terms for [`selection_scores`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct SelectTerms {
    /// Expected profit a day, revenue less spend.
    pub profit: f64,
    /// Spend a day: inputs, wear, labor at least at the pops' time price, and
    /// any wage.
    pub spend: f64,
    /// The output's salability, from 0 to 1.
    pub salability: f64,
    /// The output's gap in runs: its gap over one run's output.
    pub gap_runs: f64,
    /// The output's pressure factor, see [`pressure_factor`].
    pub pressure: f64,
}

/// # Selection Scores
///
/// Scores each of `terms` for a weighted draw: founding, a firm's new
/// line, an owner split and a pop's craft choice.
///
/// Only a candidate with a positive profit is scored; any other scores 0.
/// Its profit and its return on cost, profit over spend, are each taken over
/// the median of the scored candidates and held to `cap`, so no one outlier
/// takes the draw. The score is the square root of those two times one plus
/// salability, times one plus the gap in runs held to `gap_max`, times the
/// pressure factor. The draw weighs each score squared, see
/// [`selection_weight`]. Returns the scores in `terms`'s order.
pub(crate) fn selection_scores(terms: &[SelectTerms], cap: f64, gap_max: f64) -> Vec<f64> {
    let roc = |row: &SelectTerms| row.profit / row.spend.max(row.profit * 1e-3).max(1e-9);
    let positive: Vec<&SelectTerms> = terms.iter().filter(|row| row.profit.is_finite() && row.profit > 0.0).collect();
    if positive.is_empty() {
        return vec![0.0; terms.len()];
    }
    let median = |mut values: Vec<f64>| -> f64 {
        values.sort_by(|a, b| a.total_cmp(b));
        let mid = values.len() / 2;
        let middle = if values.len() % 2 == 0 { (values[mid - 1] + values[mid]) / 2.0 } else { values[mid] };
        middle.max(1e-12)
    };
    let mid_profit = median(positive.iter().map(|row| row.profit).collect());
    let mid_roc = median(positive.iter().map(|row| roc(row)).collect());
    let cap = cap.max(1.0);
    terms
        .iter()
        .map(|row| {
            if !(row.profit.is_finite() && row.profit > 0.0) {
                return 0.0;
            }
            let profit = (row.profit / mid_profit).min(cap);
            let ret = (roc(row) / mid_roc).min(cap);
            let gap = row.gap_runs.max(0.0).min(gap_max.max(0.0));
            (profit * ret).sqrt() * (1.0 + row.salability.clamp(0.0, 1.0)) * (1.0 + gap) * row.pressure.max(1.0)
        })
        .collect()
}

/// # Selection Weight
///
/// The draw weight of a selection score: its square, so the better
/// candidates take most draws while every positive one keeps a chance.
/// Returns that weight.
pub(crate) fn selection_weight(score: f64) -> f64 {
    if score.is_finite() && score > 0.0 { score * score } else { 0.0 }
}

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
pub(crate) fn opening_price(cost: Option<f64>, unit: f64, margin: f64) -> f64 {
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
/// 1, times [`Process::time_scale`] for a subsistence process. A stored value is that value over [`Market::time_price`]. Any other
/// input is [`opening_price`] of its own time cost. `visiting` holds the
/// goods already being costed, and one of those is worth 1, so a loop ends.
/// A method with no cost is left out. Returns that cost, or `None` when no
/// method charges for the good.
pub(crate) fn time_cost(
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
            let worth = if input.good == TIME {
                // A subsistence process counts time in household-days.
                process.time_scale(factuals)
            } else if visiting.contains(&input.good) {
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
/// Soft cap from the highest affordable unmet bid.
///
/// When `next` is above `bid` and nothing traded, the rise is limited to
/// `soft` of the morning price (default 1%). A fall or a price already under
/// the bid is left alone. Returns the limited value.
fn soft_bid_cap(morning: f64, next: f64, bid: f64, soft: f64) -> f64 {
    debug_assert!(morning.is_finite() && morning > 0.0);
    debug_assert!(next.is_finite());
    debug_assert!(bid.is_finite() && bid > 0.0);
    debug_assert!(soft.is_finite() && soft >= 0.0);
    if next <= morning || next <= bid {
        return next;
    }
    let limited = morning * (1.0 + soft);
    next.min(limited).max(bid)
}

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
pub(crate) fn stability(sought: f64, offered: f64, traded: f64, weight: f64) -> f64 {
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
pub(crate) fn on_tick(morning: f64, next: f64, tick: f64) -> f64 {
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
            raw_offered: 0.0,
            pop_offered: 0.0,
            firm_offered: 0.0,
            sought: 0.0,
            pop_sought: 0.0,
            firm_sought: 0.0,
            wanted: 0.0,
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
            sought_avg: 0.0,
            want_gap: 0.0,
            shortage_pressure: 0.0,
            chronic_firms: 0,
            firm_gap: 0.0,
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
#[path = "market_tests.rs"]
mod tests;
