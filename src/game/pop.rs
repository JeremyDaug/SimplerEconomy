#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};

use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::RngCore;
use rand::SeedableRng;

use crate::game::actor::Actor;

mod subsistence;
pub use subsistence::{good_value, subsistence_cost_price, subsistence_options, InputSource, SubsistenceCache, SubsistenceRun};
use crate::game::config::{
    BASIC_UNMET_SENTIMENT, BUY_OVERSHOOT, COMMON_SENTIMENT, CONTENTMENT_PULL, CURRENCY_STEP,
    LUXURY_SENTIMENT, PLAN_OFFER_DWARF, PLAN_SALABILITY_NAY, PLAN_SALABILITY_YAY, PLAN_SELL_NAY,
    PLAN_RUN_NEAR, PLAN_SELL_YAY, PLAN_SOL_NAY_CAP, PLAN_SOL_VOTE,
    PLAN_STOCK_COVER,
    BULK_HAUL_SHARE, PopConfig, SOL_AVERAGE_DAYS, SOL_CHANGE_SENTIMENT, TRANSACTION_COST,
    WEALTH_SENTIMENT,
};
use crate::game::effects::DesireEffect;
use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::good::{GoodTag, TIME};
use crate::game::market::{Market, MarketGood};
use crate::game::process::{
    fit_removal, fold_bucket_claims, split_units, InputEffect, InputType, Process, ProcessInput, ProcessResult,
};
use crate::game::util::whole_units_up;
use crate::game::scalingfactor::ScalingFactor;
use crate::game::sentiment::{Sentiment, SentimentKind, SentimentMod};
use crate::game::demographic_source::DemographicSource;
use crate::game::{
    desire::{Desire, DesireTargetType},
    household::Household,
    job::{Job, JobLine},
};

/// Satisfaction a level may fall short by and still count as met.
///
/// [`Pop::tier_is_met`] and [`Pop::is_level_met`] both use it, so the
/// morning reserve and the night's eating agree on when a tier is covered.
const LEVEL_TOLERANCE: f64 = 1e-9;

pub use crate::game::effects::PopEffect;
pub use crate::game::pop_property::{DemoRow, PopPRow, PopRecords};

/// A population slice: one household block, its goods, and its desires.
#[derive(Debug, Clone)]
pub struct Pop {
    pub id: usize,

    /// The amount of it's day it spends on subsistence.
    pub subsistence_rate: f64,
    /// The type of subsistence it uses. Modifies its benefits and can add requirements as well.
    pub subsistence_type: SubsistenceType,
    /// This pop's cottage work. Each pop keeps its own plan.
    pub job: Job,

    /// Time spent hauling yesterday.
    ///
    /// The market day replaces this and [`Self::transport_purchased`].
    /// [`Self::planning`] reads them and does not clear them.
    pub transport_spent: f64,
    /// Transport cover bought yesterday, in the same units as [`Self::transport_spent`].
    ///
    /// One unit of cover stands in for one unit of time spent.
    pub transport_purchased: f64,
    /// Why this pop stopped buying. [`buy_from_offers`] writes it.
    pub shop_stop: ShopStop,
    /// Time consumed yesterday. [`Self::record_keeping`] writes it.
    pub time_consumed: f64,
    /// Units consumed yesterday, by good. Written before the row clear.
    pub last_consumed: HashMap<usize, f64>,
    /// Units a process spent yesterday, by good.
    pub last_spent: HashMap<usize, f64>,
    /// Units subsistence made yesterday, by good.
    pub last_subsisted: HashMap<usize, f64>,
    /// Desire time the last plan kept.
    held_desire_time: f64,
    /// Haul time the last plan kept.
    held_transport_time: f64,

    /// Goods on hand.
    pub property: HashMap<usize, PopPRow>,
    /// The currency savings of the pop. Anything in here is removed from [`Self::property`].
    /// It should not be counted for trade or use, and should be returned to property 
    /// after market phase so it can still get used/decayed properly.
    savings: HashMap<usize, f64>,
    /// Abstract value of the stacks in [`Self::savings`].
    effective_savings: f64,

    /// Desires grouped by tier: 0 basic, 1 common, 2 luxury.
    pub desires: Vec<Vec<Desire>>,

    /// Species and culture for this slice.
    pub demographics: DemoRow,

    /// People the plans and desire amounts are scaled to.
    ///
    /// [`Self::growth_phase`] records the pre-growth population.
    /// [`Self::rescale`] reads it, then stores the current population.
    pub pre_growth_population: f64,

    /// Share of the market population ceiling, in people. `None` leaves this pop out.
    pub population_cap: Option<f64>,

    /// Same-day effects waiting for growth or decay.
    pub stored_effects: Vec<PopEffect>,

    /// Mood shares. [`Self::growth_phase`] scales births per woman from these.
    pub sentiment: Sentiment,
    /// Recent standards of living, oldest first.
    ///
    /// [`Self::update_sentiments`] appends today's reading and keeps
    /// [`SOL_AVERAGE_DAYS`] of them.
    sol_samples: VecDeque<f64>,

    /// Consecutive days the recorded living was under full basic needs.
    ///
    /// [`Self::record_sol`] adds one while today is under that line and
    /// clears the count when it is not.
    days_below_basic: i32,

    /// Satisfaction, and the households that arrived and left.
    pub records: PopRecords,

    /// Votes [`Self::planning`] used for each job line.
    ///
    /// Index matches [`Job::lines`]. A line with no process is quiet.
    /// These are the votes from before the targets were written.
    pub line_votes: [PlanVotes; 2],

    /// Satisfaction the morning reserve held, by tier, then level, then desire.
    ///
    /// The level index is the level minus one. [`Self::store_desire_hold`]
    /// writes one level, and [`Self::desire_hold_at`] reads it.
    desire_hold: Vec<Vec<Vec<f64>>>,

    /// Satisfaction each good is set to cover, by tier, level, desire, then target.
    ///
    /// The morning reserve writes it with [`Self::store_cover`], and the
    /// shop adds what it claims and buys with [`Self::add_cover`]. Eating
    /// reads it through [`Self::cover_slot`], so a desire eats the goods
    /// that were set aside for it.
    desire_cover: Vec<Vec<Vec<Vec<f64>>>>,

    /// Recent offers and sales, by good.
    ///
    /// [`Self::scale_offers`] writes the day's offers and
    /// [`Self::review_offers`] reads the sales.
    pub offer_records: HashMap<usize, OfferRecord>,
    /// Units of each good this pop bid for today.
    ///
    /// Written as it shops and cleared with [`Self::clear_sold`], so a day
    /// with no bid reads as 0 instead of the desire size.
    pub day_sought: HashMap<usize, f64>,
    /// Units of each good this pop bought today.
    ///
    /// Written on a completed purchase and cleared with [`Self::clear_sold`].
    /// Property consumed is cleared in record keeping, so the table reads this.
    pub day_bought: HashMap<usize, f64>,

    /// Units each job line made, then units of that output sold, on each
    /// day of the open window, oldest first.
    ///
    /// Index matches [`Job::lines`]. [`Self::planning`] adds a day and
    /// empties the window once it judges it.
    pub craft_window: [Vec<(f64, f64)>; 2],
    /// Whether each job line is held down by a sales cut.
    ///
    /// Index matches [`Job::lines`]. [`Self::planning`] sets it on a cut and
    /// clears it once the line sells well or its output runs short on the
    /// market. A held line does not step up.
    pub craft_held: [bool; 2],
    /// Last non-zero step direction for each job line.
    ///
    /// Index matches [`Job::lines`]. +1 after a grow, -1 after a shrink or
    /// cut, 0 until the line has moved. A line will not reverse this on the
    /// next window: a grow is ignored after a cut, and a cut is softened
    /// after a grow. This breaks the climb-cut-climb loop.
    pub line_bias: [i8; 2],
    /// Share of what each job line made that sold, averaged over its recent
    /// days. `None` until the line has made something.
    ///
    /// Index matches [`Job::lines`]. [`Self::planning`] keeps it, and
    /// [`Self::line_per_time`] reads it.
    pub sell_through: [Option<f64>; 2],
    /// Units of its first output each job line sold per unit of time it
    /// worked, averaged over its recent days. `None` until the line has
    /// worked.
    ///
    /// Index matches [`Job::lines`]. [`Self::planning`] keeps it, and
    /// [`Self::line_per_time`] reads it for a labor line.
    pub sold_per_time: [Option<f64>; 2],
    /// Units of its first output each job line made per unit of time it
    /// worked, averaged over its recent days, with whatever optional inputs
    /// its runs drew. `None` until the line has worked.
    ///
    /// Index matches [`Job::lines`]. [`Self::planning`] keeps it, and
    /// [`Self::line_per_time`] reads it for a labor line.
    pub made_per_time: [Option<f64>; 2],
    /// Units of its first output each job line made in the last
    /// production, optional inputs' extra output included.
    ///
    /// Index matches [`Job::lines`]. [`Self::produce`] writes it.
    pub line_made: [f64; 2],
    /// Days before this pop may split off another labor pop.
    ///
    /// [`crate::playstate::PlayState::advance_turn`] sets it after a split
    /// and counts it down each day.
    pub labor_split_wait: u32,
    /// Days in a row this pop's craft line has finished no runs while it
    /// also runs a labor line.
    ///
    /// [`crate::playstate::PlayState::advance_turn`] counts it each day and
    /// reads it to tell when the craft is dying.
    pub craft_idle_days: u32,
    /// The craft line's revenue, then its input cost, on each of the last
    /// days it ran beside a labor line, oldest first.
    ///
    /// [`crate::playstate::PlayState::advance_turn`] adds a day, keeps at
    /// most `pop.craft_loss_days` of them, and reads them to tell when the
    /// craft is dying.
    pub craft_books: Vec<(f64, f64)>,
    /// Labor processes this pop keeps running at one household's worth of
    /// time at least, since it is the largest pop with a line for them.
    ///
    /// [`crate::playstate::PlayState`] sets it each day before planning, and
    /// [`Self::planning`] reads it, see [`household_floor_steps`].
    pub labor_keep: Vec<usize>,
    /// The labor processes this pop works for its own firms, with the count
    /// of its live firms that need each one. The firm's owner works for it
    /// first: [`Self::planning`] never cuts such a line under
    /// [`owner_floor_steps`], and [`Self::hold_back_leisure`] leaves its
    /// labor on offer.
    ///
    /// [`crate::playstate::PlayState`] sets it each day before planning.
    pub owner_labor: Vec<(usize, u32)>,
    // land_rented removed: subsistence now spends held land-use directly.
    /// Private stream notes for auctioned goods this pop holds.
    ///
    /// Keyed by the auctioned good. Updated after the day from sold +
    /// personal use of the derived good, capital cost 0.
    pub auction_notes: std::collections::HashMap<usize, crate::game::auction_note::AuctionNote>,
    /// Intent this pop recorded for the next auction. Planning writes it.
    pub auction_intent: Vec<crate::game::auction::AuctionIntent>,
    /// Time preference. 1.0 is neutral. Below 1 is impatient (shorter
    /// horizon), above 1 is patient. Defaults to the market config.
    pub time_preference: f64,
    /// Weights that bias this pop's goal selection.
    pub personality: crate::game::personality::Personality,
    /// The one goal this pop is working on.
    pub goal: crate::game::personality::PopGoal,
    /// Days spent on the current goal.
    pub goal_elapsed: u64,
    /// Days the goal is allowed.
    pub goal_span: u64,
    /// This pop's bid and ask differentials, see [`crate::game::deal`].
    pub deal: crate::game::deal::DealBook,
    /// Religion whose attraction is doubled on the next reconsider, if any.
    ///
    /// Set when this pop receives the church's poor gift. Cleared when the
    /// pop reconsiders, so the pull lasts one draw.
    pub charity_pull: Option<usize>,
}

/// One pop's recent offers and sales of one good.
#[derive(Debug, Clone, PartialEq)]
pub struct OfferRecord {
    /// Units offered, then units sold, on each day of the open window, oldest first.
    pub days: Vec<(f64, f64)>,
    /// Share of the unreserved units the pop offers. From
    /// `pop.offer_scale_min` to 1.
    pub scale: f64,
    /// Units offered on the last market day. 0 once reviewed.
    pub last_offered: f64,
}

impl Default for OfferRecord {
    /// # Default
    ///
    /// An empty window that offers everything unreserved.
    fn default() -> Self {
        Self {
            days: Vec::new(),
            scale: 1.0,
            last_offered: 0.0,
        }
    }
}

/// Units of one good an actor puts up for sale.
///
/// [`Pop::split_goods_sale_reserve`] and [`Firm::post_sale_offers`] return
/// these. `seller` is the actor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SellOffer {
    /// Actor selling the good.
    pub seller: Actor,
    /// Good id.
    pub good: usize,
    /// Units offered.
    pub amount: f64,
}

/// # Desire Fill
///
/// What a desire walk does with the goods it picks.
///
/// `Reserve` holds unreserved units back from sale.
/// `Take` removes units through [`Pop::take_for_desire`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesireFill {
    Reserve,
    Take,
}

/// # Subsistence Type
/// 
/// The subsistence type the pop has access to, changing it's outputs, requriments and rules.
/// 
/// This may be replaced by a more flexible system later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubsistenceType {
    // Default option, used for agrarian
    Basic,
    Nomadic,
    Tribal,
    Vagrant
}

impl SubsistenceType {
    /// # Name
    ///
    /// The short name of this subsistence.
    ///
    /// Returns `basic`, `nomadic`, `tribal`, or `vagrant`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Basic => "basic",
            Self::Nomadic => "nomadic",
            Self::Tribal => "tribal",
            Self::Vagrant => "vagrant",
        }
    }
}

impl Pop {
    /// # New
    ///
    /// Empty pop. Three desire tiers, no stock.
    pub fn new(id: usize) -> Self {
        let household = Household::new();
        let pre_growth_population = household.total_count();
        Self {
            id,
            subsistence_rate: 0.0,
            subsistence_type: SubsistenceType::Basic,
            job: Job::none(),
            transport_spent: 0.0,
            transport_purchased: 0.0,
            shop_stop: ShopStop::Idle,
            time_consumed: 0.0,
            last_consumed: HashMap::new(),
            last_spent: HashMap::new(),
            last_subsisted: HashMap::new(),
            held_desire_time: 0.0,
            held_transport_time: 0.0,
            property: HashMap::new(),
            savings: HashMap::new(),
            effective_savings: 0.0,
            desires: vec![vec![]; 3],
            demographics: DemoRow {
                household,
                species: 0,
                culture: 0,
                religion: 0,
            },
            pre_growth_population,
            population_cap: None,
            stored_effects: vec![],
            sentiment: Sentiment::new(),
            sol_samples: VecDeque::new(),
            days_below_basic: 0,
            records: PopRecords::default(),
            line_votes: [PlanVotes::default(); 2],
            desire_hold: Vec::new(),
            desire_cover: Vec::new(),
            offer_records: HashMap::new(),
            day_sought: HashMap::new(),
            day_bought: HashMap::new(),
            craft_window: [Vec::new(), Vec::new()],
            craft_held: [false; 2],
            line_bias: [0; 2],
            sell_through: [None; 2],
            sold_per_time: [None; 2],
            made_per_time: [None; 2],
            line_made: [0.0; 2],
            labor_split_wait: 0,
            craft_idle_days: 0,
            craft_books: Vec::new(),
            labor_keep: Vec::new(),
            owner_labor: Vec::new(),
            auction_notes: std::collections::HashMap::new(),
            auction_intent: Vec::new(),
            time_preference: 1.0,
            personality: crate::game::personality::Personality::default(),
            goal: crate::game::personality::PopGoal::Idle,
            goal_elapsed: 0,
            goal_span: 0,
            deal: crate::game::deal::DealBook::default(),
            charity_pull: None,
        }
    }

    /// # Get Scaling Factor
    ///
    /// Resolves `scaling` against this pop's household.
    ///
    /// Fixed returns its number. The other arms multiply that number by the
    /// matching household count.
    pub fn get_scaling_factor(&self, scaling: ScalingFactor) -> f64 {
        match scaling {
            ScalingFactor::Fixed(f) => f,
            ScalingFactor::All(f) => f * self.demographics.total_population(),
            ScalingFactor::Household(f) => f * self.demographics.household.count,
            ScalingFactor::Adults(f) => f * self.demographics.adult_pop(),
            ScalingFactor::Children(f) => f * self.demographics.children_pop(),
            ScalingFactor::Elders(f) => f * self.demographics.elder_pop(),
            ScalingFactor::Labor(f) => f * self.demographics.labor(),
        }
    }

    /// # Time Grant
    ///
    /// The morning time this pop's labor receives.
    ///
    /// `factuals` supplies `labor.time_per_labor`. Returns that rate scaled by
    /// [`ScalingFactor::Labor`] for this pop.
    pub fn time_grant(&self, factuals: &Factuals) -> f64 {
        let grant = self.get_scaling_factor(ScalingFactor::Labor(
            factuals.config.labor.time_per_labor,
        ));
        debug_assert!(grant.is_finite() && grant >= 0.0);
        grant
    }

    /// # Start Day
    ///
    /// Adds the day's generated goods, each scaled by the scaling factor given.
    ///
    /// `new_goods` is pairs of good id and scaling factor. Each amount is this
    /// pop's factor for that scaling. `quantity` and `produced` each gain
    /// that amount. A missing row is created. Returns each good id and the
    /// amount added, in the same order.
    pub fn start_day(&mut self, new_goods: &[(usize, ScalingFactor)]) -> Vec<(usize, f64)> {
        let mut added = Vec::with_capacity(new_goods.len());
        for (good_id, scaling) in new_goods {
            let amount = self.get_scaling_factor(*scaling);
            let val = self.property.entry(*good_id).or_default();
            val.quantity += amount;
            val.produced += amount;
            added.push((*good_id, amount));
        }
        added
    }

    /// # Add Made
    ///
    /// Adds `amount` of `good` that this pop just produced.
    ///
    /// `quantity`, `produced`, and `fresh` each gain `amount`. A zero
    /// amount changes nothing.
    fn add_made(&mut self, good: usize, amount: f64) {
        debug_assert!(amount.is_finite() && amount >= 0.0);
        if amount == 0.0 {
            return;
        }
        let row = self.property.entry(good).or_default();
        row.quantity += amount;
        row.produced += amount;
        row.fresh += amount;
    }

    /// # Receive Payment
    ///
    /// Adds `amount` of `good` that this pop was paid.
    ///
    /// `quantity` gains `amount`. `produced` and `fresh` stay put, because
    /// this pop did not make the units. A zero amount changes nothing.
    pub fn receive_payment(&mut self, good: usize, amount: f64) {
        debug_assert!(amount.is_finite() && amount >= 0.0);
        if amount == 0.0 {
            return;
        }
        self.property.entry(good).or_default().quantity += amount;
    }

    /// # Pay Out
    ///
    /// Takes `amount` of `good` out of this pop to pay another actor.
    ///
    /// Units come from [`Self::property`] first, aged before fresh, then
    /// from currency savings. The caller hands them to the payee, so nothing
    /// is booked as spent. `amount` must be at most [`Self::holding`].
    pub fn pay_out(&mut self, good: usize, amount: f64) {
        debug_assert!(amount.is_finite() && amount >= 0.0);
        debug_assert!(amount <= self.holding(good) + 1e-9);
        let mut left = amount;
        if let Some(row) = self.property.get_mut(&good) {
            let taken = left.min(row.quantity);
            row.spend_aged_first(taken);
            row.quantity -= taken;
            left -= taken;
        }
        if left > 0.0 {
            if let Some(saved) = self.savings.get_mut(&good) {
                let taken = left.min(*saved);
                *saved -= taken;
            }
        }
    }

    /// # Split Off
    ///
    /// Splits `households` off this pop into a new pop `id` with no job.
    ///
    /// The new pop is a copy of this one with that many households. Both
    /// pops rescale their desires and plans to their new people through
    /// [`Self::rescale`]. The new pop holds none of the goods except its
    /// share, households over the old count, of each currency in
    /// `currencies` and of each skill in `skills`, which moves from this
    /// pop, so the households take their skill with them. Its job, plans,
    /// windows, sell-through, offer records and stored effects start empty.
    /// A population cap and [`PopRecords::growth_households`] are split by the
    /// same share. `households` must be above 0 and leave this pop at least
    /// one. Returns the new pop.
    pub fn split_off(&mut self, id: usize, households: f64, currencies: &[usize], skills: &[usize]) -> Pop {
        let count = self.demographics.household.count;
        debug_assert!(households > 0.0 && count - households >= 1.0);
        let share = households / count;
        let before = self.demographics.total_population();
        let mut new = self.clone();
        new.id = id;
        self.pre_growth_population = before;
        new.pre_growth_population = before;
        new.records.growth_households = self.records.growth_households * share;
        self.records.growth_households -= new.records.growth_households;
        self.demographics.household.count = count - households;
        new.demographics.household.count = households;
        self.rescale();
        new.rescale();
        new.property = HashMap::new();
        new.savings = HashMap::new();
        new.effective_savings = 0.0;
        for &good in currencies.iter().chain(skills) {
            let moved = share * self.holding(good);
            if moved > 0.0 {
                self.pay_out(good, moved);
                new.receive_payment(good, moved);
            }
        }
        new.job = Job::none();
        new.craft_idle_days = 0;
        new.craft_books = Vec::new();
        new.subsistence_rate = 0.0;
        new.line_votes = [PlanVotes::default(); 2];
        new.craft_window = [Vec::new(), Vec::new()];
        new.craft_held = [false; 2];
        new.line_bias = [0; 2];
        new.sell_through = [None; 2];
        new.sold_per_time = [None; 2];
        new.made_per_time = [None; 2];
        new.line_made = [0.0; 2];
        new.offer_records = HashMap::new();
        new.day_sought = HashMap::new();
        new.day_bought = HashMap::new();
        new.stored_effects = Vec::new();
        if let Some(cap) = self.population_cap.as_mut() {
            let part = *cap * share;
            *cap -= part;
            new.population_cap = Some(part);
        }
        new
    }

    /// # Split Half
    ///
    /// Splits this pop in two even halves and returns the new half as pop `id`.
    ///
    /// The pop needs at least 2 households, so each half keeps at least
    /// one. The households go through [`Self::split_off`] at half the
    /// count, with no goods named there. Then each good this pop holds,
    /// coin, skills, and stock alike, moves half of its stock plus savings
    /// to the new pop through [`Self::pay_out`] and
    /// [`Self::receive_payment`], so each good's total is kept. Capital in
    /// use on a job line, [`PopPRow::used`], stays with the old pop, which
    /// keeps its job. The new pop has no job. Returns the new pop.
    pub fn split_half(&mut self, id: usize) -> Pop {
        let count = self.demographics.household.count;
        debug_assert!(count >= 2.0);
        let mut goods: Vec<usize> = self.property.keys().chain(self.savings.keys()).copied().collect();
        goods.sort_unstable();
        goods.dedup();
        let mut new = self.split_off(id, 0.5 * count, &[], &[]);
        for good in goods {
            let stock = self.property.get(&good).map_or(0.0, |row| row.quantity)
                + self.savings.get(&good).copied().unwrap_or(0.0);
            let moved = 0.5 * stock;
            if moved > 0.0 {
                self.pay_out(good, moved);
                new.receive_payment(good, moved);
            }
        }
        new
    }

    /// # Split Goods Sale Reserve
    ///
    /// Splits this pop's property into reserves and sell offers.
    ///
    /// `factuals` supplies the processes and the desire shares. Reserved
    /// units stay off the book. Anything unreserved is returned as a sell
    /// offer, one per good, in good-id order.
    ///
    /// Production inputs are reserved first, then the desire tiers through
    /// [`Self::fill_tiers`]. Savings are not parked here. No market is
    /// read, so every held desire good is kept, see
    /// [`Self::split_priced_goods`].
    pub fn split_goods_sale_reserve(&mut self, factuals: &Factuals) -> Vec<SellOffer> {
        self.split_priced_goods(factuals, None)
    }

    /// # Split Priced Goods
    ///
    /// Splits this pop's property into reserves and sell offers at `market` prices.
    ///
    /// The same split as [`Self::split_goods_sale_reserve`], except that a
    /// held good is not reserved for a desire when `market` sells another
    /// good of that desire for fewer Duckats per unit of satisfaction, see
    /// [`dear_targets`]. That good is offered instead, and the pop buys
    /// the cheaper one when it shops. `None` keeps every held desire good.
    /// Returns the sell offers, one per good, in good-id order.
    pub fn split_priced_goods(&mut self, factuals: &Factuals, market: Option<&Market>) -> Vec<SellOffer> {
        // This call is today's split. Earlier reserves do not carry in.
        self.desire_hold.clear();
        self.desire_cover.clear();
        for row in self.property.values_mut() {
            row.reserved = 0.0;
        }
        // Basic desires first, then production inputs, then the rest.
        // A crafter can keep yesterday's stock (including subsistence)
        // for its line after the household has eaten.
        let basic_met = self.fill_tier(factuals, DesireFill::Reserve, 0, 1.0, market);
        self.reserve_production(factuals);
        let common_met = self.fill_tier(factuals, DesireFill::Reserve, 1, 1.0, market);
        // Luxury is reserved only once basic and common are covered.
        let mut level = 1.0;
        while basic_met && common_met && self.tier_len(2) > 0 {
            if !self.fill_tier(factuals, DesireFill::Reserve, 2, level, market) {
                break;
            }
            level += 1.0;
        }
        let mut offers = self.sell_offers();
        if let Some(market) = market {
            self.hold_back_leisure(&mut offers, factuals, market);
        }
        offers
    }

    /// # Reserve Production
    ///
    /// Reserves job inputs up to each line's plan.
    ///
    /// `factuals` supplies the processes. A missing process is skipped.
    /// `Some(0)` reserves nothing. `Some(n)` reserves `n` iterations.
    /// `None` reserves as many iterations as the required inputs on hand
    /// allow. Every line's required inputs are reserved first. A factor is
    /// reserved once, at its listed amount. A listed optional is reserved
    /// after that, and only when [`optional_keeps_value`] says it keeps the
    /// iteration's margin. Prices in that check are 1. A bucket slot
    /// reserves its members through [`Self::reserve_slot`].
    fn reserve_production(&mut self, factuals: &Factuals) {
        let lines: Vec<(usize, Option<f64>, Vec<usize>)> = self
            .job
            .lines
            .iter()
            .map(|line| (line.process, line.target, line.inputs.clone()))
            .collect();
        // Required inputs on every line, before any optional.
        for (process_id, target, _) in &lines {
            let Some(process) = factuals.get_process(*process_id) else {
                continue;
            };
            let iterations = self.planned_iterations(process, *target);
            if iterations <= 0.0 {
                continue;
            }
            for input in &process.inputs {
                if input.is_optional() {
                    continue;
                }
                let need = if matches!(input.input_type, InputType::Factor) {
                    input.amount
                } else {
                    iterations * input.amount
                };
                self.reserve_slot(input, need);
            }
        }
        // Listed optionals that do not lower the iteration's margin.
        for (process_id, target, listed) in &lines {
            let Some(process) = factuals.get_process(*process_id) else {
                continue;
            };
            let iterations = self.planned_iterations(process, *target);
            if iterations <= 0.0 {
                continue;
            }
            for input in process.listed_optionals(listed) {
                // The member the run takes first, by what the pop holds.
                let member = input.lead_by(|good| self.holding(good));
                if !optional_keeps_value_by(process, input, member, None) {
                    continue;
                }
                let need = if matches!(input.input_type, InputType::Factor) {
                    input.amount
                } else {
                    iterations * input.amount
                };
                self.reserve_slot(input, need);
            }
        }
    }

    /// # Planned Iterations
    ///
    /// How many times `process` runs for `target`.
    ///
    /// `Some(n)` is that count. `Some(0)` runs nothing. `None` is the most
    /// iterations the required inputs on hand can cover, or 0 when nothing
    /// limits the run.
    fn planned_iterations(&self, process: &Process, target: Option<f64>) -> f64 {
        match target {
            Some(n) => {
                debug_assert!(n.is_finite() && n >= 0.0);
                n
            }
            None => self.iterations_from_stock(process),
        }
    }

    /// # Iterations From Stock
    ///
    /// The most iterations `process` can run from unreserved property.
    ///
    /// Only required inputs that are not factors limit the run. A bucket
    /// slot counts every member. Returns 0 when no such input exists.
    fn iterations_from_stock(&self, process: &Process) -> f64 {
        let mut cap = None;
        for input in &process.inputs {
            if input.is_optional() || matches!(input.input_type, InputType::Factor) {
                continue;
            }
            debug_assert!(input.amount.is_finite() && input.amount > 0.0);
            let runs = input.units_by(|good| self.available(good)) / input.amount;
            cap = Some(cap.map(|held: f64| held.min(runs)).unwrap_or(runs));
        }
        cap.unwrap_or(0.0)
    }

    /// # Fill Tiers
    ///
    /// Walks the desire tiers with `fill`.
    ///
    /// Basic runs first, and has to be covered before anything else runs.
    /// Common then fills one level from stock, and has to be covered before
    /// luxury runs. Luxury then repeats one level at a time until a level
    /// cannot be finished. `market` prices the goods, see
    /// [`Self::fill_tier`].
    fn fill_tiers(&mut self, factuals: &Factuals, fill: DesireFill, market: Option<&Market>) {
        if !self.fill_tier(factuals, fill, 0, 1.0, market) {
            return;
        }
        if !self.fill_tier(factuals, fill, 1, 1.0, market) {
            return;
        }
        let mut level = 1.0;
        while self.tier_len(2) > 0 {
            if !self.fill_tier(factuals, fill, 2, level, market) {
                break;
            }
            level += 1.0;
        }
    }

    /// # Fill Tier
    ///
    /// Walks one level of desire tier `tier` with `fill`, in two passes.
    ///
    /// `level` starts at 1. The first pass walks the desires in stored order
    /// through [`Self::fill_shares`], so every desire takes the share of each
    /// good that shopping aims at before any desire takes a second helping.
    /// The second pass walks them again through [`Self::fill_rest`] and takes
    /// whatever is still on hand toward the level. `Reserve` stores that
    /// level's satisfaction on [`Self::desire_hold`], leaves each desire's
    /// satisfaction alone, and checks [`Self::tier_is_met`]. `Take` adds the
    /// satisfaction gained to each desire and checks [`Self::is_level_met`].
    /// Returns whether every desire in the tier reached that level. An empty
    /// tier is reached. `market` prices the goods, see [`desire_ranked`]. With
    /// `Reserve`, a good [`dear_targets`] marks is not reserved.
    fn fill_tier(
        &mut self, factuals: &Factuals, fill: DesireFill, tier: usize, level: f64,
        market: Option<&Market>,
    ) -> bool {
        let count = self.tier_len(tier);
        let config = &factuals.config.pop;
        let mut taken: Vec<Vec<f64>> = Vec::with_capacity(count);
        let mut plans = Vec::with_capacity(count);
        for index in 0..count {
            taken.push(vec![0.0; self.desires[tier][index].target.len()]);
            if fill == DesireFill::Take {
                self.desires[tier][index].last_fill.clear();
            }
            let desire = &self.desires[tier][index];
            // A good the market beats on price is offered, not kept.
            let dear = match (fill, market) {
                (DesireFill::Reserve, Some(market)) => dear_targets(desire, factuals, market),
                _ => Vec::new(),
            };
            let (ranked, shares, _) = desire_walk_setup(desire, desire.amount, factuals, market, &dear, false);
            plans.push((ranked, shares));
        }
        if fill == DesireFill::Take {
            for index in 0..count {
                let (ranked, _) = &plans[index];
                self.fill_cover(factuals, tier, index, level, ranked, &mut taken[index]);
            }
        }
        for index in 0..count {
            let (ranked, shares) = &plans[index];
            self.fill_pass(factuals, fill, tier, index, level, ranked, Some(shares), &mut taken[index]);
        }
        for index in 0..count {
            let (ranked, _) = &plans[index];
            self.fill_pass(factuals, fill, tier, index, level, ranked, None, &mut taken[index]);
        }
        let gained: Vec<f64> = taken.iter().map(|row| row.iter().sum()).collect();
        match fill {
            DesireFill::Reserve => {
                self.store_desire_hold(tier, level, &gained);
                self.store_cover(tier, level, &taken);
                self.tier_is_met(tier, level, &gained)
            }
            DesireFill::Take => {
                for (index, gain) in gained.iter().enumerate() {
                    self.desires[tier][index].satisfaction += gain;
                    let desire = &self.desires[tier][index];
                    let fill: Vec<(usize, f64)> = taken[index].iter().enumerate().filter_map(|(slot, sat)| {
                        if *sat <= 1e-9 { return None; }
                        let target = desire.target.get(slot)?;
                        let units = if target.efficiency > 0.0 { sat / target.efficiency } else { 0.0 };
                        Some((target.good, units))
                    }).collect();
                    self.desires[tier][index].last_fill = fill;
                }
                self.is_level_met(tier, level)
            }
        }
    }

    /// # Fill Cover
    ///
    /// Takes the goods the morning reserve and the shop set aside for one desire.
    ///
    /// `tier`, `index`, `level`, `ranked` and `taken` are as in
    /// [`Self::fill_shares`]. Each good is eaten up to the satisfaction
    /// [`Self::cover_slot`] holds for it, cheapest first, and no more than
    /// the level still needs, so what was bought for one desire is not
    /// eaten by another. A desire that was not shopped has no cover and
    /// takes nothing here.
    fn fill_cover(
        &mut self, factuals: &Factuals, tier: usize, index: usize, level: f64,
        ranked: &[(usize, usize, f64, f64)], taken: &mut [f64],
    ) {
        let amount = self.desires[tier][index].amount;
        debug_assert!(amount.is_finite() && amount > 0.0);
        for &(slot, good, efficiency, _) in ranked {
            let cover = self.cover_slot(tier, index, level, slot);
            if cover <= 1e-12 {
                continue;
            }
            let remaining = amount - self.open_credit(tier, index, level) - taken.iter().sum::<f64>();
            if remaining <= 1e-9 {
                return;
            }
            let kind = self.desires[tier][index].target[slot].desire_type;
            let got = self.move_for_desire(
                factuals, DesireFill::Take, good, cover.min(remaining) / efficiency, kind,
            );
            taken[slot] += got * efficiency;
        }
    }

    /// # Fill Pass
    ///
    /// Walks one desire's ranked goods for one level, reserving or taking.
    ///
    /// `shares` is the price-share list when this is the capped pass; `None`
    /// is the rest pass that ignores caps on the first level. `carry` only
    /// applies on the shares pass. Stops when the level is covered.
    fn fill_pass(
        &mut self, factuals: &Factuals, fill: DesireFill, tier: usize, index: usize, level: f64,
        ranked: &[(usize, usize, f64, f64)], shares: Option<&[f64]>, taken: &mut [f64],
    ) {
        let config = &factuals.config.pop;
        let amount = self.desires[tier][index].amount;
        debug_assert!(amount.is_finite() && amount > 0.0);
        let mut carry = 0.0;
        for (at, &(slot, good, efficiency, _)) in ranked.iter().enumerate() {
            let remaining = amount - self.open_credit(tier, index, level) - taken.iter().sum::<f64>();
            if remaining <= 1e-9 {
                return;
            }
            let aim = if let Some(shares) = shares {
                let cap = amount * self.desires[tier][index].cap(slot, config);
                (shares[at] * amount + carry).min(cap - taken[slot]).min(remaining)
            } else if level > 1.0 {
                let cap = amount * self.desires[tier][index].cap(slot, config);
                remaining.min(cap - taken[slot])
            } else {
                remaining
            };
            if aim <= 1e-12 {
                continue;
            }
            let kind = self.desires[tier][index].target[slot].desire_type;
            let got = self.move_for_desire(factuals, fill, good, aim / efficiency, kind);
            taken[slot] += got * efficiency;
            if shares.is_some() {
                carry = (aim - got * efficiency).max(0.0);
            }
        }
    }

    /// # Move For Desire
    ///
    /// Reserves or takes up to `units` of `good` for a desire.
    ///
    /// `Reserve` goes through [`Self::reserve_up_to`]. `Take` goes through
    /// [`Self::take_for_desire`] with `kind`. Returns the units moved.
    fn move_for_desire(
        &mut self, factuals: &Factuals, fill: DesireFill, good: usize, units: f64,
        kind: DesireTargetType,
    ) -> f64 {
        debug_assert!(units.is_finite() && units >= 0.0);
        if units <= 0.0 {
            return 0.0;
        }
        match fill {
            DesireFill::Reserve => self.reserve_up_to(good, units),
            DesireFill::Take => self.take_for_desire(factuals, good, units, kind),
        }
    }

    /// # Tier Len
    ///
    /// How many desires are stored in `tier`. A missing tier is 0.
    fn tier_len(&self, tier: usize) -> usize {
        self.desires.get(tier).map(|tier| tier.len()).unwrap_or(0)
    }

    /// # Tier Is Met
    ///
    /// Whether every desire in `tier` covers this level.
    ///
    /// `level` starts at 1. `gained` is the satisfaction reserved on each
    /// desire this call, in stored order. A missing or empty tier is met.
    /// The level's goal is the desire's amount. Satisfaction past the
    /// earlier levels counts, plus `gained`. Coverage within [`LEVEL_TOLERANCE`] counts.
    fn tier_is_met(&self, tier: usize, level: f64, gained: &[f64]) -> bool {
        let Some(desires) = self.desires.get(tier) else {
            return true;
        };
        desires.iter().enumerate().all(|(index, desire)| {
            debug_assert!(desire.amount.is_finite() && desire.amount > 0.0);
            let added = gained.get(index).copied().unwrap_or(0.0);
            self.open_credit(tier, index, level) + added + LEVEL_TOLERANCE >= desire.amount
        })
    }

    /// # Open Credit
    ///
    /// Satisfaction already held that still applies to this level.
    ///
    /// `level` starts at 1. Earlier levels consume the desire's amount each.
    /// Credit below this level is 0.
    fn open_credit(&self, tier: usize, index: usize, level: f64) -> f64 {
        let desire = &self.desires[tier][index];
        let amount = desire.amount;
        debug_assert!(amount.is_finite() && amount > 0.0);
        debug_assert!(level.is_finite() && level >= 1.0);
        debug_assert!(desire.satisfaction.is_finite() && desire.satisfaction >= 0.0);
        (desire.satisfaction - amount * (level - 1.0)).max(0.0)
    }

    /// # Savings
    ///
    /// Currency set aside, keyed by good id.
    ///
    /// Returns that map.
    pub fn savings(&self) -> &HashMap<usize, f64> {
        &self.savings
    }

    /// # Effective Savings
    ///
    /// The priced value stored for [`Self::savings`].
    ///
    /// Returns that cache.
    pub(crate) fn effective_savings(&self) -> f64 {
        self.effective_savings
    }

    /// # Set Effective Savings
    ///
    /// Stores `value` as the priced savings cache.
    ///
    /// `value` is finite and at least 0.
    pub(crate) fn set_effective_savings(&mut self, value: f64) {
        debug_assert!(value.is_finite() && value >= 0.0);
        self.effective_savings = value;
    }

    /// # Move To Savings
    ///
    /// Removes `amount` of `good` from property and stores it in savings.
    ///
    /// `amount` is positive and no greater than the unreserved quantity.
    /// Aged units leave before fresh.
    pub(crate) fn move_to_savings(&mut self, good: usize, amount: f64) {
        debug_assert!(amount.is_finite() && amount > 0.0);
        debug_assert!(amount <= self.available(good));
        let row = self
            .property
            .get_mut(&good)
            .expect("available property has a row");
        row.spend_aged_first(amount);
        row.quantity -= amount;
        *self.savings.entry(good).or_insert(0.0) += amount;
    }

    /// # Release Holds
    ///
    /// Returns savings to property and clears reserves.
    ///
    /// Each savings amount is added to that good's quantity. It is not
    /// marked fresh and not marked produced. Savings is cleared, and
    /// [`Self::effective_savings`] is set to 0. Every property row's
    /// `reserved` is cleared. The coins are back in property for decay. The
    /// desire hold and cover stay, since eating reads them later the same
    /// day, and [`Self::consume_at`] clears them.
    pub fn release_holds(&mut self) {
        let saved = std::mem::take(&mut self.savings);
        for (good, amount) in saved {
            debug_assert!(amount.is_finite() && amount >= 0.0);
            if amount > 0.0 {
                self.property.entry(good).or_default().quantity += amount;
            }
        }
        self.effective_savings = 0.0;
        for row in self.property.values_mut() {
            row.reserved = 0.0;
        }
    }

    /// # Holding
    ///
    /// Units of `good` this pop holds anywhere.
    ///
    /// The row's [`PopPRow::holding`] plus currency savings. A good the pop
    /// has never held is 0. Returns that sum.
    pub fn holding(&self, good: usize) -> f64 {
        let row = self.property.get(&good).map(PopPRow::holding).unwrap_or(0.0);
        row + self.savings.get(&good).copied().unwrap_or(0.0)
    }

    /// # Pay Up To
    ///
    /// Takes up to `amount` of `good` out of this pop to pay another
    /// actor, short when it holds less.
    ///
    /// Unlike [`Self::pay_out`], reserved units stay: unreserved property
    /// goes first, aged units before fresh, then currency savings. Capital
    /// in use stays too. The caller hands the units to the payee, so nothing
    /// is booked as spent. `amount` is finite and `>= 0`. Returns the
    /// units taken.
    pub fn pay_up_to(&mut self, good: usize, amount: f64) -> f64 {
        debug_assert!(amount.is_finite() && amount >= 0.0);
        if amount <= 0.0 {
            return 0.0;
        }
        let mut taken = 0.0;
        if let Some(row) = self.property.get_mut(&good) {
            let take = amount.min(row.available()).max(0.0);
            if take > 0.0 {
                row.spend_aged_first(take);
                row.quantity -= take;
                row.reserved = row.reserved.min(row.quantity);
                taken += take;
            }
        }
        let rest = amount - taken;
        if rest > 0.0 {
            if let Some(saved) = self.savings.get_mut(&good) {
                let take = rest.min(*saved).max(0.0);
                *saved -= take;
                taken += take;
            }
        }
        taken
    }

    /// # Spare
    ///
    /// Units of `good` on hand and not reserved, see [`PopPRow::available`].
    /// Savings are left out. Returns that amount.
    pub fn spare(&self, good: usize) -> f64 {
        self.available(good)
    }

    /// # Desire Level For
    ///
    /// Units of `good` that one level of every desire naming it asks for:
    /// the sum of those desires' amounts over the good's efficiency in each.
    /// Returns that sum, 0 when no desire names it.
    pub fn desire_level_for(&self, good: usize) -> f64 {
        self.desires
            .iter()
            .flatten()
            .filter_map(|desire| {
                desire
                    .target
                    .iter()
                    .find(|target| target.good == good)
                    .map(|target| desire.amount / target.efficiency)
            })
            .sum()
    }

    /// # Set Religion
    ///
    /// Moves this pop to religion `religion`, converting or falling away.
    ///
    /// The same religion changes nothing. Otherwise every desire from the
    /// old religion goes, and each desire of the new religion in
    /// `factuals` is created at the end of its tier, in desire id order,
    /// scaled to this pop through [`DemoDesire::create_desire`]. A religion
    /// not stored, such as the placeholder, adds no desires. The pop's
    /// [`DemoRow::religion`] becomes `religion`.
    ///
    /// [`DemoDesire::create_desire`]: crate::game::desire::DemoDesire::create_desire
    pub fn set_religion(&mut self, religion: usize, factuals: &Factuals) {
        let old = self.demographics.religion;
        if old == religion {
            return;
        }
        let old_source = DemographicSource::Religion(old);
        for tier in self.desires.iter_mut() {
            tier.retain(|desire| desire.source != old_source);
        }
        self.demographics.religion = religion;
        let Some(record) = factuals.religions.get(&religion) else {
            return;
        };
        let mut ids: Vec<usize> = record.desires.keys().copied().collect();
        ids.sort_unstable();
        let source = DemographicSource::Religion(religion);
        for id in ids {
            let demo = &record.desires[&id];
            let desire = demo.create_desire(self, source);
            self.desires[demo.tier].push(desire);
        }
    }

    /// # Absorb Property
    ///
    /// Moves every good `other` holds onto this pop.
    ///
    /// Each of `other`'s rows is added onto this pop's row for that good
    /// with [`PopPRow::absorb`]. Its currency savings and their value add
    /// to this pop's. `other` is left
    /// holding nothing.
    pub fn absorb_property(&mut self, other: &mut Pop) {
        debug_assert!(self.id != other.id);
        for (good, row) in std::mem::take(&mut other.property) {
            self.property.entry(good).or_default().absorb(&row);
        }
        for (good, amount) in std::mem::take(&mut other.savings) {
            *self.savings.entry(good).or_insert(0.0) += amount;
        }
        self.effective_savings += other.effective_savings;
        other.effective_savings = 0.0;
    }

    /// # Store Desire Hold
    ///
    /// Records the satisfaction `gained` for one level of tier `tier`.
    ///
    /// `level` starts at 1. `gained` is one entry per desire, in stored
    /// order, and it is only what this level reserved. A later reserve of
    /// the same level replaces that level. The shop reads one level through
    /// [`Self::desire_hold_at`].
    fn store_desire_hold(&mut self, tier: usize, level: f64, gained: &[f64]) {
        debug_assert!(level.is_finite() && level >= 1.0);
        let at = (level - 1.0) as usize;
        if self.desire_hold.len() <= tier {
            self.desire_hold.resize(tier + 1, Vec::new());
        }
        let levels = &mut self.desire_hold[tier];
        if levels.len() <= at {
            levels.resize(at + 1, Vec::new());
        }
        levels[at] = gained.to_vec();
    }

    /// # Desire Hold At
    ///
    /// Satisfaction the morning reserve held for one level of one desire.
    ///
    /// `tier`, `index`, and `level` pick the desire. `level` starts at 1.
    /// A tier, level, or desire that was not reserved is 0. Returns that
    /// satisfaction.
    fn desire_hold_at(&self, tier: usize, index: usize, level: f64) -> f64 {
        debug_assert!(level.is_finite() && level >= 1.0);
        let at = (level - 1.0) as usize;
        self.desire_hold
            .get(tier)
            .and_then(|levels| levels.get(at))
            .and_then(|row| row.get(index))
            .copied()
            .unwrap_or(0.0)
    }

    /// # Store Cover
    ///
    /// Records the satisfaction `taken` reserved for each good of each desire of one level.
    ///
    /// `level` starts at 1. `taken` is one row per desire, in stored order,
    /// and one entry per target. A later reserve of the same level replaces it.
    fn store_cover(&mut self, tier: usize, level: f64, taken: &[Vec<f64>]) {
        debug_assert!(level.is_finite() && level >= 1.0);
        let at = (level - 1.0) as usize;
        if self.desire_cover.len() <= tier {
            self.desire_cover.resize(tier + 1, Vec::new());
        }
        let levels = &mut self.desire_cover[tier];
        if levels.len() <= at {
            levels.resize(at + 1, Vec::new());
        }
        levels[at] = taken.to_vec();
    }

    /// # Add Cover
    ///
    /// Adds `sat` satisfaction that `slot`'s good covers for one level of one desire.
    ///
    /// `tier`, `index`, `level` and `slot` pick the entry. A missing entry is
    /// made. Satisfaction that is not positive adds nothing.
    fn add_cover(&mut self, tier: usize, index: usize, level: f64, slot: usize, sat: f64) {
        debug_assert!(level.is_finite() && level >= 1.0);
        if sat <= 0.0 {
            return;
        }
        let at = (level - 1.0) as usize;
        if self.desire_cover.len() <= tier {
            self.desire_cover.resize(tier + 1, Vec::new());
        }
        let levels = &mut self.desire_cover[tier];
        if levels.len() <= at {
            levels.resize(at + 1, Vec::new());
        }
        let desires = &mut levels[at];
        if desires.len() <= index {
            desires.resize(index + 1, Vec::new());
        }
        let row = &mut desires[index];
        if row.len() <= slot {
            row.resize(slot + 1, 0.0);
        }
        row[slot] += sat;
    }

    /// # Cover Slot
    ///
    /// Satisfaction `slot`'s good is set to cover for one level of one desire.
    ///
    /// `tier`, `index`, `level` and `slot` pick the entry. `level` starts at
    /// 1. A level, desire or target that was not covered is 0. Returns that
    /// satisfaction.
    fn cover_slot(&self, tier: usize, index: usize, level: f64, slot: usize) -> f64 {
        debug_assert!(level.is_finite() && level >= 1.0);
        let at = (level - 1.0) as usize;
        self.desire_cover
            .get(tier)
            .and_then(|levels| levels.get(at))
            .and_then(|desires| desires.get(index))
            .and_then(|row| row.get(slot))
            .copied()
            .unwrap_or(0.0)
    }

    /// # Available
    ///
    /// Unreserved quantity of `good`. A missing row is 0.
    fn available(&self, good: usize) -> f64 {
        self.property
            .get(&good)
            .map(|row| row.available())
            .unwrap_or(0.0)
    }

    /// # Reserve Slot
    ///
    /// Reserves `need` units of the slot `input`, its members in
    /// [`ProcessInput::draw_order`], each through [`Self::reserve_up_to`]
    /// until the need is met. A one-good slot reserves its good. Returns
    /// the units reserved.
    fn reserve_slot(&mut self, input: &ProcessInput, need: f64) -> f64 {
        let mut left = need;
        for good in input.draw_order() {
            if left <= 0.0 {
                break;
            }
            left -= self.reserve_up_to(good, left);
        }
        need - left.max(0.0)
    }

    /// # Reserve Up To
    ///
    /// Reserves `need` of `good`, stopping at the unreserved quantity.
    ///
    /// A need of 0 reserves nothing. Returns the units reserved.
    fn reserve_up_to(&mut self, good: usize, need: f64) -> f64 {
        debug_assert!(need.is_finite() && need >= 0.0);
        if need == 0.0 {
            return 0.0;
        }
        let Some(row) = self.property.get_mut(&good) else {
            return 0.0;
        };
        let open = row.available();
        let take = need.min(open);
        if take > 0.0 {
            row.reserved += take;
        }
        take
    }

    /// # Sell Offers
    ///
    /// Unreserved property, one offer per good, in good-id order.
    ///
    /// A good with nothing left unreserved is left out.
    fn sell_offers(&self) -> Vec<SellOffer> {
        let mut offers: Vec<SellOffer> = self
            .property
            .iter()
            .filter_map(|(&good, row)| {
                let amount = row.quantity - row.reserved;
                (amount > 0.0).then_some(SellOffer {
                    seller: Actor::Pop(self.id),
                    good,
                    amount,
                })
            })
            .collect();
        offers.sort_by_key(|offer| offer.good);
        offers
    }

    /// # Hold Back Leisure
    ///
    /// An owner keeps back labor that leisure out-pays.
    ///
    /// Leisure is the smoothed profit per hour. Against a labor price `p`
    /// the pop offers `p / (p + leisure)` of it, so equal value keeps half
    /// and a fat profit keeps most of the day. Anything that is not labor,
    /// and a pop that owns nothing, is left as it is. The first units of
    /// labor the pop works for its own firms, see [`Self::owner_labor`], are
    /// never held back: the owner works for its firm first. That is one buy
    /// step for each firm that needs the labor, the units
    /// [`owner_floor_steps`] sizes the line's floor for. Only what is offered
    /// past them keeps the share above, so an owner's labor beyond the floor
    /// competes with leisure.
    fn hold_back_leisure(&self, offers: &mut [SellOffer], factuals: &Factuals, market: &Market) {
        if !market.holds_shares(self.id) || self.records.leisure_rate <= 0.0 {
            return;
        }
        let leisure = self.records.leisure_rate;
        for offer in offers.iter_mut() {
            let labor = factuals.processes.values().any(|process| {
                process.is_labor() && process.outputs.iter().any(|output| output.good == offer.good)
            });
            if !labor {
                continue;
            }
            let own = self.owner_labor.iter().find(|(labor_at, _)| {
                factuals
                    .get_process(*labor_at)
                    .and_then(|process| process.outputs.first())
                    .is_some_and(|output| output.good == offer.good)
            });
            let price = market.price(offer.good).max(0.0);
            let share = price / (price + leisure);
            let floor_units = own.map_or(0.0, |(_, firms)| f64::from(*firms) * buy_step(market, factuals, offer.good));
            let kept = offer.amount.min(floor_units);
            offer.amount = kept + (offer.amount - kept) * share;
        }
    }

    /// # Time Price
    ///
    /// The internal price of one unit of this pop's time: what its time earns
    /// in its other uses.
    ///
    /// Time is never traded, so the price is the best of this pop's
    /// alternatives, each per unit of time and at least 0:
    ///
    /// 1. Each job line other than `skip`, at [`Self::line_per_time`], what
    ///    the line earns at what it sells.
    /// 2. The next hour in the best subsistence option,
    ///    [`Self::best_option_next_hour`], unless the pop holds a firm share
    ///    on `market`, since such a pop runs no subsistence.
    /// 3. The next step of leisure, see [`Self::leisure_step_value`].
    ///
    /// `skip` is the line being priced, left out so a line does not set its
    /// own floor from its own falling price. `factuals` supplies the
    /// processes and the grant, and `market` prices the goods. Returns the
    /// highest of those values, 0 with none.
    pub fn time_price(&self, skip: Option<usize>, factuals: &Factuals, market: Option<&Market>) -> f64 {
        self.time_price_of(skip, false, true, factuals, market)
    }

    /// # Ask Time Price
    ///
    /// The time price a labor ask on job line `index` is floored at: its
    /// [`Self::time_price`] without that line, but with no leisure step
    /// when the line's process is labor this pop works for its own firm,
    /// see [`Self::owner_labor`]. An owner's leisure is worth its owner pay,
    /// and that pay comes out of the same firm, so its leisure must not set
    /// what its firm pays for its labor; that labor goes to the firm at the
    /// market price under the firm's ceiling. `factuals` and `market` are
    /// as for [`Self::time_price`]. Returns that price.
    pub fn ask_time_price(&self, index: usize, factuals: &Factuals, market: Option<&Market>) -> f64 {
        let own = self
            .job
            .lines
            .get(index)
            .is_some_and(|line| self.owner_labor.iter().any(|(process, _)| *process == line.process));
        self.time_price_of(Some(index), false, !own, factuals, market)
    }

    /// # Labor Yield
    ///
    /// Units of output job line `index` makes per unit of time worked: its
    /// realized rate, [`Self::made_per_time`], or 1 before it has one, so a
    /// unit of labor counts as one unit of time until the line shows what
    /// its skill makes. Returns that rate, above 0.
    pub fn labor_yield(&self, index: usize) -> f64 {
        self.made_per_time
            .get(index)
            .copied()
            .flatten()
            .filter(|rate| rate.is_finite() && *rate > 0.0)
            .unwrap_or(1.0)
    }

    /// # Labor Unit Cost
    ///
    /// What one unit of the labor job line `index` makes costs this pop in
    /// time: its [`Self::ask_time_price`] over its [`Self::labor_yield`].
    /// The price is per unit of time and the yield is units per unit of
    /// time, so the cost is per unit of labor. The labor ask floor is
    /// `deal.labor_ask_floor` of it. `factuals` supplies the process.
    /// Returns it, or `None` for a line that is not labor, needs no time,
    /// or whose time has no price.
    pub fn labor_unit_cost(&self, index: usize, factuals: &Factuals, market: Option<&Market>) -> Option<f64> {
        let line = self.job.lines.get(index)?;
        let process = factuals.get_process(line.process).filter(|process| process.is_labor())?;
        if process.required_time() <= 0.0 {
            return None;
        }
        let unit = self.ask_time_price(index, factuals, market) / self.labor_yield(index);
        (unit.is_finite() && unit > 1e-12).then_some(unit)
    }

    /// # Time Price Of
    ///
    /// [`Self::time_price`], leaving out the lines that are held, see
    /// [`Self::craft_held`], when `open_only` is set. Planning prices a line's
    /// time against the uses that could take it, and a held line takes none.
    /// With `leisure` unset the leisure step is left out, see
    /// [`Self::ask_time_price`].
    fn time_price_of(
        &self, skip: Option<usize>, open_only: bool, leisure: bool, factuals: &Factuals, market: Option<&Market>,
    ) -> f64 {
        let mut best = if leisure { self.leisure_step_value(factuals) } else { 0.0 };
        for (index, line) in self.job.lines.iter().enumerate() {
            if Some(index) == skip || (open_only && self.craft_held.get(index).copied().unwrap_or(false)) {
                continue;
            }
            if let Some(process) = factuals.get_process(line.process) {
                best = best.max(self.line_per_time(index, process, factuals, market));
            }
        }
        let owner = market.is_some_and(|market| market.holds_shares(self.id));
        if !owner {
            best = best.max(self.best_option_next_hour(factuals, market));
        }
        if best.is_finite() { best.max(0.0) } else { 0.0 }
    }

    /// # Leisure Time
    ///
    /// The time this pop puts to doing nothing.
    ///
    /// It is the grant, see [`Self::time_grant`], less the time its job
    /// lines plan, its desire and haul holds, and its subsistence rate's
    /// share of the grant. It is at least one plan step,
    /// `pop.plan_step_share` of the grant, the step whose value
    /// [`Self::leisure_step_value`] prices. Returns that time, 0 with no
    /// grant.
    pub fn leisure_time(&self, factuals: &Factuals) -> f64 {
        let budget = self.time_grant(factuals);
        if budget <= 0.0 {
            return 0.0;
        }
        let work: f64 = self
            .job
            .lines
            .iter()
            .filter_map(|line| factuals.get_process(line.process).map(|process| line_time(line.target, process.required_time())))
            .sum();
        let used = work + self.held_desire_time + self.held_transport_time + self.subsistence_rate * budget;
        let step = factuals.config.pop.plan_step_share * budget;
        (budget - used).max(step).max(1e-9)
    }

    /// # Leisure Step Value
    ///
    /// What the next step of this pop's leisure is worth per unit of time.
    ///
    /// A pop with passive revenue, the owner pay it smooths into
    /// [`PopRecords::leisure_rate`], counts its leisure as worth that
    /// revenue. The day's revenue is that rate times the grant, the same
    /// smoothing [`Self::hold_back_leisure`] reads, and the next step of
    /// leisure is priced at the revenue over the time already put to
    /// leisure, [`Self::leisure_time`]. So more leisure makes the next step
    /// worth less. A pop with no passive revenue values leisure at 0.
    /// `factuals` supplies the grant. Returns that value.
    pub fn leisure_step_value(&self, factuals: &Factuals) -> f64 {
        let rate = self.records.leisure_rate;
        if !(rate.is_finite() && rate > 0.0) {
            return 0.0;
        }
        let revenue = rate * self.time_grant(factuals).max(1.0);
        let leisure = self.leisure_time(factuals);
        if leisure <= 0.0 {
            return 0.0;
        }
        revenue / leisure
    }

    /// # Produce
    ///
    /// Runs this pop's job.
    ///
    /// `factuals` supplies the processes. The lines run in order. A missing
    /// process is skipped. `Some(0)` does not run. Each line records the
    /// iterations it was asked for and the iterations it finished.
    /// Subsistence is not run. No tech is checked, see
    /// [`Self::produce_in`].
    pub fn produce(&mut self, factuals: &Factuals) {
        self.produce_in(factuals, None);
    }

    /// # Produce In
    ///
    /// [`Self::produce`], with `market_tech` the tech of the pop's market.
    /// A pop holds no tech, so with `Some` a line whose process that tech
    /// has not opened is skipped like a missing one, see
    /// [`crate::game::techtree::TechTree::is_process_open`].
    pub fn produce_in(&mut self, factuals: &Factuals, market_tech: Option<&crate::game::techtree::TechState>) {
        let lines: Vec<(usize, Option<f64>, Vec<usize>)> = self
            .job
            .lines
            .iter()
            .map(|line| (line.process, line.target, line.inputs.clone()))
            .collect();
        for (index, (process_id, target, optional)) in lines.into_iter().enumerate() {
            let Some(process) = factuals.get_process(process_id) else {
                self.record_run(index, 0.0, 0.0, 0.0);
                continue;
            };
            if market_tech.is_some_and(|tech| !factuals.tech_tree.is_process_open(process, &[tech])) {
                self.record_run(index, 0.0, 0.0, 0.0);
                continue;
            }
            // The ask is measured before the run spends inputs.
            let attempted = self.planned_iterations(process, target);
            let run_target = match target {
                Some(n) => {
                    debug_assert!(n.is_finite() && n >= 0.0);
                    if n == 0.0 {
                        self.record_run(index, 0.0, 0.0, 0.0);
                        continue;
                    }
                    Some(n)
                }
                None => None,
            };
            let inputs = self.job_inputs(process, &optional);
            let result = process.do_process(&inputs, run_target, factuals);
            self.apply_job_result(&result);
            let made = process.outputs.first().map_or(0.0, |output| {
                let change = result.changes.get(&output.good).copied().unwrap_or(0.0);
                (change + result.spent.get(&output.good).copied().unwrap_or(0.0)).max(0.0)
            });
            self.record_run(index, attempted, result.iterations, made);
        }
    }

    /// # Record Run
    ///
    /// Stores one job line's ask and its finish.
    ///
    /// `index` selects the line. `attempted` is the iterations it was asked
    /// for. `completed` is the iterations it finished. `made` is the units
    /// of its first output those runs made, see [`Self::line_made`].
    fn record_run(&mut self, index: usize, attempted: f64, completed: f64, made: f64) {
        debug_assert!(attempted.is_finite() && attempted >= 0.0);
        debug_assert!(completed.is_finite() && completed >= 0.0);
        debug_assert!(made.is_finite() && made >= 0.0);
        self.job.lines[index].attempted = attempted;
        self.job.lines[index].completed = completed;
        self.line_made[index] = made;
    }

    /// # Job Inputs
    ///
    /// On-hand quantity for the inputs one job line may draw.
    ///
    /// A required input is included when its `quantity` is positive. An
    /// optional input is included only when `optional` lists it and that
    /// quantity is positive. Each member of a bucket slot is included the
    /// same way, and an optional bucket is listed when any member is. Any
    /// other good is left out.
    fn job_inputs(&self, process: &Process, optional: &[usize]) -> HashMap<usize, f64> {
        let mut inputs = HashMap::new();
        for input in &process.inputs {
            let listed = !input.is_optional() || input.members().iter().any(|good| optional.contains(good));
            if !listed {
                continue;
            }
            for &good in input.members() {
                let quantity = self
                    .property
                    .get(&good)
                    .map(|row| {
                        debug_assert!(row.quantity.is_finite() && row.quantity >= 0.0);
                        row.quantity
                    })
                    .unwrap_or(0.0);
                if quantity > 0.0 {
                    inputs.insert(good, quantity);
                }
            }
        }
        inputs
    }

    /// # Apply Job Result
    ///
    /// Writes one process result onto this pop's property.
    ///
    /// Units destroyed are removed from `quantity` and added to `spent`.
    /// Capital leaves `quantity` and is added to `used`. Aged units go
    /// before fresh. `reserved` falls by the units that left. Units put
    /// out go through [`Self::add_made`]. Effects are stored on this pop.
    fn apply_job_result(&mut self, result: &ProcessResult) {
        let mut goods = Vec::new();
        for good in result
            .changes
            .keys()
            .chain(result.spent.keys())
            .chain(result.used_inputs.keys())
        {
            if !goods.contains(good) {
                goods.push(*good);
            }
        }
        for good in goods {
            let change = result.changes.get(&good).copied().unwrap_or(0.0);
            let spent = result.spent.get(&good).copied().unwrap_or(0.0);
            let used = result.used_inputs.get(&good).copied().unwrap_or(0.0);
            debug_assert!(change.is_finite() && spent.is_finite() && used.is_finite());
            debug_assert!(spent >= 0.0 && used >= 0.0);
            // `changes` nets output against destruction. Putting the output
            // back on its own means only the gross destruction is removed.
            let made = change + spent;
            debug_assert!(made >= 0.0);
            let removed = spent + used;
            if removed == 0.0 && made <= 0.0 {
                continue;
            }
            {
                let row = self.property.entry(good).or_default();
                // Rounding can put the take a few ulps over the stack.
                let (spent, used) = fit_removal(spent, used, row.quantity);
                let removed = spent + used;
                row.spend_aged_first(removed);
                if spent > 0.0 {
                    row.quantity -= spent;
                    row.spent += spent;
                }
                if used > 0.0 {
                    row.quantity -= used;
                    row.used += used;
                }
                if removed > 0.0 {
                    row.reserved = (row.reserved - removed).max(0.0);
                }
            }
            if made > 0.0 {
                self.add_made(good, made);
            }
        }
        // Wrap up by recording process effects.
        for effect in &result.effects {
            self.stored_effects.push((*effect).into());
        }
    }

    /// # Consume
    ///
    /// Satisfies this pop's desires from goods on hand.
    ///
    /// `factuals` supplies the goods. The tiers are walked by
    /// [`Self::fill_tiers`], and each good taken goes through
    /// [`Self::take_for_desire`]. Effects other steps spend are then stored
    /// by [`Self::record_desire_effects`]. Then the
    /// [`Factuals::land_use`] good the pop holds is consumed and added to
    /// Land-use is left in property; [`Self::run_subsistence`] spends it directly.
    pub fn consume(&mut self, factuals: &Factuals) {
        self.consume_at(factuals, None);
    }

    /// # Consume At
    ///
    /// [`Self::consume`] with the goods priced at `market`.
    ///
    /// Each desire eats the share of each good that shopping aimed at, see
    /// [`Self::fill_tier`], so the prices that set what a pop bought set what
    /// it eats. A missing market prices every good at 1. The desire hold and
    /// cover the day's shop stored are cleared once the pop has eaten, so
    /// the next morning starts without them.
    pub fn consume_at(&mut self, factuals: &Factuals, market: Option<&Market>) {
        self.fill_tiers(factuals, DesireFill::Take, market);
        self.desire_hold.clear();
        self.desire_cover.clear();
        self.record_desire_effects();
        // Land-use is spent directly by run_subsistence; no special rental counter.
    }

    /// # Record Desire Effects
    ///
    /// Stores the desire effects growth, decay, and resource harvest spend.
    ///
    /// The tier index is the desire's tier. Levels met are
    /// [`Desire::tiers_satisfied`].
    /// [`crate::game::effects::DesireEffect::to_pop_effect`] decides the
    /// stored magnitude. Satisfaction and sentiment stay on the desire.
    /// A desire with no effects is skipped.
    fn record_desire_effects(&mut self) {
        let mut recorded = Vec::new();
        for (tier, desires) in self.desires.iter().enumerate() {
            for desire in desires {
                if desire.effect.is_empty() {
                    continue;
                }
                debug_assert!(desire.amount.is_finite() && desire.amount > 0.0);
                let tiers = desire.tiers_satisfied();
                for effect in &desire.effect {
                    if matches!(
                        effect,
                        DesireEffect::Satisfaction(..)
                            | DesireEffect::SentimentFlat(..)
                            | DesireEffect::SentimentRelative(..)
                    ) {
                        continue;
                    }
                    if let Some(effect) = effect.to_pop_effect(tier, tiers) {
                        recorded.push(effect);
                    }
                }
            }
        }
        self.stored_effects.extend(recorded);
    }

    /// # Is Level Met
    ///
    /// Whether every desire in `tier` covers this level.
    ///
    /// `level` starts at 1. A missing or empty tier is met. Satisfaction
    /// must reach the desire's amount times `level`, within
    /// [`LEVEL_TOLERANCE`], so a level short by rounding dust still lets the
    /// next tier be eaten.
    fn is_level_met(&self, tier: usize, level: f64) -> bool {
        let Some(desires) = self.desires.get(tier) else {
            return true;
        };
        desires.iter().all(|desire| {
            debug_assert!(desire.amount.is_finite() && desire.amount > 0.0);
            debug_assert!(desire.satisfaction.is_finite() && desire.satisfaction >= 0.0);
            desire.satisfaction + LEVEL_TOLERANCE >= desire.amount * level
        })
    }

    /// # Take For Desire
    ///
    /// Removes up to `want` of `good` for one desire target.
    ///
    /// `kind` decides the ledger. Consume records `consumed` and adds that
    /// good's decay results. Use records `used`. Aged units go first.
    /// `reserved` falls by the units that left. Returns the units taken.
    /// Nothing on hand takes nothing.
    fn take_for_desire(
        &mut self,
        factuals: &Factuals,
        good: usize,
        want: f64,
        kind: DesireTargetType,
    ) -> f64 {
        debug_assert!(want.is_finite() && want > 0.0);
        let take = {
            let Some(row) = self.property.get_mut(&good) else {
                return 0.0;
            };
            let take = want.min(row.quantity);
            if take <= 0.0 {
                return 0.0;
            }
            row.spend_aged_first(take);
            row.quantity -= take;
            match kind {
                DesireTargetType::Consume => row.consumed += take,
                DesireTargetType::Use => row.used += take,
            }
            row.reserved = (row.reserved - take).max(0.0);
            take
        };
        if matches!(kind, DesireTargetType::Consume) {
            self.add_consumed_byproducts(factuals, good, take);
        }
        take
    }

    /// # Add Consumed Byproducts
    ///
    /// Adds the decay results of consuming `amount` of `good`.
    ///
    /// `factuals` supplies the good. Each result is `amount` times its
    /// rate, added to `quantity`. A missing good adds nothing. A result
    /// that is not positive is skipped.
    fn add_consumed_byproducts(&mut self, factuals: &Factuals, good: usize, amount: f64) {
        let Some(kind) = factuals.get_good(good) else {
            return;
        };
        let gains: Vec<(usize, f64)> = kind
            .decay_result
            .iter()
            .filter(|(_, rate)| {
                debug_assert!(rate.is_finite() && **rate >= 0.0);
                **rate > 0.0
            })
            .map(|(&id, &rate)| (id, amount * rate))
            .collect();
        for (id, gain) in gains {
            self.property.entry(id).or_default().quantity += gain;
        }
    }

    /// # Apply Demographic Changes
    ///
    /// Updates this pop's desires from their demographic desires.
    ///
    /// `factuals` supplies the species and culture desires. Each desire
    /// looks up its source. A missing source is left as it is. Size writes
    /// `amount` as the demographic amount times this pop's scale for the
    /// demographic scalar. A bucket whose goods differ, in order, is
    /// replaced by the demographic bucket. Satisfaction and the other
    /// fields stay.
    pub fn apply_demographic_changes(&mut self, factuals: &Factuals) {
        // Read the demographic desires first. The pop is written after.
        let mut edits = Vec::new();
        for (tier_index, tier) in self.desires.iter().enumerate() {
            for (desire_index, desire) in tier.iter().enumerate() {
                let Some(demo) = factuals.source_demo_desire(desire) else {
                    continue;
                };
                let amount = demo.amount * self.get_scaling_factor(demo.scalar);
                let same_goods = desire.target.len() == demo.bucket.len()
                    && desire
                        .target
                        .iter()
                        .zip(&demo.bucket)
                        .all(|(current, updated)| current.good == updated.good);
                if desire.amount != amount || !same_goods {
                    let bucket = (!same_goods).then(|| demo.bucket.clone());
                    edits.push((tier_index, desire_index, amount, bucket));
                }
            }
        }
        for (tier_index, desire_index, amount, bucket) in edits {
            let desire = &mut self.desires[tier_index][desire_index];
            desire.amount = amount;
            if let Some(bucket) = bucket {
                desire.target = bucket;
            }
        }
    }

    /// # Growth Phase
    ///
    /// Births and deaths for this pop.
    ///
    /// `factuals` supplies species, culture, config, and birth sentiment.
    /// A household count under 1 is left for the prune. Otherwise the annual
    /// bundle starts at [`Factuals::get_demographic_rates`]. Stored birth and
    /// mortality effects are added to that bundle and removed. Other stored
    /// effects stay. Births per woman are then scaled by this pop's sentiment.
    /// [`Household::update`] applies the bundle for
    /// [`crate::game::config::PopConfig::turn_length`].
    /// The population before that update is stored for [`Self::rescale`],
    /// and the change in households is stored in
    /// [`PopRecords::growth_households`]. The cap is a later step.
    pub fn growth_phase(&mut self, factuals: &Factuals) {
        self.records.growth_households = 0.0;
        if self.demographics.household.count < 1.0 {
            return;
        }
        let households_before = self.demographics.household.count;
        // Plans and desire amounts still match this size.
        self.pre_growth_population = self.demographics.total_population();
        let mut rates = factuals.get_demographic_rates(self.demographics);
        self.stored_effects.retain(|effect| match *effect {
            PopEffect::Birthrate(rate) => {
                rates.birth_per_woman += rate;
                false
            }
            PopEffect::Mortality(target, rate) => {
                rates.apply_mortality(target, rate);
                false
            }
            _ => true,
        });
        let mood = factuals.birth_sentiment(self.demographics);
        rates.birth_per_woman *= mood.multiplier(
            self.sentiment.hope(),
            self.sentiment.happiness(),
            self.sentiment.fear(),
            self.sentiment.anger(),
        );
        let turn_length = factuals.config.pop.turn_length;
        self.demographics.household.update(&rates, turn_length, &factuals.config.pop);
        self.records.growth_households = self.demographics.household.count - households_before;
    }

    /// # Rescale
    ///
    /// Brings this pop's plans and desire amounts to its current population.
    ///
    /// The ratio is the current people divided by [`Self::pre_growth_population`].
    /// Each set plan target and each desire amount is multiplied by that ratio.
    /// An open plan stays open. Satisfaction and the goods in each bucket stay.
    /// The stored population becomes the current one. [`Self::planning`] then
    /// fits those targets to whole steps of the labor grant.
    pub fn rescale(&mut self) {
        let new_pop = self.demographics.total_population();
        let old_pop = self.pre_growth_population;
        debug_assert!(old_pop.is_finite() && old_pop > 0.0);
        debug_assert!(new_pop.is_finite() && new_pop >= 0.0);
        let ratio = new_pop / old_pop;
        if ratio != 1.0 {
            for line in &mut self.job.lines {
                if let Some(target) = line.target.as_mut() {
                    debug_assert!(target.is_finite() && *target >= 0.0);
                    *target *= ratio;
                }
            }
            for tier in &mut self.desires {
                for desire in tier {
                    debug_assert!(desire.amount.is_finite() && desire.amount >= 0.0);
                    desire.amount *= ratio;
                }
            }
        }
        self.pre_growth_population = new_pop;
    }

    /// # Record Keeping
    ///
    /// Stores this pop's satisfaction and clears the day's flow counters.
    ///
    /// Satisfaction is the sum across every desire. A pop with no desires
    /// stores infinity. The time row's `consumed` is copied to
    /// [`Self::time_consumed`] before the counters clear. A day with no
    /// time row stores 0. `produced`, `consumed`, `spent`, `lost`,
    /// `reserved`, `fresh`, and `subsisted` return to 0. `sold` stays.
    /// Quantity stays.
    pub fn record_keeping(&mut self) {
        let mut satisfaction = 0.0;
        let mut any = false;
        for tier in &self.desires {
            for desire in tier {
                any = true;
                debug_assert!(desire.satisfaction.is_finite() && desire.satisfaction >= 0.0);
                satisfaction += desire.satisfaction;
            }
        }
        self.records.satisfaction = if any { satisfaction } else { f64::INFINITY };
        // Planning runs after this clear, so the time it needs has to outlive the row.
        self.time_consumed = self.property.get(&TIME).map(|row| row.consumed).unwrap_or(0.0);
        self.last_consumed.clear();
        self.last_spent.clear();
        self.last_subsisted.clear();
        for (&good, row) in &self.property {
            if row.consumed > 0.0 {
                self.last_consumed.insert(good, row.consumed);
            }
            if row.spent > 0.0 {
                self.last_spent.insert(good, row.spent);
            }
            if row.subsisted > 0.0 {
                self.last_subsisted.insert(good, row.subsisted);
            }
        }
        for row in self.property.values_mut() {
            row.produced = 0.0;
            row.consumed = 0.0;
            row.spent = 0.0;
            row.lost = 0.0;
            row.reserved = 0.0;
            row.fresh = 0.0;
            row.subsisted = 0.0;
        }
    }

    /// # Review Offers
    ///
    /// Adds the last market day's offers and sales to each good's window,
    /// and rescales a good whose window is full.
    ///
    /// `config` supplies the `pop.offer_*` keys. Call it before
    /// [`Self::clear_sold`], while `sold` holds the last day's sales. A good
    /// offered on that day adds its units offered and the units its row
    /// sold. Once the window holds `offer_window_days` days, it is judged and
    /// emptied. A window that sold less than `offer_sold_share` of what it
    /// offered multiplies the scale by `offer_cut`, down to
    /// `offer_scale_min`. Any other full window divides the scale by
    /// `offer_cut`, up to 1. A record back at 1 with an empty window is
    /// dropped.
    pub(crate) fn review_offers(&mut self, config: &crate::game::config::PopConfig) {
        let window = config.offer_window_days as usize;
        for (good, record) in self.offer_records.iter_mut() {
            let sold = self.property.get(good).map_or(0.0, |row| row.sold);
            if record.last_offered <= 0.0 && sold <= 0.0 {
                record.last_offered = 0.0;
                continue;
            }
            record.days.push((record.last_offered, sold));
            record.last_offered = 0.0;
            if record.days.len() < window {
                continue;
            }
            let offered: f64 = record.days.iter().map(|day| day.0).sum();
            let sold: f64 = record.days.iter().map(|day| day.1).sum();
            record.scale = if sold + 1e-9 < config.offer_sold_share * offered {
                (record.scale * config.offer_cut).max(config.offer_scale_min)
            } else {
                (record.scale / config.offer_cut).min(1.0)
            };
            record.days.clear();
        }
        self.offer_records
            .retain(|_, record| record.scale < 1.0 || !record.days.is_empty());
    }

    /// # Scale Offers
    ///
    /// Shrinks this pop's offers by each good's scale and records them.
    ///
    /// `offers` are the offers from [`Self::split_goods_sale_reserve`].
    /// `exempt` lists goods that are always offered whole and never
    /// recorded. Every other offer of this pop is multiplied by its good's
    /// [`OfferRecord::scale`], 1 when the good has no record, and the result
    /// is stored as [`OfferRecord::last_offered`]. Offers from other actors
    /// are left alone.
    pub(crate) fn scale_offers(&mut self, offers: &mut [SellOffer], exempt: &[usize]) {
        for record in self.offer_records.values_mut() {
            record.last_offered = 0.0;
        }
        for offer in offers.iter_mut() {
            if offer.seller != Actor::Pop(self.id) {
                continue;
            }
            let record = self.offer_records.entry(offer.good).or_default();
            if !exempt.contains(&offer.good) {
                offer.amount *= record.scale;
            }
            record.last_offered = offer.amount;
        }
    }

    /// # Clear Sold
    ///
    /// Sets every property row's `sold` back to 0.
    ///
    /// The market day calls this before subsistence and shopping.
    /// [`plan_votes`] has already read the previous day's sales.
    pub(crate) fn clear_sold(&mut self) {
        self.day_sought.clear();
        self.day_bought.clear();
        for row in self.property.values_mut() {
            row.sold = 0.0;
        }
    }

    /// # Note Sought
    ///
    /// Adds `amount` to today's bid for `good`.
    pub(crate) fn note_sought(&mut self, good: usize, amount: f64) {
        if amount > 0.0 {
            *self.day_sought.entry(good).or_insert(0.0) += amount;
        }
    }

    /// # Note Bought
    ///
    /// Adds `amount` to today's purchases of `good`.
    pub(crate) fn note_bought(&mut self, good: usize, amount: f64) {
        if amount > 0.0 {
            *self.day_bought.entry(good).or_insert(0.0) += amount;
        }
    }

    /// # Decay Goods
    ///
    /// End-of-day decay for this pop's stock.
    ///
    /// `factuals` supplies each good. `used` returns to `quantity`, less
    /// the good's [`crate::game::good::Good::working_decay`] of it, its wear,
    /// or its decay rate when it has no wear, and none for an Exposure good
    /// with no wear. Then the aging part of
    /// `quantity` that was not used today decays by the good's rate, so a
    /// used unit wears and does not also rot. [`PopPRow::fresh`]
    /// stays. [`GoodTag::Exposure`] skips decay while the good is owned.
    /// Byproducts are credited into `quantity`. [`PopPRow::lost`] is the
    /// units that wore or rotted. A stored [`PopEffect::BonusGood`] is added after
    /// the rot and removed. Other stored effects stay.
    pub fn decay_goods(&mut self, factuals: &Factuals) {
        let mut gains: HashMap<usize, f64> = HashMap::new();
        for (&good_id, row) in self.property.iter_mut() {
            debug_assert!(row.used.is_finite() && row.used >= 0.0);
            let good = factuals.find_good(good_id);
            // Units used today wear instead of rotting.
            let worn = row.used * good.working_decay();
            let returned = row.used - worn;
            if row.used > 0.0 {
                row.quantity += returned;
                row.used = 0.0;
            }

            debug_assert!(row.quantity.is_finite() && row.quantity >= 0.0);
            row.keep_fresh_inside();
            debug_assert!(row.fresh.is_finite() && row.fresh >= 0.0);
            debug_assert!(row.fresh <= row.quantity);
            let exposure = good.tags.contains(&GoodTag::Exposure);
            // Fresh stock stays whole. Only the older pile rots.
            let fresh = row.fresh;
            let aging = (row.quantity - fresh - returned).max(0.0);
            debug_assert!(good.decay_rate.is_finite() && good.decay_rate >= 0.0);
            let mut lost = worn;
            if !exposure && good.decay_rate > 0.0 && aging > 0.0 {
                let rotted = aging * good.decay_rate;
                row.quantity -= rotted;
                lost += rotted;
            }
            if lost > 0.0 {
                for (&byproduct, &ratio) in &good.decay_result {
                    debug_assert!(ratio.is_finite() && ratio >= 0.0);
                    if ratio > 0.0 && lost > 0.0 {
                        *gains.entry(byproduct).or_insert(0.0) += lost * ratio;
                    }
                }
            }
            row.lost = lost;
        }

        for (good_id, amount) in gains {
            if amount == 0.0 {
                continue;
            }
            self.property.entry(good_id).or_default().quantity += amount;
        }

        // Bonus goods arrive after the rot, so this night does not take them.
        self.stored_effects.retain(|effect| match *effect {
            PopEffect::BonusGood { good, amount } => {
                debug_assert!(amount.is_finite() && amount >= 0.0);
                self.property.entry(good).or_default().quantity += amount;
                false
            }
            _ => true,
        });
    }

    /// # Decay Desires
    ///
    /// Decays satisfaction on every desire.
    ///
    /// Each desire keeps `satisfaction * (1.0 - decay)`. A decay of 0 keeps
    /// satisfaction. A decay of 1 clears it. Amount and the bucket stay.
    pub fn decay_desires(&mut self) {
        for tier in &mut self.desires {
            for desire in tier {
                debug_assert!(desire.decay.is_finite() && (0.0..=1.0).contains(&desire.decay));
                debug_assert!(desire.satisfaction.is_finite() && desire.satisfaction >= 0.0);
                desire.satisfaction *= 1.0 - desire.decay;
            }
        }
    }

    /// # Update Sentiments
    ///
    /// Moves this pop's mood from today's satisfaction, wealth, and living.
    ///
    /// `market` prices wealth. A missing market prices every good at 1.
    /// `untradeable` lists the goods wealth leaves out, see
    /// [`Self::wealth_per_household`].
    /// Desire sentiment arms are read from each desire. Stored sentiment
    /// arms are applied and removed. Other stored effects stay.
    /// [`Self::push_living_mods`] then adds the tier, wealth, and living
    /// flats, and [`Self::push_contentment_pull`] moves each other emotion
    /// toward contentment. The list is applied together through
    /// [`Sentiment::apply_mods_simultaniously`]. An empty list leaves the
    /// sentiment. Today's living is recorded after that.
    pub fn update_sentiments(&mut self, market: Option<&Market>, untradeable: &[usize]) {
        let mut mods = Vec::new();
        // Desire arms, from the satisfaction consume wrote.
        for tier in &self.desires {
            for desire in tier {
                let sat = desire.tiers_satisfied();
                if !sat.is_finite() {
                    continue;
                }
                for effect in &desire.effect {
                    match *effect {
                        DesireEffect::SentimentFlat(kind, _, _) => {
                            mods.push(SentimentMod::Flat {
                                kind,
                                delta: effect.signed_strength(sat),
                            });
                        }
                        DesireEffect::SentimentRelative(kind, _, _) => {
                            mods.push(SentimentMod::Relative {
                                kind,
                                relative: effect.signed_strength(sat),
                            });
                        }
                        _ => {}
                    }
                }
            }
        }
        // Stored arms are spent here. Other same-day effects stay.
        self.stored_effects.retain(|effect| match *effect {
            PopEffect::SentimentFlat { kind, delta } => {
                mods.push(SentimentMod::Flat { kind, delta });
                false
            }
            PopEffect::SentimentRelative { kind, relative } => {
                mods.push(SentimentMod::Relative { kind, relative });
                false
            }
            _ => true,
        });
        self.push_living_mods(market, untradeable, &mut mods);
        self.push_contentment_pull(&mut mods);
        if !mods.is_empty() {
            self.sentiment.apply_mods_simultaniously(mods);
        }
        self.record_sol();
    }

    /// # Standard of Living
    ///
    /// The sum [`Self::calculate_sol`] records, without removing stored
    /// satisfaction or writing the record.
    ///
    /// No desires returns `+inf`. Otherwise each desire adds its tiers
    /// satisfied and its bonus satisfaction, then each stored
    /// [`PopEffect::Satisfaction`] amount is added. Returns that sum.
    pub(crate) fn standard_of_living(&self) -> f64 {
        if self.desires.iter().all(|tier| tier.is_empty()) {
            return f64::INFINITY;
        }
        let mut sum = 0.0;
        for tier in &self.desires {
            for desire in tier {
                sum += desire.tiers_satisfied();
                sum += desire.get_bonus_satisfaction();
            }
        }
        for effect in &self.stored_effects {
            if let PopEffect::Satisfaction { amount, .. } = *effect {
                sum += amount;
            }
        }
        sum
    }

    /// # Basic Living Potential
    ///
    /// The standard of living full basic needs would add.
    ///
    /// Each basic desire adds one full level and the bonus satisfaction
    /// [`Desire::get_bonus_satisfaction`] would add at that level. A desire
    /// with no positive finite amount is skipped. Common and luxury desires
    /// are not included. No basic desires returns 0. Returns that sum.
    fn basic_living_potential(&self) -> f64 {
        let Some(basic) = self.desires.first() else {
            return 0.0;
        };
        let mut sum = 0.0;
        for desire in basic {
            if !(desire.amount.is_finite() && desire.amount > 0.0) {
                continue;
            }
            // Satisfaction equal to the amount is one full level.
            let mut full = desire.clone();
            full.satisfaction = full.amount;
            if let Some(met) = full.levels_met() {
                sum += met;
            }
        }
        sum
    }

    /// # Recorded Living
    ///
    /// The latest standard of living [`Self::update_sentiments`] stored.
    ///
    /// No sample yet is `None`. Returns that reading.
    pub fn recorded_living(&self) -> Option<f64> {
        self.sol_samples.back().copied()
    }

    /// # Wealth per Household
    ///
    /// Holding value of what this pop still has, divided by its household count.
    ///
    /// `market` prices each unit through [`market_price`]. Time is the day's
    /// labor and is left out, and so is every good in `untradeable`, such as
    /// a skill: it cannot be sold, so it is not wealth the pop can spend.
    /// Property quantity and [`Self::savings`] both count. A household count at or below 0, or a non-finite result,
    /// returns 0.
    pub(crate) fn wealth_per_household(&self, market: Option<&Market>, untradeable: &[usize]) -> f64 {
        let households = self.demographics.household.count;
        if households <= 0.0 {
            return 0.0;
        }
        let mut value = 0.0;
        for (&good, row) in &self.property {
            if good == TIME || row.quantity == 0.0 || untradeable.contains(&good) {
                continue;
            }
            value += row.quantity * market_price(market, good);
        }
        for (&good, &qty) in &self.savings {
            if good == TIME || qty == 0.0 || untradeable.contains(&good) {
                continue;
            }
            value += qty * market_price(market, good);
        }
        let per = value / households;
        if per.is_finite() { per } else { 0.0 }
    }

    /// # Tier Met
    ///
    /// Mean levels met on `tier`, plus stored satisfaction for that tier.
    ///
    /// Each desire adds its [`Desire::levels_met`]. A non-finite desire is
    /// skipped. [`Self::stored_satisfaction`] on this tier is added once,
    /// after the mean. No desires and no stored satisfaction returns 0.
    fn tier_met(&self, tier: usize) -> f64 {
        let mut sum = 0.0;
        let mut count = 0.0;
        if let Some(desires) = self.desires.get(tier) {
            for met in desires.iter().filter_map(Desire::levels_met) {
                sum += met;
                count += 1.0;
            }
        }
        let mean = if count > 0.0 { sum / count } else { 0.0 };
        mean + self.stored_satisfaction(tier)
    }

    /// # Basic Unmet
    ///
    /// Mean shortfall of the basic desires, reduced by stored basic satisfaction.
    ///
    /// Each desire's shortfall is how far its [`Desire::levels_met`] sits
    /// below one full level, and not below 0. A non-finite desire is skipped.
    /// One desire met past one level does not fill another desire's gap. The
    /// mean of those shortfalls is then reduced by
    /// [`Self::stored_satisfaction`] on tier 0, and not below 0. No basic
    /// desires returns 0.
    fn basic_unmet(&self) -> f64 {
        let Some(desires) = self.desires.get(0) else {
            return 0.0;
        };
        let mut shortfall = 0.0;
        let mut count = 0.0;
        for met in desires.iter().filter_map(Desire::levels_met) {
            shortfall += (1.0 - met).max(0.0);
            count += 1.0;
        }
        if count == 0.0 {
            return 0.0;
        }
        (shortfall / count - self.stored_satisfaction(0)).max(0.0)
    }

    /// # Stored Satisfaction
    ///
    /// Stored [`PopEffect::Satisfaction`] on `tier`.
    ///
    /// A non-finite amount is skipped. The effects stay stored. Returns the
    /// sum, or 0 with none.
    fn stored_satisfaction(&self, tier: usize) -> f64 {
        let mut stored = 0.0;
        for effect in &self.stored_effects {
            if let PopEffect::Satisfaction {
                tier: effect_tier,
                amount,
            } = *effect
            {
                if effect_tier == tier && amount.is_finite() {
                    stored += amount;
                }
            }
        }
        stored
    }

    /// # Push Living Mods
    ///
    /// Appends the tier, wealth, and living-shift flats to `mods`.
    ///
    /// Unmet basic needs move [`BASIC_UNMET_SENTIMENT`] per full share into
    /// anger and the same share into fear. Common satisfaction moves
    /// [`COMMON_SENTIMENT`] per full share into contentment, including a
    /// share above one. Luxury levels move [`LUXURY_SENTIMENT`] per level
    /// into hope and the same share into happiness, and further levels keep
    /// counting. Wealth per household moves [`WEALTH_SENTIMENT`] per point
    /// into hope when positive and fear when negative. A rise in living
    /// since its recent average moves [`SOL_CHANGE_SENTIMENT`] per point
    /// into hope and the same share into happiness. A fall moves that share
    /// into anger and the same share into fear. A zero level adds nothing.
    fn push_living_mods(&self, market: Option<&Market>, untradeable: &[usize], mods: &mut Vec<SentimentMod>) {
        let basic = self.basic_unmet();
        if basic > 0.0 {
            let delta = basic * BASIC_UNMET_SENTIMENT;
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Anger,
                delta,
            });
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Fear,
                delta,
            });
        }
        let common = self.tier_met(1);
        if common > 0.0 {
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Contentment,
                delta: common * COMMON_SENTIMENT,
            });
        }
        let luxury = self.tier_met(2);
        if luxury > 0.0 {
            let delta = luxury * LUXURY_SENTIMENT;
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Hope,
                delta,
            });
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Happiness,
                delta,
            });
        }
        let wealth = self.wealth_per_household(market, untradeable);
        if wealth != 0.0 {
            let delta = wealth * WEALTH_SENTIMENT;
            if delta > 0.0 {
                mods.push(SentimentMod::Flat {
                    kind: SentimentKind::Hope,
                    delta,
                });
            } else if delta < 0.0 {
                mods.push(SentimentMod::Flat {
                    kind: SentimentKind::Fear,
                    delta: -delta,
                });
            }
        }
        let shift = self.sol_shift();
        if shift > 0.0 {
            let delta = shift * SOL_CHANGE_SENTIMENT;
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Hope,
                delta,
            });
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Happiness,
                delta,
            });
        } else if shift < 0.0 {
            let delta = -shift * SOL_CHANGE_SENTIMENT;
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Anger,
                delta,
            });
            mods.push(SentimentMod::Flat {
                kind: SentimentKind::Fear,
                delta,
            });
        }
    }

    /// # Push Contentment Pull
    ///
    /// Appends a transfer into contentment for each other emotion.
    ///
    /// The amount is that emotion's current share times [`CONTENTMENT_PULL`].
    /// A zero share adds nothing.
    fn push_contentment_pull(&self, mods: &mut Vec<SentimentMod>) {
        for kind in [
            SentimentKind::Happiness,
            SentimentKind::Anger,
            SentimentKind::Fear,
            SentimentKind::Hope,
        ] {
            let share = self.sentiment.get(kind);
            if share > 0.0 {
                mods.push(SentimentMod::Transfer {
                    from: kind,
                    to: SentimentKind::Contentment,
                    amount: share * CONTENTMENT_PULL,
                });
            }
        }
    }

    /// # Standard of Living Shift
    ///
    /// Today's living minus the mean of the recent samples.
    ///
    /// The samples are earlier days only. No samples, or a non-finite
    /// living, returns 0.
    fn sol_shift(&self) -> f64 {
        let today = self.standard_of_living();
        if !today.is_finite() || self.sol_samples.is_empty() {
            return 0.0;
        }
        let average = self.sol_samples.iter().sum::<f64>() / self.sol_samples.len() as f64;
        let shift = today - average;
        if shift.is_finite() { shift } else { 0.0 }
    }

    /// # Record Standard of Living
    ///
    /// Appends today's living to the samples [`Self::sol_shift`] reads.
    ///
    /// A non-finite living is left out. The list keeps the most recent
    /// [`SOL_AVERAGE_DAYS`] readings. A day under [`Self::basic_living_potential`]
    /// adds one to [`Self::days_below_basic`]. Any other day clears that count.
    fn record_sol(&mut self) {
        let today = self.standard_of_living();
        if !today.is_finite() {
            self.days_below_basic = 0;
            return;
        }
        if self.sol_samples.len() == SOL_AVERAGE_DAYS {
            self.sol_samples.pop_front();
        }
        self.sol_samples.push_back(today);
        let basic = self.basic_living_potential();
        if basic.is_finite() && today < basic {
            self.days_below_basic = self.days_below_basic.saturating_add(1);
        } else {
            self.days_below_basic = 0;
        }
    }

    /// # Calculate Standard of Living
    ///
    /// Records this pop's standard of living and drops stored satisfaction.
    ///
    /// No desires stores infinity on [`PopRecords::satisfaction`] and returns
    /// it. Stored effects stay in that case. Otherwise the sum is
    /// [`Self::standard_of_living`]. Stored satisfaction is then removed.
    /// The sum is stored on the record and returned.
    pub fn calculate_sol(&mut self) -> f64 {
        if self.desires.iter().all(|tier| tier.is_empty()) {
            self.records.satisfaction = f64::INFINITY;
            return f64::INFINITY;
        }
        let sum = self.standard_of_living();
        // Drop the stored satisfaction now that the sum includes it.
        self.stored_effects
            .retain(|effect| !matches!(effect, PopEffect::Satisfaction { .. }));
        self.records.satisfaction = sum;
        sum
    }

    /// # Review Goal
    ///
    /// Picks this pop's goal when it is idle, from its personality, see
    /// [`crate::game::personality::pick_pop_goal`]. `factuals` supplies the
    /// first good that is neither auctioned nor a share. Pops hold one goal,
    /// show it, and do not run or abandon it yet. Counts the days on it in
    /// [`Self::goal_elapsed`].
    pub fn review_goal(&mut self, factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::{pick_pop_goal, PopGoal};
        self.goal_elapsed = self.goal_elapsed.saturating_add(1);
        if !matches!(self.goal, PopGoal::Idle) { return; }
        let good = factuals.each_good().find(|g| !g.is_auctioned() && !g.is_share()).map(|g| g.id).unwrap_or(0);
        struct Seed(u64);
        impl rand::RngCore for Seed {
            fn next_u32(&mut self) -> u32 { self.next_u64() as u32 }
            fn next_u64(&mut self) -> u64 { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1); self.0 }
            fn fill_bytes(&mut self, dest: &mut [u8]) { for b in dest { *b = self.next_u64() as u8; } }
            fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand::Error> { self.fill_bytes(dest); Ok(()) }
        }
        self.goal = pick_pop_goal(&self.personality, good, &mut Seed(self.id as u64));
        self.goal_elapsed = 0;
        self.goal_span = crate::game::personality::plan_days(&self.personality);
        let _ = market;
    }

    /// # Planning
    ///
    /// Sets this pop's next subsistence rate, job targets, and [`Self::line_votes`].
    ///
    /// `factuals` supplies processes, goods, and the morning time grant.
    /// `market` prices goods. A missing market prices every good at 1.
    /// One step is `pop.plan_step_share` of the grant. Desire time aims at
    /// [`Self::time_consumed`] plus one step. Haul time aims at [`Self::transport_spent`] minus
    /// [`Self::transport_purchased`], and not below 0, plus that same share.
    /// Each hold moves toward its aim by [`rise_or_step_down`]. The two holds
    /// shrink when they ask for more than the grant. Each job line takes
    /// one step from [`plan_votes`]. Its current time is rounded to a whole
    /// number of steps of this grant first. Its votes take the pay
    /// [`Self::line_per_time`] expects as the pay that must beat the bar. A
    /// positive answer steps up and a negative answer steps down, by the
    /// whole steps [`sized_steps`] sizes to yesterday's sales and the
    /// market's unmet bids, with a step's units from [`step_units`], at most
    /// `pop.plan_max_steps`; an increase takes only the steps the grant
    /// still has. Zero holds that step. A line never takes a fraction of a
    /// step. Then each line's sales window, see [`judge_craft`], can
    /// override that answer, for crafts and labor alike. A line that makes money counts what it made as sold. A window that sold too little cuts the line
    /// by `pop.craft_cut` of its steps, at least one, and a window that
    /// sold well turns a hold or a cut into a step up unless subsistence
    /// barred it (the time-price bar). The freed time goes to subsistence. A cut can take a line
    /// to 0 steps, except in a pop that holds a firm share, which runs no
    /// subsistence and keeps at least `pop.craft_min_steps`. A line whose
    /// output is short on `market` keeps at least one step through any cut
    /// or step down. A cut line is
    /// held, see [`Self::craft_held`], and takes no step up until a window
    /// sells well or more of its output is sought than offered on
    /// `market`. That shortage releases the hold and steps the line up
    /// unless subsistence barred it. A line whose profit per time is under
    /// `pop.switch_share` of the other line's, when that line is not held and
    /// subsistence did not bar it, steps down one whole step, down to
    /// `craft_min_steps` in a pop that holds a firm share, and the other
    /// steps up one. The better-paid line is weighed first, so when either
    /// could take the step, pay decides. The two lines compare profit per time at what they
    /// sell, [`Self::line_per_time`], so a craft whose output isn't selling
    /// is weighed at its real income. Each line that made something first
    /// adds the day to its [`Self::sell_through`], weighing the day at
    /// `pop.craft_sales_weight`. A line whose output is short on `market`
    /// takes that step from a line paying up to `1 / pop.switch_share`
    /// times its profit. A line whose profit per time is under
    /// `pop.switch_share` of its bar, and whose output is not short, steps
    /// down one whole step, down to `craft_min_steps` in a pop that holds a
    /// firm share, and the time goes to leisure or subsistence. The bar is
    /// [`Self::time_price`] with that line left out: the best of the next step
    /// of leisure, the best subsistence option's next hour (a pop that holds no firm
    /// share) and the other line's pay. The same bar is what an expansion
    /// must beat, see [`plan_votes`]. Each line's bar is read before any line
    /// is planned and leaves out the line's own pay, so a line's pay today
    /// never sets its own bar. A floor, [`Self::labor_keep`] or
    /// [`Self::owner_labor`], holds whatever the bar says. Decreases run first. Holds shrink again when they and the lines
    /// ask for more than the grant, and the lines stay on their steps.
    /// A line whose process is in [`Self::labor_keep`] never ends under
    /// [`household_floor_steps`], one household's worth of the grant: no cut
    /// or step down takes it lower, and a line under it is raised to it from
    /// the free time, as far as the grant's steps allow.
    /// A line whose process is in [`Self::owner_labor`], the labor of the
    /// pop's own firms, has the same kind of floor, [`owner_floor_steps`]: at
    /// least `pop.craft_min_steps` and enough steps for a whole unit of the
    /// labor per firm that needs it a day, held to the grant.
    /// Subsistence takes the time left, except in a pop that holds a firm
    /// share on `market`, whose subsistence is 0. A line with no process is
    /// `Some(0)`. A grant of 0 clears the plan.
    pub fn planning(&mut self, factuals: &Factuals, market: Option<&Market>) {
        let budget = self.time_grant(factuals);
        self.line_votes = [PlanVotes::default(); 2];
        if budget == 0.0 {
            self.subsistence_rate = 0.0;
            self.held_desire_time = 0.0;
            self.held_transport_time = 0.0;
            for line in &mut self.job.lines {
                line.target = Some(0.0);
            }
            return;
        }
        debug_assert!(self.time_consumed.is_finite() && self.time_consumed >= 0.0);
        debug_assert!(self.transport_spent.is_finite() && self.transport_spent >= 0.0);
        self.write_auction_intent(factuals, market);
        self.review_goal(factuals, market);
        debug_assert!(self.transport_purchased.is_finite() && self.transport_purchased >= 0.0);
        let step_share = factuals.config.pop.plan_step_share;
        let max_steps = factuals.config.pop.plan_max_steps as i32;
        let step = step_share * budget;
        let spare = self.set_holds(budget, step);
        // The grant is this many whole steps. An increase cannot pass it.
        let cap = (1.0 / step_share).round() as i32;
        // A pop with no subsistence keeps some craft work through a sales cut.
        let owner = market.is_some_and(|market| market.holds_shares(self.id));
        let craft_floor = if owner {
            factuals.config.pop.craft_min_steps as i32
        } else {
            0
        };
        // Each line's bar is the time price with that line left out: the best
        // of leisure, subsistence and the other line, unless that line is held
        // and takes no time. All the bars are read
        // before any line is planned, so no line's pay today moves another's.
        let line_count = self.job.lines.len();
        let bars: Vec<f64> = (0..line_count).map(|index| self.time_price_of(Some(index), true, true, factuals, market)).collect();
        // Read each line's time before the targets are replaced.
        let mut planned = Vec::new();
        for index in 0..line_count {
            let process = self.job.lines[index].process;
            let target = self.job.lines[index].target;
            let completed = self.job.lines[index].completed;
            if let Some(plan) = self.build_line_plan(
                index, process, target, completed, factuals, market, step, max_steps, bars[index], craft_floor,
            ) {
                planned.push(plan);
            }
        }
        self.apply_switches(&mut planned, factuals.config.pop.switch_share, craft_floor);
        // Labor that does not sell at its ask floor works one step less a
        // day, and the freed time goes to subsistence, since its ask may not
        // fall further, see [`crate::game::deal::DealBook::ask_floor`].
        let balance = factuals.config.deal.fill_balance;
        for line in planned.iter_mut() {
            let labor = factuals.get_process(self.job.lines[line.index].process).is_some_and(|process| process.is_labor());
            let through = self.sell_through.get(line.index).copied().flatten();
            if labor && !line.short && through.is_some_and(|rate| rate < balance) {
                line.direction = -1;
                line.size = 1;
            }
        }
        // A keeper holds enough of its labor for what buyers recently sought,
        // never more than one household's worth.
        let household_floor = household_floor_steps(step_share, self.demographics.household.count);
        for line in planned.iter_mut() {
            let process_at = self.job.lines[line.index].process;
            if !self.labor_keep.contains(&process_at) {
                continue;
            }
            let made = self.made_per_time.get(line.index).copied().flatten();
            let demand = factuals.get_process(process_at).and_then(|process| process.outputs.first()).and_then(|output| {
                let sought = market?.goods.get(&output.good).map_or(0.0, |row| row.sought_avg);
                Some((sought, output.amount))
            });
            line.floor = match demand {
                Some((sought, amount)) => {
                    keeper_floor_steps(household_floor, factuals.config.pop.keeper_sought_share * sought, step_units(step, line.time_per, amount, made))
                }
                None => household_floor,
            };
        }
        for line in planned.iter_mut() {
            let process_at = self.job.lines[line.index].process;
            let Some(&(_, firms)) = self.owner_labor.iter().find(|(labor_at, _)| *labor_at == process_at) else {
                continue;
            };
            let Some(process) = factuals.get_process(process_at) else { continue };
            let Some(output) = process.outputs.first() else { continue };
            let unit = market.map_or(1.0, |market| buy_step(market, factuals, output.good));
            let made = self.made_per_time.get(line.index).copied().flatten();
            let own = owner_floor_steps(
                step, line.time_per, output.amount, made, f64::from(firms) * unit,
                factuals.config.pop.craft_min_steps as i32, cap,
            );
            line.floor = line.floor.max(own);
        }
        let (craft_time, spare) = Self::apply_plan_steps(
            &mut planned, cap, step, spare, budget,
            &mut self.held_desire_time, &mut self.held_transport_time,
        );
        // A missing process stays off. A planned line overwrites its target.
        for line in &mut self.job.lines {
            line.target = Some(0.0);
        }
        for line in &planned {
            let time = line.steps as f64 * step;
            let iterations = if line.time_per > 0.0 { time / line.time_per } else { time };
            self.job.lines[line.index].target = Some(iterations);
        }
        let free = (budget - spare - craft_time).max(0.0);
        self.subsistence_rate = if owner { 0.0 } else { free / budget };
    }




    /// # Apply Switches
    ///
    /// Moves a step from a weaker line to a stronger one, then cuts lines
    /// that pay far less than subsistence.
    ///
    /// `share` is the switch threshold. A short good is protected from the
    /// behind-the-other cut when it earns near the better line.
    fn apply_switches(&self, planned: &mut [LinePlan], share: f64, craft_floor: i32) {
        if share <= 0.0 {
            return;
        }
        if planned.len() == 2 {
            let order = if planned[1].earned > planned[0].earned {
                [(1, 0), (0, 1)]
            } else {
                [(0, 1), (1, 0)]
            };
            for (better, worse) in order {
                let (best, rest) = (&planned[better], &planned[worse]);
                let ahead = rest.earned < share * best.earned
                    || (best.short && best.earned >= share * rest.earned);
                let rest_floor = if rest.short { craft_floor.max(1) } else { craft_floor };
                if best.open && best.earned > 0.0 && ahead && rest.steps > rest_floor {
                    if planned[better].direction <= 0 {
                        planned[better].direction = 1;
                        planned[better].size = 1;
                    }
                    planned[worse].direction = -1;
                    planned[worse].size = 1;
                    break;
                }
            }
        }
        for line in planned.iter_mut() {
            if line.bar > 0.0 {
                if !line.short && line.value < share * line.bar && line.steps > craft_floor {
                    line.direction = -1;
                    line.size = 1;
                }
            }
        }
    }

    /// # Build Line Plan
    ///
    /// Builds one job line's plan for this day.
    ///
    /// Updates sell-through and rate windows, runs the craft judge, and
    /// returns the [`LinePlan`]. A line with an unknown process returns None.
    /// A line that makes a currency of `market` counts its coin as sold,
    /// skips the thin-bid and falling-price check, and moves one step at a
    /// time, since coin has no unmet bids to size a step against.
    fn build_line_plan(
        &mut self, index: usize, process: usize, target: Option<f64>, completed: f64, factuals: &Factuals, market: Option<&Market>,
        step: f64, max_steps: i32, bar: f64, craft_floor: i32,
    ) -> Option<LinePlan> {
        let process = factuals.get_process(process)?;
        let time_per = process.required_time();
        let steps = time_steps(line_time(target, time_per), step);
        let output = process.outputs.first();
        let made = self.line_made[index];
        let (mut sold, held) = output
            .and_then(|output| self.property.get(&output.good))
            .map_or((0.0, 0.0), |row| (row.sold, row.quantity));
        let makes_coin = output.is_some_and(|output| is_currency(market, factuals, output.good));
        if makes_coin {
            sold = made;
        }
        let weight = factuals.config.pop.craft_sales_weight;
        if made > 0.0 {
            smooth_rate(&mut self.sell_through[index], (sold / made).min(1.0), weight);
        }
        let worked = completed * time_per;
        if worked > 0.0 {
            smooth_rate(&mut self.sold_per_time[index], sold / worked, weight);
            smooth_rate(&mut self.made_per_time[index], made / worked, weight);
        }
        let pay = self.line_per_time(index, process, factuals, market);
        let votes = plan_votes(self, process, &self.job.lines[index], market, factuals, bar, Some(pay));
        self.line_votes[index] = votes;
        let short = output
            .and_then(|output| market?.goods.get(&output.good))
            .is_some_and(|row| row.short_days > 0);
        let floor = if short { craft_floor.max(1) } else { craft_floor };
        let (steps, mut direction, verdict) = judge_craft(
            &mut self.craft_window[index],
            &factuals.config.pop,
            (made, sold, held),
            votes.barred,
            (steps, votes.direction),
            floor,
        );
        match verdict {
            CraftVerdict::Cut => self.craft_held[index] = true,
            CraftVerdict::Sold => self.craft_held[index] = false,
            CraftVerdict::Open if short && self.craft_held[index] => {
                self.craft_held[index] = false;
                if !votes.barred {
                    direction = direction.max(1);
                }
            }
            CraftVerdict::Open => {}
        }
        if self.craft_held[index] && direction > 0 {
            direction = 0;
        }
        // Do not reverse the last move on this window. A line that just
        // grew ignores a cut, and a line that just shrank ignores a grow.
        // The bias clears when it blocks, so the next window can reverse
        // if the signal is still there.
        if direction != 0 && direction == -(self.line_bias[index] as i32) {
            direction = 0;
            self.line_bias[index] = 0;
        }
        // Do not grow a line into a falling price or thin unmet. A labor or
        // craft that is already covered will otherwise climb toward its share
        // of sought and overshoot, then cut, then climb again. A currency has
        // no bids to run short of, so its line skips this check.
        if direction > 0 && !makes_coin {
            if let Some(row) = output.and_then(|output| market.and_then(|market| market.goods.get(&output.good))) {
                let unmet = (row.sought - row.offered).max(0.0);
                let per_step = output.map_or(0.0, |output| {
                    step_units(step, time_per, output.amount, self.made_per_time[index])
                });
                let thin = unmet + 1e-9 < per_step * 0.5;
                let falling = row.price_trend < -0.005;
                if thin || falling {
                    direction = 0;
                }
            }
        }
        let units_per_step = output.map_or(0.0, |output| {
            step_units(step, time_per, output.amount, self.made_per_time[index])
        });
        // A currency has no unmet bids to aim at, so its line moves one step.
        let row = output.filter(|_| !makes_coin).and_then(|output| market?.goods.get(&output.good));
        let size = sized_steps(steps, direction, units_per_step, sold, row, max_steps);
        if direction != 0 && size > 0 {
            self.line_bias[index] = direction as i8;
        }
        Some(LinePlan {
            index,
            value: if process.is_labor() {
                self.line_per_time(index, process, factuals, market)
            } else {
                line_value(process, market, factuals).per_time
            },
            earned: self.line_per_time(index, process, factuals, market),
            open: !self.craft_held[index] && !votes.barred,
            short,
            steps,
            time_per,
            direction,
            size,
            floor: 0,
            bar,
        })
    }

    /// # Set Holds
    ///
    /// Updates desire and transport holds from yesterday's use plus one step.
    ///
    /// Scales both holds if their sum exceeds `budget`. Returns the spare
    /// time left after the holds.
    fn set_holds(&mut self, budget: f64, step: f64) -> f64 {
        let desire_goal = self.time_consumed + step;
        let haul = (self.transport_spent - self.transport_purchased).max(0.0);
        let transport_goal = haul + step;
        self.held_desire_time = rise_or_step_down(self.held_desire_time, desire_goal, step);
        self.held_transport_time = rise_or_step_down(self.held_transport_time, transport_goal, step);
        let mut spare = self.held_desire_time + self.held_transport_time;
        if spare > budget {
            let scale = budget / spare;
            self.held_desire_time *= scale;
            self.held_transport_time *= scale;
            spare = budget;
        }
        spare
    }

    /// # Apply Plan Steps
    ///
    /// Applies decreases then increases to `planned` and scales holds if needed.
    ///
    /// Returns the craft time used and the spare time left after holds yield.
    fn apply_plan_steps(
        planned: &mut [LinePlan], cap: i32, step: f64, mut spare: f64, budget: f64,
        held_desire: &mut f64, held_transport: &mut f64,
    ) -> (f64, f64) {
        // Decreases first so an increase can use a freed step the same day.
        for line in planned.iter_mut() {
            if line.direction < 0 {
                let keep = if line.short { line.steps.min(1) } else { 0 };
                line.steps = (line.steps - line.size).max(keep).max(line.floor.min(line.steps));
            }
        }
        // A kept labor line under its floor is raised to it first.
        let mut used_steps: i32 = planned.iter().map(|line| line.steps).sum();
        for line in planned.iter_mut() {
            if line.steps < line.floor && used_steps < cap {
                let taken = (line.floor - line.steps).min(cap - used_steps);
                line.steps += taken;
                used_steps += taken;
            }
        }
        for line in planned.iter_mut() {
            if line.direction <= 0 {
                continue;
            }
            if used_steps >= cap {
                break;
            }
            let taken = line.size.min(cap - used_steps);
            line.steps += taken;
            used_steps += taken;
        }
        let craft_time = used_steps as f64 * step;
        if spare + craft_time > budget {
            let room = (budget - craft_time).max(0.0);
            if spare > 0.0 {
                let scale = room / spare;
                *held_desire *= scale;
                *held_transport *= scale;
            }
            spare = room;
        }
        (craft_time, spare)
    }

    fn write_auction_intent(&mut self, factuals: &Factuals, market: Option<&Market>) {
        let Some(market) = market else { self.auction_intent.clear(); return; };
        let principal = market.principal();
        let goods: Vec<usize> = factuals.each_good()
            .filter(|g| g.is_auctioned() || g.is_share())
            .filter(|g| g.id != crate::game::good::SHARE_BASE)
            .map(|g| g.id)
            .collect();
        if goods.is_empty() { self.auction_intent.clear(); return; }
        let tick = factuals.config.market.price_tick;
        let horizon = factuals.config.market.auction_horizon * self.time_preference;
        let coin = principal.map(|c| self.holding(c)).unwrap_or(0.0);
        let holdings: Vec<(usize, f64)> = goods.iter().map(|&g| (g, self.holding(g))).collect();
        let prices: Vec<(usize, f64)> = goods.iter().map(|&g| (g, market.price(g))).collect();
        let target = factuals.config.market.auction_horizon * self.time_preference;
        let selling = crate::game::auction::sell_target(&holdings, &prices, target);
        self.auction_intent.clear();
        for good in goods {
            let price = market.price(good).max(tick);
            let note = self.auction_notes.get(&good);
            let daily = crate::game::auction::daily_for(market, factuals, good, note.map(|n| n.daily).unwrap_or(0.0), horizon);
            let last_bid = note.map(|n| n.bid).unwrap_or(0.0);
            let last_ask = note.map(|n| n.ask).unwrap_or(0.0);
            let held = self.holding(good);
            let can_pay = principal.map(|c| self.holding(c) + 1e-9 >= price).unwrap_or(false);
            if let Some(intent) = crate::game::auction::intent_for(
                crate::game::actor::Actor::Pop(self.id), good, price, daily, horizon, held, coin, can_pay, last_bid, last_ask, tick, selling == Some(good),
            ) {
                if let Some(b) = intent.bid { self.auction_notes.entry(good).or_default().bid = b; }
                if let Some(a) = intent.reasonable_ask { self.auction_notes.entry(good).or_default().ask = a; }
                self.auction_intent.push(intent);
            }
        }
    }

    /// # Craft And Labor
    ///
    /// Where this pop's craft line and labor line sit in its job.
    ///
    /// `factuals` supplies the processes. The craft is the first line whose
    /// process is known and is not [`Process::is_labor`], and the labor is
    /// the first line whose process is. A line with an unknown process,
    /// such as an empty one, is neither. Returns the two line indexes, each
    /// `None` when there is no such line.
    pub fn craft_and_labor(&self, factuals: &Factuals) -> (Option<usize>, Option<usize>) {
        let (mut craft, mut labor) = (None, None);
        for (index, line) in self.job.lines.iter().enumerate() {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            if process.is_labor() {
                labor = labor.or(Some(index));
            } else {
                craft = craft.or(Some(index));
            }
        }
        (craft, labor)
    }

    /// # Craft Day Books
    ///
    /// The revenue and input cost of one job line's last day.
    ///
    /// `index` is the line in [`Self::job`], `factuals` supplies its
    /// process, and `market` prices the goods, every good at 1 without one.
    /// The revenue is the units of the line's first output sold that day
    /// times its price; for a currency of `market`, see [`Market::is_currency`], the units made count as sold. The cost
    /// is the market value of the required inputs the runs it finished
    /// spent, see [`spent_input_value`]. A line with an unknown process has
    /// neither. Returns `(revenue, cost)`.
    pub fn craft_day_books(&self, index: usize, factuals: &Factuals, market: Option<&Market>) -> (f64, f64) {
        let line = &self.job.lines[index];
        let Some(process) = factuals.get_process(line.process) else {
            return (0.0, 0.0);
        };
        let revenue = process.outputs.first().map_or(0.0, |output| {
            let sold = if is_currency(market, factuals, output.good) {
                line.completed * output.amount
            } else {
                self.property.get(&output.good).map_or(0.0, |row| row.sold)
            };
            sold * market_price(market, output.good)
        });
        let cost = spent_input_value(process, market, line.completed);
        (revenue, cost)
    }

    /// # Labor To Split For
    ///
    /// The labor or craft process some of this pop's households would leave
    /// to work.
    ///
    /// `factuals` supplies the processes and `market` prices them. A pop
    /// with a firm share on `market`, or no time grant, has none. The rival
    /// is the most the households' time earns where it is:
    /// [`Self::best_option_next_hour`], or the [`Self::line_per_time`]
    /// of either job line when that is more. The candidates are the
    /// [`Process::is_labor`] and [`Process::is_craft`] processes this pop
    /// does not already run, that are not in `full`, and that `market`'s
    /// tech has opened, see
    /// [`crate::game::techtree::TechTree::is_process_open`]. A candidate's pay
    /// per time is its output at [`line_value`] times the salability of its
    /// first output on `market` (the share of what is offered that sells),
    /// less its input cost, over its required time. A process whose
    /// materials are not all offered on `market` today, see
    /// [`materials_on_offer`], cannot run and is passed over. It counts when that
    /// beats the rival and its first output has traded on `market`, or stayed
    /// short long enough, for enough days that its price is a real one:
    /// `pop.labor_trade_days` times the square of the rival over that pay,
    /// rounded up, and at least `pop.labor_trade_min_days`, of trade in a row,
    /// or a shortage pressure of that many times `market.pressure_day_share`.
    /// A rival of 0 or less needs the fewest days. A good nobody sells cannot
    /// trade, so its shortage pressure counts for it, and a craft or labor
    /// that was lost can be taken up again. Each counted candidate is scored
    /// by [`crate::game::market::selection_scores`] on its pay over the rival
    /// as its profit, its input cost a time plus the rival as its spend, its
    /// salability, its good's gap, see [`Market::demand_gap`], over one run's
    /// output, and its pressure factor. One is drawn by score squared, seeded
    /// by the pop's id. Returns that process id, or `None`.
    pub fn labor_to_split_for(
        &self, factuals: &Factuals, market: &Market, full: &HashSet<usize>,
    ) -> Option<usize> {
        if market.holds_shares(self.id) || self.time_grant(factuals) == 0.0 {
            return None;
        }
        let mut rival = self.best_option_next_hour(factuals, Some(market));
        let mut own = Vec::new();
        for (index, line) in self.job.lines.iter().enumerate() {
            if let Some(process) = factuals.get_process(line.process) {
                own.push(line.process);
                rival = rival.max(self.line_per_time(index, process, factuals, Some(market)));
            }
        }
        let days = factuals.config.pop.labor_trade_days as f64;
        let min_days = factuals.config.pop.labor_trade_min_days;
        let mut ids: Vec<usize> = factuals.processes.keys().copied().collect();
        ids.sort_unstable();
        let mut eligible: Vec<(crate::game::market::SelectTerms, usize)> = Vec::new();
        for id in ids {
            let process = &factuals.processes[&id];
            if !(process.is_labor() || process.is_craft()) || full.contains(&id) || own.contains(&id) {
                continue;
            }
            // A pop holds no tech: only what its market has unlocked.
            if !factuals.tech_tree.is_process_open(process, &[&market.tech]) {
                continue;
            }
            let row = process.outputs.first().and_then(|output| market.goods.get(&output.good));
            let sold = row.map_or(1.0, |row| row.salability.clamp(0.0, 1.0));
            let time = process.required_time();
            if time == 0.0 || !materials_on_offer(process, market) {
                continue;
            }
            let value = line_value(process, Some(market), factuals);
            let pay = (value.output * sold - value.cost) / time;
            if pay <= rival {
                continue;
            }
            let needed = if rival > 0.0 {
                ((days * (rival / pay).powi(2)).ceil() as u32).max(min_days)
            } else {
                min_days
            };
            let day_share = factuals.config.market.pressure_day_share;
            let traded = row.is_some_and(|row| {
                row.trade_days >= needed || row.shortage_pressure + 1e-9 >= needed as f64 * day_share
            });
            let uses_input = process.inputs.iter().any(|input| {
                input.good != crate::game::good::TIME && !input.is_optional()
            });
            let clear_margin = process.is_craft() && uses_input && pay > rival * 1.5;
            if traded || clear_margin {
                let output = process.outputs.first();
                let amount = output.map_or(0.0, |output| output.amount);
                let gap = output.map_or(0.0, |output| market.demand_gap(output.good, factuals.config.firm.select_want_weight));
                let terms = crate::game::market::SelectTerms {
                    profit: pay - rival,
                    spend: value.cost.max(0.0) / time + rival.max(0.0),
                    salability: sold,
                    gap_runs: if amount > 1e-9 { gap / amount } else { 0.0 },
                    pressure: crate::game::market::pressure_factor(row.map_or(0.0, |row| row.shortage_pressure), &factuals.config.market),
                };
                eligible.push((terms, id));
            }
        }
        if eligible.is_empty() {
            return None;
        }
        let terms: Vec<crate::game::market::SelectTerms> = eligible.iter().map(|row| row.0).collect();
        let scores = crate::game::market::selection_scores(&terms, factuals.config.firm.select_cap_ratio, factuals.config.firm.select_gap_runs_max);
        let weighted: Vec<(f64, usize)> = eligible
            .iter()
            .zip(scores)
            .map(|(row, score)| (crate::game::market::selection_weight(score), row.1))
            .filter(|row| row.0 > 0.0)
            .collect();
        // Seeded so a day is stable, but every scored option can win.
        let mut rng = StdRng::seed_from_u64((self.id as u64) ^ 0x51F7);
        weighted_process(&weighted, &mut rng)
    }

    /// # Line Per Time
    ///
    /// Profit per unit of time of job line `index` running `process`, at
    /// what it sells.
    ///
    /// `factuals` tells money apart and `market` prices the goods. The
    /// value is [`line_value`], with the output of a line that does not
    /// make money counted at its [`Self::sell_through`], so a line whose
    /// output isn't selling is weighed at its expected income, not all it
    /// could sell. A labor line's potential is today's price of its first
    /// output times its [`Self::made_per_time`], what its runs have made an
    /// hour with the optional inputs they drew, such as a skill. A skill
    /// has no price and its runs give it back, so it costs nothing here;
    /// what it is worth shows as that larger output. The labor line is
    /// worth the higher of that potential times its sell-through and
    /// today's price times its [`Self::sold_per_time`], the units it has
    /// been selling an hour, and never more than the potential. A currency
    /// of `market`, see [`Market::is_currency`], counts in full, since the
    /// coin made is the income. A money good the market does not take is
    /// weighed at its sales like any other output. A line with no
    /// sell-through yet, or whose output is short on `market`, counts all
    /// its output, since what it makes would sell. Returns the output less
    /// the cost, over the process's time, or 0 when it needs no time.
    pub fn line_per_time(
        &self, index: usize, process: &Process, factuals: &Factuals, market: Option<&Market>,
    ) -> f64 {
        let value = line_value(process, market, factuals);
        let money = process.outputs.first().is_some_and(|output| is_currency(market, factuals, output.good));
        if money {
            return value.per_time;
        }
        let time = process.required_time();
        if time == 0.0 {
            return 0.0;
        }
        let short = process
            .outputs
            .first()
            .and_then(|output| market?.goods.get(&output.good))
            .is_some_and(|row| row.short_days > 0);
        let through = self.sell_through.get(index).copied().flatten();
        let share = if short { 1.0 } else { through.unwrap_or(1.0) };
        let per_time = (value.output * share - value.cost) / time;
        if !process.is_labor() || through.is_none() {
            return per_time;
        }
        let Some(output) = process.outputs.first() else {
            return per_time;
        };
        let price = market_price(market, output.good);
        let potential = match self.made_per_time.get(index).copied().flatten() {
            Some(rate) => rate * price,
            None => value.per_time,
        };
        if short {
            return potential;
        }
        let selling = self.sold_per_time.get(index).copied().flatten().map_or(0.0, |rate| rate * price);
        (potential * share).max(selling).min(potential)
    }

    /// # Day Savings
    ///
    /// What one day of this pop's basic desires costs.
    ///
    /// Each basic desire of amount A with n goods gives every good
    /// satisfaction A/n. Units are that satisfaction divided by efficiency,
    /// priced by [`Market::price`]. The day is the sum. No basic desire costs
    /// 0.
    pub fn day_savings(&self, market: &Market) -> f64 {
        let Some(desires) = self.desires.first() else {
            return 0.0;
        };
        let mut cost = 0.0;
        for desire in desires {
            let goods = desire.target.len();
            if goods == 0 || desire.amount <= 0.0 {
                continue;
            }
            debug_assert!(desire.amount.is_finite());
            let share = desire.amount / goods as f64;
            for target in &desire.target {
                debug_assert!(target.efficiency.is_finite() && target.efficiency > 0.0);
                cost += share / target.efficiency * market.price(target.good);
            }
        }
        cost
    }
}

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
struct Take {
    units: f64,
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
}

impl Stock for Pop {
    fn actor(&self) -> Actor {
        Actor::Pop(self.id)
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
struct ShopCtx<'a> {
    /// Prices the goods and supplies the tender.
    market: &'a Market,
    /// Supplies processes and goods.
    factuals: &'a Factuals,
    /// Offers still open. Purchases lower them and coins paid raise them.
    offers: &'a mut Vec<SellOffer>,
    /// Where each good's and each seller's offers sit in `offers`.
    index: &'a mut OfferIndex,
    /// The subsistence options and cost prices on `market`, built once for
    /// a pop shop. A firm shop has none.
    subsistence: Option<SubsistenceCache<'a>>,
    /// Bids, completed exchanges, later listings, and payments so far.
    book: ShopBook,
    /// Draws for [`pick_seller`].
    rng: &'a mut dyn RngCore,
    /// True when the buyer filling this book is a firm.
    buyer_firm: bool,
    /// The actor filling this book. Bids land on its `day_sought`.
    buyer: Actor,
    /// Firms that can sell, listed before the firm now shopping.
    ///
    /// A pop shop passes every firm here. The firm that is shopping is in
    /// neither slice.
    firms_before: &'a mut [Firm],
    /// Firms that can sell, listed after the firm now shopping.
    firms_after: &'a mut [Firm],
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
    fn sync(&mut self, offers: &[SellOffer]) {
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
    fn of_good(&self, good: usize) -> &[usize] {
        self.by_good.get(&good).map_or(&[], |at| at.as_slice())
    }

    /// Positions of `seller`'s offers of `good`, ascending.
    fn of_seller(&self, seller: Actor, good: usize) -> &[usize] {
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
    buy_from_offers_with(pops, firms, market, factuals, offers, &mut OfferIndex::default(), rng)
}

/// [`buy_from_offers`] with the day's [`OfferIndex`] for `offers`, which
/// the firm shops before it already built.
pub(crate) fn buy_from_offers_with(
    pops: &mut [Pop], firms: &mut [Firm], market: &Market, factuals: &Factuals,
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
    shop_firm_with(firm, firms_before, firms_after, pops, market, factuals, offers, &mut OfferIndex::default(), rng)
}

/// [`shop_firm`] with the day's [`OfferIndex`] for `offers`, kept across
/// every shop of the day.
pub(crate) fn shop_firm_with(
    firm: &mut Firm, firms_before: &mut [Firm], firms_after: &mut [Firm], pops: &mut [Pop],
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
    };
    let mut claimed: HashMap<usize, f64> = HashMap::new();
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
    fold_bucket_claims(firm.production_line.iter().filter_map(|line| factuals.get_process(line.process)), &mut claimed);
    let lines: Vec<(usize, Option<f64>, Vec<usize>)> = firm
        .production_line
        .iter()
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
    let mut users: HashMap<usize, u32> = HashMap::new();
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
fn buffer_target(recipe: f64, share: f64, step: f64, lasting: bool) -> f64 {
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
fn sort_durable_first(needs: &mut [(usize, f64)], factuals: &Factuals) {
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
fn durable_runs(process: &Process, iterations: f64, held: &mut HashMap<usize, f64>) -> f64 {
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
    let take = take_for_firm(firm, pops, ctx, good, (want - from_owner).max(0.0), None);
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
fn take_for_firm(
    firm: &mut Firm, pops: &mut [Pop], ctx: &mut ShopCtx<'_>, good: usize, want: f64,
    prefer: Option<Actor>,
) -> Take {
    // The owner's own labor goes to its firm at the market price.
    let mut terms = if prefer.is_some() { None } else { firm_terms(firm, ctx, good) };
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
        let (seller, room, price) = match pick_deal(ctx, &*firm, None, good, buyer, step, prefer, terms) {
            Pick::Meet { seller, room, price } => (seller, room, price),
            Pick::Empty | Pick::PricedOut => return Take { units: got, walk: Walk::Done },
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
        {
            let row = firm
                .property
                .get_mut(&coin.currency)
                .expect("loose tender has a row");
            row.spend_aged_first(coin.units);
            row.quantity -= coin.units;
            row.reserve = (row.reserve - coin.units).max(0.0);
        }
        reduce_offer_ctx(ctx, buyer, coin.currency, coin.units);
        credit_good(pops, ctx, seller, coin.currency, coin.units, false);
        raise_offer_ctx(ctx, seller, coin.currency, coin.units);
        ctx.book.note_raised(coin.currency, coin.units);
        ctx.book.note_paid(coin.currency, coin.units);
        let seller_id = match seller { Actor::Pop(id) | Actor::Firm(id) => id, _ => 0 };
        ctx.market.events.lock().unwrap().push(crate::game::market::SimEvent::Trade {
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
fn luxury_save_days(market: &Market, config: &PopConfig, pop: usize, level: f64) -> f64 {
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
    let mut claimed: HashMap<usize, f64> = HashMap::new();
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
        let iterations = pops[buyer_at].planned_iterations(process, *target);
        if iterations <= 0.0 {
            continue;
        }
        for input in &process.inputs {
            if input.is_optional() || input.good == TIME {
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
        let iterations = pops[buyer_at].planned_iterations(process, *target);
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
    let mut splits: HashMap<usize, &'a [(usize, f64)]> = HashMap::new();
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
    let take = take_from_offers(pops, buyer_at, ctx, good, want, false, None);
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
fn desire_ranked(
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
fn desire_walk_setup(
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
fn smooth_rate(slot: &mut Option<f64>, today: f64, weight: f64) {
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
    if target <= 0.0 || savings_primary(&pops[buyer_at], market) + auction + 1e-9 >= target {
        set_effective(pops, buyer_at, market);
        return Walk::Done;
    }
    let walk = buy_durable(pops, buyer_at, ctx, target);
    park_loose(pops, buyer_at, ctx, target);
    set_effective(pops, buyer_at, market);
    if walk.is_broke() {
        return walk;
    }
    if savings_primary(&pops[buyer_at], market) + auction_savings(&pops[buyer_at], market, ctx.factuals) + 1e-9 >= target {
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
        let held = savings_primary(&pops[buyer_at], market);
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
        let held = savings_primary(&pops[buyer_at], market);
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
/// Stores [`savings_primary`] on the buyer's [`Pop::effective_savings`].
fn set_effective(pops: &mut [Pop], buyer_at: usize, market: &Market) {
    pops[buyer_at].effective_savings = savings_primary(&pops[buyer_at], market);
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
    let mut terms = pop_terms(pops, buyer_at, ctx, good);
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
        let (seller, room, price) = match pick_deal(ctx, &pops[buyer_at], below, good, buyer, step, None, terms) {
            Pick::Meet { seller, room, price } => (seller, room, price),
            Pick::Empty | Pick::PricedOut => return Take { units: got, walk: Walk::Done },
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
fn pick_seller<'o>(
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
}

/// The seller one meeting goes to.
enum Pick {
    /// Meet `seller`, which still offers `room` units on the step, at `price`.
    Meet { seller: Actor, room: f64, price: f64 },
    /// No seller offers the good.
    Empty,
    /// No ask the bid can meet is left.
    PricedOut,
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
    Some(Terms { bid, meetings: 0, priced_out: false, empty: false })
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
        return match pick_seller(mine, good, buyer, step, ctx.rng, prefer) {
            Some((seller, room)) => Pick::Meet { seller, room, price },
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
        return Pick::PricedOut;
    }
    let chosen = if terms.meetings < config.random_tries {
        let weights: Vec<f64> = choices
            .iter()
            .map(|&(_, room, ask)| {
                crate::game::deal::pick_weight(ask, price, room, config.pick_price_slope, config.pick_price_floor)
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
        // The lowest ask. The first listed breaks a tie.
        let mut best = 0;
        for (index, choice) in choices.iter().enumerate() {
            if choice.2 < choices[best].2 {
                best = index;
            }
        }
        best
    };
    terms.meetings += 1;
    let (seller, room, ask) = choices[chosen];
    let meet = crate::game::deal::meet_price(terms.bid, ask, tick);
    ctx.book.deal.note_try(at, false);
    // A bid far over the ask pays half the excess too much. The buyer takes a
    // small step down for it, see `deal.overbid_margin`.
    if price > 0.0 && (terms.bid - ask) / price > config.overbid_margin + 1e-12 {
        ctx.book.deal.note_overbid(buyer, good);
    }
    Pick::Meet { seller, room, price: meet }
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
    let mut basket = HashMap::new();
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
    let mut leaving = HashMap::new();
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
        let have = grid_down(stock.available(currency), CURRENCY_STEP);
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
fn pay_coins(
    pops: &mut [Pop], buyer_at: usize, seller: Actor, ctx: &mut ShopCtx<'_>, coins: &[Coin],
) {
    debug_assert!(seller != Actor::Pop(pops[buyer_at].id));
    let buyer = Actor::Pop(pops[buyer_at].id);
    for coin in coins {
        if coin.units <= 0.0 {
            continue;
        }
        {
            let row = pops[buyer_at]
                .property
                .get_mut(&coin.currency)
                .expect("loose tender has a row");
            row.spend_aged_first(coin.units);
            row.quantity -= coin.units;
        }
        reduce_offer_ctx(ctx, buyer, coin.currency, coin.units);
        credit_good(pops, ctx, seller, coin.currency, coin.units, false);
        raise_offer_ctx(ctx, seller, coin.currency, coin.units);
        ctx.book.note_raised(coin.currency, coin.units);
        ctx.book.note_paid(coin.currency, coin.units);
        let seller_id = match seller { Actor::Pop(id) | Actor::Firm(id) => id, _ => 0 };
        ctx.market.events.lock().unwrap().push(crate::game::market::SimEvent::Trade {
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
        Actor::Institution(_) | Actor::Nation(_) => panic!("seller is in the market"),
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
        Actor::Institution(_) | Actor::Nation(_) => panic!("seller is in the market"),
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
fn is_currency(market: Option<&Market>, factuals: &Factuals, good: usize) -> bool {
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
struct LinePlan {
    index: usize,
    /// Profit per time of the line's recipe, see [`line_value`].
    value: f64,
    /// Profit per time at what the line sells, see [`Pop::line_per_time`].
    earned: f64,
    /// Whether the line may take more time: it is not held and the bar did not hold it.
    open: bool,
    /// Whether more of the line's output is sought than offered.
    short: bool,
    /// Whole steps of the morning grant. Never a fraction of a step.
    steps: i32,
    time_per: f64,
    direction: i32,
    /// Whole steps the line moves in `direction`, from [`sized_steps`].
    size: i32,
    /// Whole steps the line never goes under, see [`Pop::labor_keep`]. 0 sets
    /// no floor.
    floor: i32,
    /// What the line's time is worth elsewhere, [`Pop::time_price`] with the
    /// line left out. Growth must beat it and a step down follows from a
    /// line that pays far less than it.
    bar: f64,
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
fn household_floor_steps(step_share: f64, households: f64) -> i32 {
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
fn keeper_floor_steps(household: i32, units: f64, per_step: f64) -> i32 {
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
fn owner_floor_steps(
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
fn step_units(step: f64, time_per: f64, amount: f64, made_per_time: Option<f64>) -> f64 {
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
fn sized_steps(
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
    let input_value = spent_input_value(process, market, line.completed);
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
fn dear_targets(desire: &Desire, factuals: &Factuals, market: &Market) -> Vec<bool> {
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
fn judge_craft(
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
enum CraftVerdict {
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

impl Pop {
    /// # Idle Shares
    ///
    /// Whether this pop's craft time and labor time are 0.
    ///
    /// `line` and `process` are the line being judged, counted once. A job
    /// line whose process is not loaded adds no time. Returns whether craft
    /// time is 0, then whether labor time is 0.
    fn idle_shares(&self, factuals: &Factuals, line: &JobLine, process: &Process) -> (bool, bool) {
        let mut craft = 0.0;
        let mut labor = 0.0;
        for existing in &self.job.lines {
            if std::ptr::eq(existing, line) {
                continue;
            }
            let Some(found) = factuals.get_process(existing.process) else {
                continue;
            };
            let time = line_time(existing.target, found.required_time());
            if found.is_labor() {
                labor += time;
            } else {
                craft += time;
            }
        }
        let mine = line_time(line.target, process.required_time());
        if process.is_labor() {
            labor += mine;
        } else {
            craft += mine;
        }
        (craft <= 0.0, labor <= 0.0)
    }
}

/// # Rise Or Step Down
///
/// Moves `held` toward `goal`.
///
/// A hold below `goal` becomes `goal`. A hold above `goal` falls by
/// `step` and not past `goal`. Returns the new hold.
fn rise_or_step_down(held: f64, goal: f64, step: f64) -> f64 {
    debug_assert!(held.is_finite() && held >= 0.0);
    debug_assert!(goal.is_finite() && goal >= 0.0);
    debug_assert!(step.is_finite() && step >= 0.0);
    if held < goal { goal } else { (held - step).max(goal) }
}

/// Output value, input cost, and profit per time of one job process.
///
/// [`line_value`] decides these. Good [`TIME`] is in none of them. `output`
/// is one iteration's non-time outputs. `cost` is [`spent_input_value`] of
/// one iteration, and a labor process counts none. `per_time` is output
/// minus cost, divided by required time. No required time is 0. The profit
/// vote reads `per_time`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineValue {
    pub output: f64,
    pub cost: f64,
    pub per_time: f64,
}

impl LineValue {
    /// # Margin Percent
    ///
    /// Percentage gain or loss of output on cost.
    ///
    /// The gain is `output` minus `cost`, over `cost`. No cost has no
    /// percentage. Returns that percent, or none.
    pub fn margin_percent(&self) -> Option<f64> {
        if self.cost > 0.0 {
            Some((self.output - self.cost) / self.cost * 100.0)
        } else {
            None
        }
    }
}

/// # Line Value
///
/// The numbers in [`LineValue`] for one job process.
///
/// `process` is the recipe. `market` prices the goods. An output
/// `factuals` lists as not for sale, such as a skill, is left out: it has
/// no buyer, so a price it carries is not income. Returns that value.
pub fn line_value(process: &Process, market: Option<&Market>, factuals: &Factuals) -> LineValue {
    let mut output = 0.0;
    for row in &process.outputs {
        if row.good == TIME || factuals.get_good(row.good).is_some_and(|good| !good.is_buyable()) {
            continue;
        }
        output += row.amount * market_price(market, row.good);
    }
    debug_assert!(output.is_finite() && output >= 0.0);
    let cost = if process.is_labor() { 0.0 } else { spent_input_value(process, market, 1.0) };
    debug_assert!(cost.is_finite() && cost >= 0.0);
    let time = process.required_time();
    let per_time = if time == 0.0 { 0.0 } else { (output - cost) / time };
    debug_assert!(per_time.is_finite());
    LineValue { output, cost, per_time }
}

/// # Materials On Offer
///
/// Whether every material `process` spends is offered on `market` today.
///
/// The materials are the rows [`spent_input_value`] counts: the required
/// [`InputType::Destroyed`] and [`InputType::Consumed`] inputs other than
/// [`TIME`]. A good `market` has no row for is not on offer. Returns false
/// when any is not offered, and true for a process that spends none.

fn weighted_process(items: &[(f64, usize)], rng: &mut impl rand::Rng) -> Option<usize> {
    let total: f64 = items.iter().map(|(weight, _)| weight.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let mut roll = rng.r#gen::<f64>() * total;
    for &(weight, id) in items {
        roll -= weight.max(0.0);
        if roll <= 0.0 {
            return Some(id);
        }
    }
    items.last().map(|(_, id)| *id)
}

fn materials_on_offer(process: &Process, market: &Market) -> bool {
    process
        .inputs
        .iter()
        .filter(|input| input.good != TIME && !input.is_optional())
        .filter(|input| matches!(input.input_type, InputType::Destroyed | InputType::Consumed))
        .all(|input| market.goods.get(&input.good).is_some_and(|row| row.offered > 0.0))
}

/// # Spent Input Value
///
/// Market value of the required inputs `iterations` runs of `process` spend.
///
/// `market` prices the goods. A missing market prices every good at 1. The
/// inputs counted are the required [`InputType::Destroyed`] and
/// [`InputType::Consumed`] rows. Good [`TIME`], optional inputs,
/// [`InputType::Factor`], and [`InputType::Capital`] are left out. Each row
/// is its amount times `iterations` times its price. Returns the sum.
pub(crate) fn spent_input_value(process: &Process, market: Option<&Market>, iterations: f64) -> f64 {
    let mut value = 0.0;
    for input in &process.inputs {
        if input.good == TIME || input.is_optional() {
            continue;
        }
        if !matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
            continue;
        }
        value += input.amount * iterations * market_price(market, input.good);
    }
    value
}

/// # Time Steps
///
/// Whole planning steps in `time`.
///
/// `step` is one step of the morning grant. The count is `time / step`,
/// rounded to the nearest whole step, and not below 0. A step of 0 is 0.
/// Returns that count.
fn time_steps(time: f64, step: f64) -> i32 {
    debug_assert!(time.is_finite() && time >= 0.0);
    debug_assert!(step.is_finite() && step >= 0.0);
    if step == 0.0 {
        return 0;
    }
    let steps = (time / step).round();
    if steps <= 0.0 {
        0
    } else if steps >= i32::MAX as f64 {
        i32::MAX
    } else {
        steps as i32
    }
}

/// # Line Time
///
/// Time a job target already claims.
///
/// `target` is the line's iterations. `None` is no time. `time_per` is
/// the required time of one iteration. No required time treats the target
/// as time already. Returns that time.
fn line_time(target: Option<f64>, time_per: f64) -> f64 {
    let iterations = target.unwrap_or(0.0);
    debug_assert!(iterations.is_finite() && iterations >= 0.0);
    debug_assert!(time_per.is_finite() && time_per >= 0.0);
    if time_per > 0.0 {
        iterations * time_per
    } else {
        iterations
    }
}

/// # Market Price
///
/// Abstract value of one unit of `good` on `market`.
///
/// The value is [`Market::price`]. No market prices every good at 1.
/// Returns that value.
pub fn market_price(market: Option<&Market>, good: usize) -> f64 {
    market.map_or(1.0, |market| market.price(good))
}

/// # Optional Keeps Value
///
/// Whether one use of `input` keeps [`iteration_margin`], served by its
/// current good, see [`optional_keeps_value_by`].
pub(crate) fn optional_keeps_value(
    process: &Process, input: &ProcessInput, market: Option<&Market>,
) -> bool {
    optional_keeps_value_by(process, input, input.good, market)
}

/// # Optional Keeps Value By
///
/// Whether one use of `input`, served by `member`, keeps
/// [`iteration_margin`].
///
/// `process` is the recipe. `member` is the good of the slot that serves
/// the run, and its efficiency scales the slot's effects, see
/// [`ProcessInput::effect_scale`]. `market` prices the goods. No market
/// prices every good at 1. The optional is judged alone, against the recipe
/// without it. Returns whether its margin is at least that base.
pub(crate) fn optional_keeps_value_by(
    process: &Process, input: &ProcessInput, member: usize, market: Option<&Market>,
) -> bool {
    let without = iteration_margin(process, market, None);
    let with = iteration_margin(process, market, Some((input, member)));
    with + 1e-9 >= without
}

/// # Optional Gain
///
/// What one use of `input`, served by `member`, adds to one iteration of
/// `process`: its [`iteration_margin`] with the optional less the margin
/// without it.
///
/// `member` is the good of the slot that serves the run, and its efficiency
/// scales the slot's effects, see [`ProcessInput::effect_scale`]. `market`
/// prices the goods. No market prices every good at 1. The gain of an
/// optional capital input is the value its effects add to a run, before its
/// own wear. Returns that gain, which can be 0 or less.
pub(crate) fn optional_gain(
    process: &Process, input: &ProcessInput, member: usize, market: Option<&Market>,
) -> f64 {
    iteration_margin(process, market, Some((input, member))) - iteration_margin(process, market, None)
}

/// # Iteration Margin
///
/// Output value of one iteration, minus the input value.
///
/// `optional` is the slot included and the member that serves it, when it
/// is `Some`. Each effect of the slot is scaled by that member's
/// [`ProcessInput::effect_scale`], as a run scales it. No market prices
/// every good at 1. Good [`TIME`] is left out. Required destroyed or consumed inputs
/// are the base cost. Capital and factors are not. A destroyed or consumed
/// optional adds its listed cost. Its [`InputEffect::Output`] multiplies
/// non-fixed output, starting from 1. [`InputEffect::Throughput`] scales
/// non-fixed output and non-fixed required cost. [`InputEffect::Input`]
/// reduces that required cost and is clamped to 0..=1.
/// [`InputEffect::ExtraOutput`] adds its amount at the good's price. Birth
/// and mortality are ignored. Fixed outputs are not multiplied. Returns
/// that margin.
fn iteration_margin(
    process: &Process, market: Option<&Market>, optional: Option<(&ProcessInput, usize)>,
) -> f64 {
    let mut output_mult = 1.0;
    let mut throughput = 1.0;
    let mut input_mult = 1.0;
    let mut extra = 0.0;
    if let Some((input, member)) = optional {
        if let Some(effects) = input.optional_effects() {
            let scale = input.effect_scale(member);
            for effect in effects.iter().map(|effect| effect.scaled(scale)) {
                match effect {
                    InputEffect::Throughput(v) => throughput += v,
                    InputEffect::Input(v) => input_mult -= v,
                    InputEffect::Output(v) => output_mult += v,
                    InputEffect::ExtraOutput(good, amount) => {
                        extra += amount * market_price(market, good);
                    }
                    InputEffect::BirthRate(_) | InputEffect::MortalityRate(_, _) => {}
                }
            }
        }
    }
    input_mult = input_mult.clamp(0.0, 1.0);
    let output_mod = output_mult * throughput;
    let input_mod = input_mult * throughput;
    let mut value = extra;
    for row in &process.outputs {
        if row.good == TIME {
            continue;
        }
        let amount = if row.fixed { row.amount } else { row.amount * output_mod };
        value += amount * market_price(market, row.good);
    }
    for input in &process.inputs {
        if input.good == TIME || input.is_optional() {
            continue;
        }
        if !matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
            continue;
        }
        let amount = if input.fixed { input.amount } else { input.amount * input_mod };
        value -= amount * market_price(market, input.good);
    }
    if let Some((input, _)) = optional {
        if matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
            value -= input.amount * market_price(market, input.good);
        }
    }
    value
}

#[cfg(test)]
mod pay_out_should {
    use super::Pop;
    use crate::game::pop_property::PopPRow;

    #[test]
    fn pay_aged_units_before_fresh_ones() {
        // Two of five coins are fresh. Paying four leaves one, and it is fresh.
        let mut pop = Pop::new(1);
        let mut row = PopPRow::new(5.0);
        row.fresh = 2.0;
        pop.property.insert(7, row);
        pop.pay_out(7, 4.0);
        assert_eq!(pop.property[&7].quantity, 1.0);
        assert_eq!(pop.property[&7].fresh, 1.0);
    }
}

#[cfg(test)]
mod start_day_should {
    use super::Pop;
    use crate::game::scalingfactor::ScalingFactor;

    #[test]
    fn each_morning_adds_to_quantity_and_produced() {
        let mut pop = Pop::new(1);
        let added = pop.start_day(&[(0, ScalingFactor::Fixed(4.0))]);
        assert_eq!(added, vec![(0, 4.0)]);
        let row = pop.property[&0];
        assert_eq!(row.quantity, 4.0);
        assert_eq!(row.produced, 4.0);
        assert_eq!(row.fresh, 0.0);
        pop.start_day(&[(0, ScalingFactor::Fixed(4.0))]);
        let row = pop.property[&0];
        assert_eq!(row.quantity, 8.0);
        assert_eq!(row.produced, 8.0);
        assert_eq!(row.fresh, 0.0);
    }
}

#[cfg(test)]
mod run_subsistence_should {
    use std::collections::{HashMap, HashSet};

    use super::*;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::scalingfactor::ScalingFactor;

    /// Land use good.
    const LAND: usize = 5;
    /// A tool, used as optional capital.
    const TOOL: usize = 9;
    /// A skill.
    const SKILL: usize = 8;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn plain_good(id: usize, industrial: bool) -> Good {
        let mut tags = HashSet::new();
        if industrial {
            tags.insert(GoodTag::Industrial);
        }
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 1.0,
            volume: 1.0,
            tags,
            categories: vec![],
        }
    }

    fn desire(amount: f64, targets: Vec<DesireTarget>) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: targets,
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn target(good: usize, efficiency: f64) -> DesireTarget {
        DesireTarget::new(good, DesireTargetType::Consume, efficiency)
    }

    /// A subsistence option: `days` household-days, `extra` other inputs,
    /// `amount` of `good` a run.
    fn option(id: usize, days: f64, extra: Vec<ProcessInput>, good: usize, amount: f64) -> Process {
        let mut process = Process::new(id, format!("option {id}"), 0)
            .with_input(ProcessInput::new(TIME, days, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(good, amount, false));
        for input in extra {
            process = process.with_input(input);
        }
        process.process_tags.push(ProcessTag::Subsistence);
        process
    }

    fn tool_optional() -> ProcessInput {
        ProcessInput::new(TOOL, 1.0, false, InputType::Capital, true).with_optional(InputEffect::Output(0.5))
    }

    fn land_input() -> ProcessInput {
        ProcessInput::new(LAND, 0.2, false, InputType::Destroyed, false)
    }

    /// One household-day is 10 time. Goods 1 and 2 are eaten, 3 is
    /// industrial, 4 is used, 5 is land use, 8 a skill and 9 a tool that
    /// wears 0.03 a run. Option 101 makes 5 of good 1 in a quarter day and
    /// takes a tool for half again. Option 102 makes 5 of good 1 in 0.15 of
    /// a day on 0.2 land use. Option 103 makes 5 of good 2 in a quarter day.
    fn world() -> Factuals {
        let mut factuals = Factuals::new();
        for id in [TIME, 1, 2, 4] {
            factuals.goods.insert(id, plain_good(id, false));
        }
        factuals.goods.insert(3, plain_good(3, true));
        let mut land = plain_good(LAND, false);
        land.tags.insert(GoodTag::LandUse);
        factuals.goods.insert(LAND, land);
        let mut skill = plain_good(SKILL, false);
        skill.tags.insert(GoodTag::Skill);
        factuals.goods.insert(SKILL, skill);
        let mut tool = plain_good(TOOL, false);
        tool.wear_rate = 0.03;
        factuals.goods.insert(TOOL, tool);
        factuals.config.labor.time_per_labor = 10.0 / Household::new().total_labor();
        factuals.processes.insert(101, option(101, 0.25, vec![tool_optional()], 1, 5.0));
        factuals.processes.insert(102, option(102, 0.15, vec![land_input()], 1, 5.0));
        factuals.processes.insert(103, option(103, 0.25, vec![], 2, 5.0));
        factuals
    }

    /// One household, a whole day of time and a rate of 1. It eats 100 of
    /// good 1 and 100 of good 2 a day, so a day's runs never fill a need.
    fn hungry() -> Pop {
        let mut pop = Pop::new(7);
        pop.subsistence_rate = 1.0;
        pop.property.insert(TIME, PopPRow::new(10.0));
        pop.desires[0].push(desire(100.0, vec![target(1, 1.0)]));
        pop.desires[0].push(desire(100.0, vec![target(2, 1.0)]));
        pop
    }

    fn quantity(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    #[test]
    fn count_option_time_in_household_days() {
        let factuals = world();
        let pop = hungry();
        near(pop.household_day(&factuals), 10.0);
        near(factuals.household_day(), 10.0);
        near(factuals.processes[&101].time_scale(&factuals), 10.0);
        near(pop.subsistence_days(), 1.0);
    }

    #[test]
    fn run_each_option_once_per_household_with_no_optional() {
        // No tool and no land: options 101 and 103 run once each, a quarter
        // day apiece. Half the day is left idle.
        let mut pop = hungry();
        pop.run_subsistence(&world(), None);
        near(quantity(&pop, 1), 5.0);
        near(quantity(&pop, 2), 5.0);
        near(pop.property[&1].subsisted, 5.0);
        near(pop.property[&1].fresh, 5.0);
        near(pop.property[&TIME].spent, 5.0);
        near(quantity(&pop, TIME), 5.0);
    }

    #[test]
    fn start_the_land_option_only_when_land_use_is_held() {
        let factuals = world();
        let pop = hungry();
        let plan = pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held);
        assert!(plan.iter().all(|run| run.process != 102), "{plan:?}");
        // Held land use opens option 102. It pays 4.8 over 1.5 time against
        // 5 over 2.5, so it goes first, and the land is spent.
        let mut landed = hungry();
        landed.property.insert(LAND, PopPRow::new(0.2));
        let plan = landed.plan_subsistence(&factuals, None, 1.0, InputSource::Held);
        assert_eq!(plan[0].process, 102, "{plan:?}");
        landed.run_subsistence(&factuals, None);
        near(quantity(&landed, LAND), 0.0);
        near(quantity(&landed, 1), 10.0);
        near(landed.property[&TIME].spent, 1.5 + 2.5 + 2.5);
        // A plan from the market may count land it can still buy.
        let mut market = Market::new(1);
        market.goods.insert(LAND, crate::game::market::MarketGood::new());
        let plan = pop.plan_subsistence(&factuals, Some(&market), 1.0, InputSource::Market);
        assert!(plan.iter().any(|run| run.process == 102), "{plan:?}");
    }

    #[test]
    fn need_a_second_unit_of_the_optional_for_a_second_run() {
        let factuals = world();
        // One tool: the first run takes it for half again, and there is no
        // second unit for a second run.
        let mut one = hungry();
        one.property.insert(TOOL, PopPRow::new(1.0));
        one.run_subsistence(&factuals, None);
        near(quantity(&one, 1), 7.5);
        // Three tools: the first run takes one, and the two left allow two
        // more runs, each with its own tool.
        let mut three = hungry();
        three.property.insert(TOOL, PopPRow::new(3.0));
        three.run_subsistence(&factuals, None);
        near(quantity(&three, 1), 22.5);
        // Option 103 draws no optional, so it stays at one run.
        near(quantity(&three, 2), 5.0);
    }

    #[test]
    fn spend_a_destroyed_optional_on_each_run_it_covers() {
        // Option 103 bakes a held unit of good 1 into 2.5 more of good 2.
        // Two units allow a second run, and both are spent.
        let mut factuals = world();
        let unlock = ProcessInput::new(1, 1.0, false, InputType::Destroyed, true)
            .with_optional(InputEffect::ExtraOutput(2, 2.5));
        factuals.processes.insert(103, option(103, 0.25, vec![unlock], 2, 5.0));
        factuals.processes.remove(&101);
        factuals.processes.remove(&102);
        let mut pop = hungry();
        pop.desires[0].remove(0);
        pop.property.insert(1, PopPRow::new(2.0));
        pop.run_subsistence(&factuals, None);
        near(quantity(&pop, 1), 0.0);
        near(quantity(&pop, 2), 15.0);
        near(pop.property[&1].spent, 2.0);
    }

    #[test]
    fn leave_skills_out_of_the_repeat_rule() {
        let mut factuals = world();
        let skill = ProcessInput::new(SKILL, 1.0, false, InputType::Destroyed, true)
            .with_optional(InputEffect::Output(0.5));
        factuals.processes.insert(103, option(103, 0.25, vec![skill], 2, 5.0));
        let mut pop = hungry();
        pop.property.insert(SKILL, PopPRow::new(5.0));
        let plan = pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held);
        let runs = plan.iter().find(|run| run.process == 103).expect("option 103");
        near(runs.iterations, 1.0);
    }

    #[test]
    fn wear_the_tools_a_run_used_at_night() {
        let factuals = world();
        let mut pop = hungry();
        pop.property.insert(TOOL, PopPRow::new(3.0));
        pop.run_subsistence(&factuals, None);
        near(quantity(&pop, TOOL), 0.0);
        near(pop.property[&TOOL].used, 3.0);
        pop.decay_goods(&factuals);
        near(quantity(&pop, TOOL), 3.0 - 3.0 * 0.03);
    }

    #[test]
    fn plan_only_on_the_tools_on_hand() {
        // Three tools, two of them in use from the day's job and one saved
        // aside: only the one on hand serves a run, so the plan and the run
        // both take option 101 once, with that tool.
        let factuals = world();
        let mut pop = hungry();
        let mut row = PopPRow::new(1.0);
        row.used = 2.0;
        pop.property.insert(TOOL, row);
        pop.savings.insert(TOOL, 1.0);
        let plan = pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held);
        let runs = plan.iter().find(|run| run.process == 101).expect("option 101");
        near(runs.iterations, 1.0);
        pop.run_subsistence(&factuals, None);
        near(quantity(&pop, 1), 7.5);
        near(pop.property[&TOOL].used, 3.0);
    }

    #[test]
    fn hold_off_when_every_need_is_stocked() {
        // Five days of each need is the stock rule's full mark.
        let mut pop = hungry();
        pop.property.insert(1, PopPRow::new(500.0));
        pop.property.insert(2, PopPRow::new(500.0));
        pop.run_subsistence(&world(), None);
        near(quantity(&pop, TIME), 10.0);
        near(pop.property[&TIME].spent, 0.0);
        near(pop.best_option_next_hour(&world(), None), 0.0);
    }

    #[test]
    fn stop_making_a_used_good_once_the_desire_is_covered() {
        let mut factuals = world();
        factuals.processes.insert(104, option(104, 0.25, vec![], 4, 0.15));
        let mut pop = Pop::new(1);
        pop.subsistence_rate = 1.0;
        pop.property.insert(TIME, PopPRow::new(10.0));
        pop.desires[1].push(desire(2.0, vec![DesireTarget::new(4, DesireTargetType::Use, 1.0)]));
        let mut covered = pop.clone();
        pop.run_subsistence(&factuals, None);
        near(quantity(&pop, 4), 0.15);
        covered.property.insert(4, PopPRow::new(2.0));
        covered.run_subsistence(&factuals, None);
        near(quantity(&covered, 4), 2.0);
    }

    #[test]
    fn a_non_positive_rate_changes_nothing() {
        let mut pop = hungry();
        pop.subsistence_rate = 0.0;
        pop.run_subsistence(&world(), None);
        near(quantity(&pop, TIME), 10.0);
        assert!(pop.property.get(&1).is_none());
    }

    #[test]
    fn value_an_untraded_good_at_the_lower_of_its_price_and_its_cost() {
        // Option 101 makes 5 of good 1 from a quarter day, 2.5 time at a
        // time price of 1, so 0.5 a unit. Option 102 pays 0.2 land use at
        // its price of 1 beside 1.5 time, 0.34 a unit, the cheaper.
        let factuals = world();
        let mut market = Market::new(1);
        market.time_price = 1.0;
        market.set_amv(1, 10.0);
        market.set_amv(LAND, 1.0);
        market.goods.insert(1, crate::game::market::MarketGood::new());
        near(subsistence_cost_price(&factuals, &market, 1).unwrap(), 1.7 / 5.0);
        near(good_value(&factuals, Some(&market), 1), 1.7 / 5.0);
        // A price under the cost is the value.
        market.set_amv(1, 0.1);
        near(good_value(&factuals, Some(&market), 1), 0.1);
        // Five days of trade make the market price the value.
        market.set_amv(1, 10.0);
        market.goods.get_mut(&1).unwrap().trade_days = 5;
        near(good_value(&factuals, Some(&market), 1), 10.0);
        // A good no option makes is worth its price.
        market.set_amv(4, 3.0);
        assert!(subsistence_cost_price(&factuals, &market, 4).is_none());
        near(good_value(&factuals, Some(&market), 4), 3.0);
    }

    #[test]
    fn value_every_good_the_same_through_the_subsistence_cache() {
        // The cache gives the value and the plan the uncached calls give, at
        // each price and with no market.
        let factuals = world();
        let pop = hungry();
        let mut market = Market::new(1);
        market.time_price = 1.0;
        market.set_amv(LAND, 1.0);
        market.set_amv(TOOL, 0.5);
        market.goods.insert(1, crate::game::market::MarketGood::new());
        for price in [0.05, 0.34, 1.0, 10.0] {
            market.set_amv(1, price);
            let cache = SubsistenceCache::new(&factuals, Some(&market));
            for good in 0..12 {
                assert_eq!(
                    super::subsistence::good_value_in(&cache, &factuals, Some(&market), good),
                    good_value(&factuals, Some(&market), good)
                );
            }
            let cached = pop.plan_subsistence_in(&cache, &factuals, Some(&market), 1.0, InputSource::Held);
            let plain = pop.plan_subsistence(&factuals, Some(&market), 1.0, InputSource::Held);
            assert_eq!(format!("{cached:?}"), format!("{plain:?}"));
        }
        let cache = SubsistenceCache::new(&factuals, None);
        for good in 0..12 {
            assert_eq!(super::subsistence::good_value_in(&cache, &factuals, None, good), good_value(&factuals, None, good));
        }
    }

    #[test]
    fn price_time_at_the_next_hour_of_the_best_option_the_same_day() {
        let factuals = world();
        let pop = hungry();
        // No market prices every good at 1: 5 over 2.5 time.
        near(pop.best_option_next_hour(&factuals, None), 2.0);
        let mut market = Market::new(1);
        for good in [1, 2] {
            market.set_amv(good, 1.0);
            let mut row = crate::game::market::MarketGood::new();
            row.trade_days = 5;
            market.goods.insert(good, row);
        }
        let before = pop.best_option_next_hour(&factuals, Some(&market));
        near(before, 2.0);
        near(pop.time_price(None, &factuals, Some(&market)), before);
        // A price that doubles today doubles the next hour today.
        market.set_amv(2, 2.0);
        near(pop.best_option_next_hour(&factuals, Some(&market)), 4.0);
        near(pop.time_price(None, &factuals, Some(&market)), 4.0);
    }

    #[test]
    fn sell_the_surplus_only_of_a_good_that_trades() {
        // Stocked to the full mark, the pop's own need is met. Good 2 has
        // traded five days, so its runs still pay at the market price.
        let factuals = world();
        let mut pop = hungry();
        pop.property.insert(1, PopPRow::new(500.0));
        pop.property.insert(2, PopPRow::new(500.0));
        let mut market = Market::new(1);
        market.set_amv(1, 1.0);
        market.set_amv(2, 1.0);
        market.goods.insert(1, crate::game::market::MarketGood::new());
        let mut row = crate::game::market::MarketGood::new();
        row.trade_days = 5;
        market.goods.insert(2, row);
        let plan = pop.plan_subsistence(&factuals, Some(&market), 1.0, InputSource::Held);
        assert_eq!(plan.len(), 1, "{plan:?}");
        assert_eq!(plan[0].process, 103);
        near(plan[0].iterations, 1.0);
    }

    #[test]
    fn buy_land_use_and_tools_the_plan_wants() {
        let factuals = world();
        let pop = hungry();
        let mut market = Market::new(1);
        for good in [1, 2] {
            market.set_amv(good, 1.0);
        }
        market.set_amv(LAND, 1.0);
        market.set_amv(TOOL, 1.0);
        for good in [LAND, TOOL] {
            market.goods.insert(good, crate::game::market::MarketGood::new());
        }
        let (required, optional) = pop.subsistence_buys(&factuals, &market);
        assert_eq!(required.len(), 1, "{required:?}");
        assert_eq!(required[0].0, LAND);
        near(required[0].1, 0.2);
        assert_eq!(optional.len(), 1, "{optional:?}");
        assert_eq!(optional[0].0, TOOL);
        near(optional[0].1, 1.0);
        // Held units are not bought again.
        let mut stocked = pop.clone();
        stocked.property.insert(TOOL, PopPRow::new(1.0));
        let (_, optional) = stocked.subsistence_buys(&factuals, &market);
        assert!(optional.is_empty(), "{optional:?}");
    }

    #[test]
    fn consume_leaves_land_use_for_subsistence_to_spend() {
        let factuals = world();
        let mut pop = hungry();
        pop.property.insert(LAND, PopPRow::new(3.0));
        pop.consume(&factuals);
        near(quantity(&pop, LAND), 3.0);
        near(pop.property[&LAND].consumed, 0.0);
    }

    #[test]
    fn plan_nothing_without_households_or_options() {
        let mut factuals = world();
        let mut pop = hungry();
        pop.demographics.household.count = 0.0;
        assert!(pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held).is_empty());
        let pop = hungry();
        factuals.processes.clear();
        assert!(pop.plan_subsistence(&factuals, None, 1.0, InputSource::Held).is_empty());
        near(pop.best_option_next_hour(&factuals, None), 0.0);
        let _ = HashMap::<usize, f64>::new();
    }

    #[test]
    fn count_any_held_tool_of_a_bucket_and_ask_only_for_the_current_one() {
        // Option 101 takes a tool slot of the tool or an alternate. With
        // neither held, the pop asks for one of the current good only.
        // One alternate held covers the slot, and the plan draws it.
        const ALT: usize = 11;
        let mut factuals = world();
        let mut alt = plain_good(ALT, false);
        alt.wear_rate = 0.03;
        factuals.goods.insert(ALT, alt);
        let bucket = ProcessInput::new(TOOL, 1.0, false, InputType::Capital, true)
            .with_bucket(vec![TOOL, ALT])
            .with_optional(InputEffect::Output(0.5));
        factuals.processes.insert(101, option(101, 0.25, vec![bucket], 1, 5.0));
        let pop = hungry();
        let mut market = Market::new(1);
        for good in [1, 2, LAND, TOOL, ALT] {
            market.set_amv(good, 1.0);
        }
        for good in [LAND, TOOL, ALT] {
            market.goods.insert(good, crate::game::market::MarketGood::new());
        }
        let (_, optional) = pop.subsistence_buys(&factuals, &market);
        assert_eq!(optional.len(), 1, "{optional:?}");
        assert_eq!(optional[0].0, TOOL);
        near(optional[0].1, 1.0);
        let mut stocked = pop.clone();
        stocked.property.insert(ALT, PopPRow::new(1.0));
        let (_, optional) = stocked.subsistence_buys(&factuals, &market);
        assert!(optional.is_empty(), "{optional:?}");
        let plan = stocked.plan_subsistence(&factuals, Some(&market), 1.0, InputSource::Held);
        let run = plan.iter().find(|run| run.process == 101).expect("tool option runs");
        assert!(run.optionals.contains(&ALT), "{run:?}");
    }

    #[test]
    fn rank_a_used_good_by_its_wear_when_set() {
        // Hut 4 costs 1 and wears half a day; hut 3 costs 2 and wears 0.01.
        // Neither has a wear rate, so each wears at its decay rate. By
        // price hut 4 is cheaper; by wear a day hut 3 is.
        let mut factuals = world();
        factuals.goods.get_mut(&4).unwrap().decay_rate = 0.5;
        factuals.goods.get_mut(&3).unwrap().decay_rate = 0.01;
        let mut market = Market::new(1);
        market.set_amv(4, 1.0);
        market.set_amv(3, 2.0);
        let huts = desire(
            1.0,
            vec![DesireTarget::new(4, DesireTargetType::Use, 1.0), DesireTarget::new(3, DesireTargetType::Use, 1.0)],
        );
        // Ranking by wear is on by default.
        assert!(factuals.config.pop.desire_use_wear);
        factuals.config.pop.desire_use_wear = false;
        let ranked = super::desire_ranked(&huts, &factuals, Some(&market), &[]);
        assert_eq!(ranked[0].1, 4);
        factuals.config.pop.desire_use_wear = true;
        let ranked = super::desire_ranked(&huts, &factuals, Some(&market), &[]);
        assert_eq!(ranked[0].1, 3);
        near(ranked[0].3, 2.0 * 0.01_f64.max(factuals.config.deal.min_wear));
    }

    #[test]
    fn ask_one_tool_per_household_for_options_that_share_it() {
        // Options 101 and 104 both take the tool, one run each for the one
        // household. A tool serves one run at a time, so the ask is one
        // tool, not two. Above the price where its gain no longer covers
        // its wear, the pop asks for none.
        let mut factuals = world();
        factuals.processes.insert(104, option(104, 0.25, vec![tool_optional()], 2, 5.0));
        factuals.processes.remove(&103);
        let pop = hungry();
        let mut market = Market::new(1);
        for good in [1, 2, LAND, TOOL] {
            market.set_amv(good, 1.0);
        }
        for good in [LAND, TOOL] {
            market.goods.insert(good, crate::game::market::MarketGood::new());
        }
        let plan = pop.plan_subsistence(&factuals, Some(&market), pop.subsistence_days(), InputSource::Market);
        for id in [101, 104] {
            assert!(plan.iter().any(|run| run.process == id && run.iterations > 0.0), "{plan:?}");
        }
        let (_, optional) = pop.subsistence_buys(&factuals, &market);
        assert_eq!(optional.len(), 1, "{optional:?}");
        assert_eq!(optional[0].0, TOOL);
        near(optional[0].1, 1.0);
        market.set_amv(TOOL, 1.0e6);
        let (_, optional) = pop.subsistence_buys(&factuals, &market);
        assert!(optional.is_empty(), "{optional:?}");
    }

    #[test]
    fn value_goods_above_basic_less_when_short_of_coin() {
        // Good 1 is basic and good 2 is common. With no coin toward its
        // savings, the pop keeps half the own-use value of good 2, so
        // option 103 is worth half as much. Option 101 makes a basic good
        // and is never scaled. A pop at its savings, or a hunger weight of
        // 0, keeps it all.
        const COIN: usize = 10;
        let mut factuals = world();
        factuals.goods.insert(COIN, plain_good(COIN, false));
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        for good in [1, 2, COIN] {
            market.set_amv(good, 1.0);
        }
        let mut poor = Pop::new(7);
        poor.subsistence_rate = 1.0;
        poor.property.insert(TIME, PopPRow::new(10.0));
        poor.desires[0].push(desire(100.0, vec![target(1, 1.0)]));
        poor.desires[1].push(desire(100.0, vec![target(2, 1.0)]));
        let mut rich = poor.clone();
        let savings = crate::game::personality::pop_savings_days(&rich.personality) * rich.day_savings(&market);
        assert!(savings > 0.0);
        rich.property.insert(COIN, PopPRow::new(savings));
        near(poor.coin_hunger(&market), 1.0);
        near(rich.coin_hunger(&market), 0.0);
        let extra = HashMap::new();
        let value = |pop: &Pop, factuals: &Factuals, id: usize| {
            pop.run_value(&factuals.processes[&id], factuals, Some(&market), &extra, &[])
        };
        let common = value(&rich, &factuals, 103);
        assert!(common > 0.0);
        near(value(&poor, &factuals, 103), 0.5 * common);
        near(value(&poor, &factuals, 101), value(&rich, &factuals, 101));
        factuals.config.pop.coin_hunger = 0.0;
        near(value(&poor, &factuals, 103), common);
    }

    /// Option 101 alone, with its tool slot a bucket of the tool and a
    /// second tool at efficiency 1.5.
    const TOOL2: usize = 10;

    fn bucket_world() -> Factuals {
        let mut factuals = world();
        let mut tool2 = plain_good(TOOL2, false);
        tool2.wear_rate = 0.03;
        factuals.goods.insert(TOOL2, tool2);
        let tools = ProcessInput::new(TOOL, 1.0, false, InputType::Capital, true)
            .with_bucket(vec![TOOL, TOOL2])
            .with_efficiency(vec![1.0, 1.5])
            .with_optional(InputEffect::Output(0.5));
        factuals.processes.insert(101, option(101, 0.25, vec![tools], 1, 5.0));
        factuals.processes.remove(&102);
        factuals.processes.remove(&103);
        factuals
    }

    #[test]
    fn value_a_subsistence_run_at_the_efficiency_of_the_member_serving_it() {
        // The run makes 5, 7.5 with the tool and 8.75 with the better tool.
        // The two tools wear the same, so the better one is worth a quarter
        // of the untooled run more.
        let factuals = bucket_world();
        let process = &factuals.processes[&101];
        let slot = process.get_input(TOOL).unwrap();
        let pop = hungry();
        let extra = HashMap::new();
        let value = |optionals: &[(&ProcessInput, usize)]| pop.run_value(process, &factuals, None, &extra, optionals);
        let bare = value(&[]);
        assert!(bare > 0.0);
        near(value(&[(slot, TOOL2)]) - value(&[(slot, TOOL)]), 0.25 * bare);
    }

    #[test]
    fn plan_a_subsistence_run_with_the_member_the_pop_holds() {
        // The next hour is valued with the member a run takes first, and the
        // run itself makes what that value counts.
        let factuals = bucket_world();
        let process = &factuals.processes[&101];
        let slot = process.get_input(TOOL).unwrap();
        let extra = HashMap::new();
        let time = process.required_time() * hungry().household_day(&factuals);
        let by = |member: usize| hungry().run_value(process, &factuals, None, &extra, &[(slot, member)]) / time;
        let mut steel = hungry();
        steel.property.insert(TOOL, PopPRow::new(1.0));
        let mut machine = hungry();
        machine.property.insert(TOOL2, PopPRow::new(1.0));
        near(steel.best_option_next_hour(&factuals, None), by(TOOL));
        near(machine.best_option_next_hour(&factuals, None), by(TOOL2));
        assert!(by(TOOL2) > by(TOOL));
        steel.run_subsistence(&factuals, None);
        machine.run_subsistence(&factuals, None);
        near(quantity(&steel, 1), 7.5);
        near(quantity(&machine, 1), 8.75);
    }
}

#[cfg(test)]
mod split_goods_sale_reserve_should {
    use super::*;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::job::{Job, JobLine};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn desire(amount: f64, targets: Vec<DesireTarget>) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 1,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: targets,
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn target(good: usize, efficiency: f64) -> DesireTarget {
        DesireTarget::new(good, DesireTargetType::Consume, efficiency)
    }

    fn stock(pop: &mut Pop, good: usize, quantity: f64) {
        pop.property.insert(good, PopPRow::new(quantity));
    }

    fn reserved(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.reserved).unwrap_or(0.0)
    }

    fn quantity(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    fn saved(pop: &Pop, good: usize) -> f64 {
        pop.savings.get(&good).copied().unwrap_or(0.0)
    }

    fn offered(offers: &[SellOffer], good: usize) -> f64 {
        offers
            .iter()
            .find(|offer| offer.good == good)
            .map(|offer| offer.amount)
            .unwrap_or(0.0)
    }

    fn world(processes: Vec<Process>) -> Factuals {
        let mut factuals = Factuals::new();
        for process in processes {
            factuals.processes.insert(process.id, process);
        }
        factuals
    }

    fn line(process: usize, target: Option<f64>, inputs: Vec<usize>) -> JobLine {
        JobLine::new(process, target, inputs)
    }

    fn input(good: usize, amount: f64, kind: InputType, optional: bool) -> ProcessInput {
        ProcessInput::new(good, amount, false, kind, optional)
    }

    fn work(id: usize, inputs: Vec<ProcessInput>) -> Process {
        let mut process = Process::new(id, "work", 0);
        for input in inputs {
            process = process.with_input(input);
        }
        process
    }

    /// Good 1 is the plan's input. Good 5 is only held.
    #[test]
    fn a_fixed_plan_reserves_its_inputs_and_offers_the_rest() {
        let mut pop = Pop::new(4);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property
            .insert(1, PopPRow::new(10.0).with_reserve(7.0));
        stock(&mut pop, 5, 4.0);
        let factuals = world(vec![work(
            1,
            vec![input(1, 2.0, InputType::Destroyed, false)],
        )]);
        let offers = pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 6.0);
        near(offered(&offers, 1), 4.0);
        near(offered(&offers, 5), 4.0);
        assert_eq!(offers.iter().map(|offer| offer.good).collect::<Vec<_>>(), vec![1, 5]);
        assert!(offers.iter().all(|offer| offer.seller == crate::game::actor::Actor::Pop(4)));
    }

    #[test]
    fn an_open_plan_stops_at_the_scarcer_required_input() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, None, Vec::new()), line(0, Some(0.0), Vec::new())]);
        stock(&mut pop, 1, 10.0);
        stock(&mut pop, 2, 10.0);
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(2, 4.0, InputType::Destroyed, false),
            ],
        )]);
        let offers = pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 2.5);
        near(reserved(&pop, 2), 10.0);
        near(offered(&offers, 1), 7.5);
        near(offered(&offers, 2), 0.0);
    }

    #[test]
    fn a_zero_plan_reserves_nothing() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(0.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        stock(&mut pop, 1, 5.0);
        let factuals = world(vec![work(
            1,
            vec![input(1, 1.0, InputType::Destroyed, false)],
        )]);
        let offers = pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 0.0);
        near(offered(&offers, 1), 5.0);
    }

    #[test]
    fn an_optional_is_reserved_only_when_listed_and_it_keeps_the_margin() {
        // A destroyed optional with no output effect lowers the margin, listed or not.
        let costly = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(2, 3.0, InputType::Destroyed, true),
            ],
        )]);
        let mut quiet = Pop::new(1);
        quiet.job = Job::new([line(1, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        stock(&mut quiet, 1, 10.0);
        stock(&mut quiet, 2, 10.0);
        quiet.split_goods_sale_reserve(&costly);
        near(reserved(&quiet, 1), 2.0);
        near(reserved(&quiet, 2), 0.0);

        let mut listed = Pop::new(1);
        listed.job = Job::new([line(1, Some(2.0), vec![2]), line(0, Some(0.0), Vec::new())]);
        stock(&mut listed, 1, 10.0);
        stock(&mut listed, 2, 10.0);
        listed.split_goods_sale_reserve(&costly);
        near(reserved(&listed, 1), 2.0);
        near(reserved(&listed, 2), 0.0);

        // Extra output of 20 covers the optional's cost of 3, so the listed good is reserved.
        let worth = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(2, 3.0, InputType::Destroyed, true)
                    .with_optional(InputEffect::ExtraOutput(5, 20.0)),
            ],
        )
        .with_output(ProcessOutput::new(5, 1.0, false))]);
        let mut kept = Pop::new(1);
        kept.job = Job::new([line(1, Some(2.0), vec![2]), line(0, Some(0.0), Vec::new())]);
        stock(&mut kept, 1, 10.0);
        stock(&mut kept, 2, 10.0);
        kept.split_goods_sale_reserve(&worth);
        near(reserved(&kept, 1), 2.0);
        near(reserved(&kept, 2), 6.0);
    }

    #[test]
    fn an_open_plan_does_not_let_an_optional_input_limit_the_run() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, None, vec![2]), line(0, Some(0.0), Vec::new())]);
        stock(&mut pop, 1, 4.0);
        stock(&mut pop, 2, 1.0);
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(2, 1.0, InputType::Destroyed, true),
            ],
        )]);
        pop.split_goods_sale_reserve(&factuals);
        // The optional does not limit the run, and a pure cost is not reserved.
        near(reserved(&pop, 1), 4.0);
        near(reserved(&pop, 2), 0.0);
    }

    #[test]
    fn a_factor_is_reserved_once() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(4.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        stock(&mut pop, 1, 20.0);
        stock(&mut pop, 3, 20.0);
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(3, 2.0, InputType::Factor, false),
            ],
        )]);
        pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 4.0);
        near(reserved(&pop, 3), 2.0);
    }

    #[test]
    fn a_later_line_reserves_what_the_first_line_left() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(2, Some(3.0), Vec::new())]);
        stock(&mut pop, 1, 5.0);
        let factuals = world(vec![
            work(1, vec![input(1, 1.0, InputType::Destroyed, false)]),
            work(2, vec![input(1, 1.0, InputType::Destroyed, false)]),
        ]);
        pop.split_goods_sale_reserve(&factuals);
        near(reserved(&pop, 1), 5.0);
    }

    #[test]
    fn the_most_efficient_good_is_reserved_first() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 100.0);
        stock(&mut pop, 2, 2.0);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0), target(2, 2.0)]));
        pop.split_goods_sale_reserve(&world(vec![]));
        // Good 2 covers 4 satisfaction. Good 1 covers the other 6.
        near(reserved(&pop, 2), 2.0);
        near(reserved(&pop, 1), 6.0);
    }

    #[test]
    fn a_cap_sends_the_rest_of_the_level_to_the_next_good() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 100.0);
        stock(&mut pop, 2, 100.0);
        pop.desires[0].push(desire(
            10.0,
            vec![target(1, 1.0), target(2, 2.0).with_cap(0.5)],
        ));
        pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 2), 2.5);
        near(reserved(&pop, 1), 5.0);
    }

    #[test]
    fn an_efficiency_tie_splits_the_level_and_a_miss_goes_to_the_other_good() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 5, 10.0);
        stock(&mut pop, 2, 10.0);
        pop.desires[0].push(desire(4.0, vec![target(5, 1.0), target(2, 1.0)]));
        pop.split_goods_sale_reserve(&world(vec![]));
        // Equal goods take half each.
        near(reserved(&pop, 2), 2.0);
        near(reserved(&pop, 5), 2.0);
        // The lower id walks first, so a short stock of it passes its miss to the other good.
        let mut pop = Pop::new(1);
        stock(&mut pop, 5, 10.0);
        stock(&mut pop, 2, 1.0);
        pop.desires[0].push(desire(4.0, vec![target(5, 1.0), target(2, 1.0)]));
        pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 2), 1.0);
        near(reserved(&pop, 5), 3.0);
    }

    #[test]
    fn an_unfinished_basic_tier_still_reserves_common_but_not_luxury() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 4.0);
        stock(&mut pop, 4, 10.0);
        stock(&mut pop, 9, 5.0);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(3.0, vec![target(4, 1.0)]));
        pop.desires[2].push(desire(4.0, vec![target(6, 1.0)]));
        stock(&mut pop, 6, 8.0);
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        // Basic and common both reserve. The luxury good is offered.
        near(reserved(&pop, 1), 4.0);
        near(reserved(&pop, 4), 3.0);
        near(reserved(&pop, 6), 0.0);
        near(offered(&offers, 6), 8.0);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 5.0);
        near(offered(&offers, 4), 7.0);
        near(offered(&offers, 9), 5.0);
        near(offered(&offers, 1), 0.0);
    }

    #[test]
    fn reserve_does_not_park_coins() {
        let mut pop = Pop::new(1);
        pop.savings.insert(9, 7.0);
        stock(&mut pop, 1, 4.0);
        stock(&mut pop, 4, 10.0);
        stock(&mut pop, 9, 5.4);
        stock(&mut pop, 8, 0.5);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(3.0, vec![target(4, 1.0)]));
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 1), 4.0);
        near(reserved(&pop, 4), 3.0);
        // Coins already saved stay saved. Loose coins stay in quantity and on the offer.
        near(saved(&pop, 9), 7.0);
        near(quantity(&pop, 9), 5.4);
        near(quantity(&pop, 8), 0.5);
        near(offered(&offers, 9), 5.4);
        near(offered(&offers, 8), 0.5);
        near(offered(&offers, 4), 7.0);
    }

    #[test]
    fn a_short_coin_stack_stays_offered_and_common_is_reserved() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 4.0);
        stock(&mut pop, 4, 3.0);
        stock(&mut pop, 9, 0.5);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(3.0, vec![target(4, 1.0)]));
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 0.5);
        near(offered(&offers, 9), 0.5);
        near(reserved(&pop, 4), 3.0);
        near(offered(&offers, 4), 0.0);
    }

    #[test]
    fn satisfaction_already_covering_basic_reserves_nothing() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 10.0);
        stock(&mut pop, 4, 3.0);
        stock(&mut pop, 9, 5.0);
        let mut basic = desire(4.0, vec![target(1, 1.0)]);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);
        pop.desires[1].push(desire(3.0, vec![target(4, 1.0)]));
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 1), 0.0);
        near(reserved(&pop, 4), 3.0);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 5.0);
        near(offered(&offers, 9), 5.0);
    }

    #[test]
    fn luxury_reserves_every_level_the_stock_can_finish() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 1.0);
        stock(&mut pop, 4, 1.0);
        stock(&mut pop, 6, 100.0);
        stock(&mut pop, 9, 6.0);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(1.0, vec![target(4, 1.0)]));
        pop.desires[2].push(desire(4.0, vec![target(6, 1.0)]));
        let offers = pop.split_goods_sale_reserve(&world(vec![]));
        // One good fills its whole level. One hundred units is twenty-five levels.
        near(reserved(&pop, 6), 100.0);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 6.0);
        near(offered(&offers, 6), 0.0);
        near(offered(&offers, 9), 6.0);
    }

    #[test]
    fn luxury_stops_when_the_next_level_cannot_be_finished() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 1.0);
        stock(&mut pop, 4, 1.0);
        stock(&mut pop, 6, 4.0);
        stock(&mut pop, 9, 100.0);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(1.0, vec![target(4, 1.0)]));
        pop.desires[2].push(desire(4.0, vec![target(6, 1.0)]));
        pop.split_goods_sale_reserve(&world(vec![]));
        near(reserved(&pop, 6), 4.0);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 100.0);
    }

    #[test]
    fn a_finished_luxury_level_opens_the_next_levels_caps() {
        let mut pop = Pop::new(1);
        stock(&mut pop, 1, 1.0);
        stock(&mut pop, 4, 1.0);
        stock(&mut pop, 2, 3.0);
        stock(&mut pop, 3, 100.0);
        stock(&mut pop, 9, 5.0);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(1.0, vec![target(4, 1.0)]));
        pop.desires[2].push(desire(
            10.0,
            vec![target(3, 1.0), target(2, 2.0)],
        ));
        pop.split_goods_sale_reserve(&world(vec![]));
        // Level 1 takes all of good 2 and 4 of good 3. Level 2 cannot finish, so good 3 stops at its cap.
        near(reserved(&pop, 2), 3.0);
        near(reserved(&pop, 3), 11.5);
        near(saved(&pop, 9), 0.0);
        near(quantity(&pop, 9), 5.0);
    }
}

#[cfg(test)]
mod produce_should {
    use super::*;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::effects::ProcessEffect;
    use crate::game::factuals::Factuals;
    use crate::game::job::{Job, JobLine};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn line(process: usize, target: Option<f64>, inputs: Vec<usize>) -> JobLine {
        JobLine::new(process, target, inputs)
    }

    fn input(good: usize, amount: f64, kind: InputType, optional: bool) -> ProcessInput {
        ProcessInput::new(good, amount, false, kind, optional)
    }

    fn work(id: usize, inputs: Vec<ProcessInput>, output: Option<(usize, f64)>) -> Process {
        let mut process = Process::new(id, "work", 0);
        for input in inputs {
            process = process.with_input(input);
        }
        if let Some((good, amount)) = output {
            process = process.with_output(ProcessOutput::new(good, amount, false));
        }
        process
    }

    fn world(processes: Vec<Process>) -> Factuals {
        let mut factuals = Factuals::new();
        for process in processes {
            factuals.processes.insert(process.id, process);
        }
        factuals
    }

    fn row(pop: &Pop, good: usize) -> PopPRow {
        pop.property.get(&good).copied().unwrap_or_default()
    }

    #[test]
    fn skip_a_line_its_market_has_not_unlocked() {
        // Process 1 is locked behind tech 7. A pop holds no tech, so it
        // runs only once its market knows tech 7.
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(1, PopPRow::new(10.0));
        let mut factuals = world(vec![work(1, vec![input(1, 2.0, InputType::Destroyed, false)], Some((2, 5.0)))]);
        crate::game::techtree::lock_behind(&mut factuals, 7, &[1], &[]);
        let mut market_tech = crate::game::techtree::TechState::default();
        pop.produce_in(&factuals, Some(&market_tech));
        near(pop.job.lines[0].completed, 0.0);
        near(row(&pop, 1).quantity, 10.0);
        market_tech.unlocked.insert(7);
        pop.produce_in(&factuals, Some(&market_tech));
        near(pop.job.lines[0].completed, 3.0);
        near(row(&pop, 2).quantity, 15.0);
    }

    #[test]
    fn a_plan_spends_its_input_and_records_the_output() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property
            .insert(1, PopPRow::new(10.0).with_reserve(8.0).with_fresh(8.0));
        let factuals = world(vec![work(
            1,
            vec![input(1, 2.0, InputType::Destroyed, false)],
            Some((2, 5.0)),
        )]);
        pop.produce(&factuals);
        let spent = row(&pop, 1);
        // Two aged units go first, so four of the eight fresh units remain.
        near(spent.quantity, 4.0);
        near(spent.spent, 6.0);
        near(spent.fresh, 4.0);
        near(spent.reserved, 2.0);
        let made = row(&pop, 2);
        near(made.quantity, 15.0);
        near(made.produced, 15.0);
        near(made.fresh, 15.0);
    }

    #[test]
    fn an_idle_line_does_not_run_subsistence() {
        let mut pop = Pop::new(1);
        pop.subsistence_rate = 0.6;
        pop.property.insert(TIME, PopPRow::new(10.0));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.desires[0].push(Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(4, DesireTargetType::Consume, 1.0)],
            amount: 12.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        });
        pop.job = Job::new([line(1, Some(0.0), Vec::new()), line(9, None, Vec::new())]);
        let factuals = world(vec![work(
            1,
            vec![input(1, 1.0, InputType::Destroyed, false)],
            Some((2, 1.0)),
        )]);
        pop.produce(&factuals);
        near(row(&pop, TIME).quantity, 10.0);
        near(row(&pop, 1).quantity, 10.0);
        assert!(pop.property.get(&2).is_none());
        assert!(pop.property.get(&4).is_none());
    }

    #[test]
    fn the_second_line_uses_what_the_first_line_left() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(2.0), Vec::new()), line(2, None, Vec::new())]);
        pop.property.insert(1, PopPRow::new(10.0));
        let factuals = world(vec![
            work(
                1,
                vec![input(1, 2.0, InputType::Destroyed, false)],
                Some((3, 1.0)),
            ),
            work(
                2,
                vec![input(3, 1.0, InputType::Destroyed, false)],
                Some((4, 1.0)),
            ),
        ]);
        pop.produce(&factuals);
        near(row(&pop, 1).quantity, 6.0);
        near(row(&pop, 3).quantity, 0.0);
        near(row(&pop, 3).spent, 2.0);
        near(row(&pop, 4).quantity, 2.0);
        near(row(&pop, 4).produced, 2.0);
    }

    #[test]
    fn an_unlisted_optional_does_not_limit_the_run() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, None, Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(1, PopPRow::new(4.0));
        pop.property.insert(5, PopPRow::new(1.0));
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(5, 1.0, InputType::Destroyed, true),
            ],
            Some((2, 1.0)),
        )]);
        pop.produce(&factuals);
        near(row(&pop, 1).quantity, 0.0);
        near(row(&pop, 5).quantity, 1.0);
        near(row(&pop, 2).quantity, 4.0);
    }

    #[test]
    fn a_listed_optional_is_drawn() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, None, vec![5]), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(1, PopPRow::new(4.0));
        pop.property.insert(5, PopPRow::new(1.0));
        let factuals = world(vec![work(
            1,
            vec![
                input(1, 1.0, InputType::Destroyed, false),
                input(5, 1.0, InputType::Destroyed, true),
            ],
            Some((2, 1.0)),
        )]);
        pop.produce(&factuals);
        // The optional is spent while it lasts. It does not stop the rest of the run.
        near(row(&pop, 1).quantity, 0.0);
        near(row(&pop, 5).quantity, 0.0);
        near(row(&pop, 5).spent, 1.0);
        near(row(&pop, 2).quantity, 4.0);
        // The line records the units its runs made.
        near(pop.line_made[0], 4.0);
    }

    #[test]
    fn capital_is_set_aside_as_used() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(3.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property
            .insert(7, PopPRow::new(10.0).with_reserve(6.0).with_fresh(10.0));
        let factuals = world(vec![work(
            1,
            vec![input(7, 2.0, InputType::Capital, false)],
            None,
        )]);
        pop.produce(&factuals);
        let tool = row(&pop, 7);
        near(tool.quantity, 4.0);
        near(tool.used, 6.0);
        near(tool.spent, 0.0);
        near(tool.reserved, 0.0);
        near(tool.fresh, 4.0);
    }

    #[test]
    fn a_missing_required_factor_runs_nothing() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(TIME, PopPRow::new(5.0));
        let factuals = world(vec![work(
            1,
            vec![
                input(8, 1.0, InputType::Factor, false),
                input(TIME, 1.0, InputType::Destroyed, false),
            ],
            Some((9, 1.0)),
        )]);
        pop.produce(&factuals);
        near(row(&pop, TIME).quantity, 5.0);
        near(row(&pop, TIME).spent, 0.0);
        assert!(pop.property.get(&9).is_none());
    }

    #[test]
    fn a_good_that_is_spent_and_made_records_the_output() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        pop.property.insert(1, PopPRow::new(10.0));
        let factuals = world(vec![work(
            1,
            vec![input(1, 1.0, InputType::Destroyed, false)],
            Some((1, 3.0)),
        )]);
        pop.produce(&factuals);
        let good = row(&pop, 1);
        near(good.quantity, 14.0);
        near(good.spent, 2.0);
        near(good.produced, 6.0);
        near(good.fresh, 6.0);
    }

    #[test]
    fn a_process_effect_is_stored() {
        let mut pop = Pop::new(1);
        pop.job = Job::new([line(1, Some(2.0), Vec::new()), line(0, Some(0.0), Vec::new())]);
        let process = work(1, vec![], Some((2, 1.0))).with_effect(ProcessEffect::Development(4.0));
        pop.produce(&world(vec![process]));
        // Two iterations scale the yield of 4.
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(8.0)]);
        near(row(&pop, 2).quantity, 2.0);
    }
}

#[cfg(test)]
mod consume_should {
    use std::collections::{HashMap, HashSet};

    use super::*;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::effects::DesireEffect;
    use crate::game::factuals::Factuals;
    use crate::game::good::Good;
    use crate::game::market::Market;
    use crate::game::pop_property::PopPRow;
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn desire(amount: f64, targets: Vec<DesireTarget>) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 1,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: targets,
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn target(good: usize, efficiency: f64) -> DesireTarget {
        DesireTarget::new(good, DesireTargetType::Consume, efficiency)
    }

    fn plain(id: usize) -> Good {
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 1.0,
            tags: HashSet::new(),
            categories: vec![],
        }
    }

    fn world(goods: Vec<Good>) -> Factuals {
        let mut factuals = Factuals::new();
        for good in goods {
            factuals.goods.insert(good.id, good);
        }
        factuals
    }

    fn row(pop: &Pop, good: usize) -> PopPRow {
        pop.property.get(&good).copied().unwrap_or_default()
    }

    #[test]
    fn each_good_takes_its_share_by_price() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0), target(2, 2.0)]));
        pop.property
            .insert(1, PopPRow::new(10.0).with_reserve(8.0).with_fresh(8.0));
        pop.property.insert(2, PopPRow::new(10.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        // At equal prices the shares follow efficiency, one third and two thirds.
        // Each good gives 10/3 units. Good 1 spends two aged units and 4/3 of a fresh unit.
        near(row(&pop, 1).quantity, 20.0 / 3.0);
        near(row(&pop, 1).consumed, 10.0 / 3.0);
        near(row(&pop, 1).fresh, 20.0 / 3.0);
        near(row(&pop, 1).reserved, 14.0 / 3.0);
        near(row(&pop, 2).quantity, 20.0 / 3.0);
        near(row(&pop, 2).consumed, 10.0 / 3.0);
        near(pop.desires[0][0].satisfaction, 10.0);
    }

    #[test]
    fn an_unfinished_basic_tier_does_not_consume_common() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(5.0, vec![target(2, 1.0)]));
        pop.property
            .insert(1, PopPRow::new(6.0).with_reserve(4.0).with_fresh(2.0));
        pop.property.insert(2, PopPRow::new(5.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        let basic = row(&pop, 1);
        // Four aged units go first, so the two fresh units go as well.
        near(basic.quantity, 0.0);
        near(basic.consumed, 6.0);
        near(basic.fresh, 0.0);
        near(basic.reserved, 0.0);
        near(pop.desires[0][0].satisfaction, 6.0);
        near(row(&pop, 2).quantity, 5.0);
        near(row(&pop, 2).consumed, 0.0);
        near(pop.desires[1][0].satisfaction, 0.0);
    }

    #[test]
    fn one_unmet_basic_desire_blocks_the_next_tier() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(2.0, vec![target(1, 1.0)]));
        pop.desires[0].push(desire(2.0, vec![target(2, 1.0)]));
        pop.desires[1].push(desire(5.0, vec![target(3, 1.0)]));
        pop.property.insert(1, PopPRow::new(2.0));
        pop.property.insert(3, PopPRow::new(5.0));
        pop.consume(&world(vec![]));
        near(pop.desires[0][0].satisfaction, 2.0);
        near(pop.desires[0][1].satisfaction, 0.0);
        near(row(&pop, 3).quantity, 5.0);
    }

    #[test]
    fn an_empty_basic_tier_lets_common_fill_from_stock() {
        let mut pop = Pop::new(1);
        pop.desires[1].push(desire(4.0, vec![target(2, 1.0)]));
        pop.property.insert(2, PopPRow::new(4.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 2).quantity, 0.0);
        near(pop.desires[1][0].satisfaction, 4.0);
    }

    #[test]
    fn satisfaction_already_held_opens_the_next_tier() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(10.0, vec![target(1, 1.0)]));
        pop.desires[0][0].satisfaction = 10.0;
        pop.desires[1].push(desire(4.0, vec![target(2, 1.0)]));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.property.insert(2, PopPRow::new(4.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).quantity, 10.0);
        near(row(&pop, 2).quantity, 0.0);
        near(pop.desires[1][0].satisfaction, 4.0);
    }

    #[test]
    fn the_least_efficient_good_still_receives_its_minimum() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            12.0,
            vec![target(1, 10.0), target(2, 5.0), target(3, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(100.0));
        pop.property.insert(2, PopPRow::new(100.0));
        pop.property.insert(3, PopPRow::new(100.0));
        pop.consume(&world(vec![]));
        // Three goods: minimum 2, cap 8. Good 3 sits under its minimum, so it takes 2.
        // The other 10 follows efficiency, 20/3 and 10/3 satisfaction.
        near(row(&pop, 1).consumed, 2.0 / 3.0);
        near(row(&pop, 2).consumed, 2.0 / 3.0);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[0][0].satisfaction, 12.0);
    }

    #[test]
    fn a_zero_minimum_takes_its_share_like_any_other_good() {
        // Three goods, equal efficiency and price. Good 1 names no floor, which only
        // lets it fall under one sixth. Each good takes a third of the level.
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            6.0,
            vec![target(1, 1.0).with_min(0.0), target(2, 1.0), target(3, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.property.insert(2, PopPRow::new(10.0));
        pop.property.insert(3, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).consumed, 2.0);
        near(row(&pop, 2).consumed, 2.0);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[0][0].satisfaction, 6.0);
    }

    #[test]
    fn a_more_efficient_zero_minimum_is_taken_first() {
        // Good 1 names no floor and satisfies ten times the others, so it takes its cap.
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            6.0,
            vec![target(1, 10.0).with_min(0.0), target(2, 1.0), target(3, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.property.insert(2, PopPRow::new(10.0));
        pop.property.insert(3, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).consumed, 0.4);
        near(row(&pop, 2).consumed, 1.0);
        near(row(&pop, 3).consumed, 1.0);
        near(pop.desires[0][0].satisfaction, 6.0);
    }

    #[test]
    fn a_zero_minimum_is_taken_when_it_is_the_only_stock() {
        // The other two goods are missing, so the no-floor good fills the whole level.
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            6.0,
            vec![target(1, 1.0).with_min(0.0), target(2, 1.0), target(3, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).consumed, 6.0);
        near(pop.desires[0][0].satisfaction, 6.0);
    }

    /// A market that prices goods 1 to 3 at `prices`, in the order given.
    fn priced(prices: [f64; 3]) -> Market {
        let mut market = Market::new(1);
        for (at, price) in prices.into_iter().enumerate() {
            market.set_amv(at + 1, price);
        }
        market
    }

    /// Basic food is grain (good 1, efficiency 1) and bread (good 2, efficiency 2).
    /// Common food is bread and beer (good 3, efficiency 1.5). Both are 12 satisfaction.
    fn bread_and_beer_pop(grain: f64, bread: f64, beer: f64) -> Pop {
        let mut pop = Pop::new(1);
        let mut basic = desire(12.0, vec![target(1, 1.0), target(2, 2.0)]);
        basic.tier = 0;
        pop.desires[0].push(basic);
        pop.desires[1].push(desire(12.0, vec![target(2, 1.0), target(3, 1.5)]));
        for (good, amount) in [(1, grain), (2, bread), (3, beer)] {
            if amount > 0.0 {
                pop.property.insert(good, PopPRow::new(amount));
            }
        }
        pop
    }

    #[test]
    fn eat_what_shopping_bought_for_each_desire() {
        // Grain costs 3 a unit and bread 2, so basic costs 3 and 1 a satisfaction and
        // shopping aims at 25% grain and 75% bread. Beer costs 9 a unit, so common
        // costs 2 and 6 a satisfaction and shopping aims at 75% bread and 25% beer.
        // That buys 3 grain and 4.5 bread for basic, 9 bread and 2 beer for common.
        let market = priced([3.0, 2.0, 9.0]);
        let mut pop = bread_and_beer_pop(3.0, 13.5, 2.0);
        pop.consume_at(&world(vec![plain(1), plain(2), plain(3)]), Some(&market));
        // Basic eats its own 4.5 bread. The common bread is left for the common desire.
        near(row(&pop, 1).consumed, 3.0);
        near(row(&pop, 2).consumed, 13.5);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[0][0].satisfaction, 12.0);
        near(pop.desires[1][0].satisfaction, 12.0);
    }

    #[test]
    fn eat_the_goods_set_aside_for_each_desire_before_any_share() {
        // The shop set aside 12 grain for basic and the bread and beer for common.
        // Shares alone would send basic to the bread, but the cover says grain.
        let market = priced([3.0, 2.0, 9.0]);
        let mut pop = bread_and_beer_pop(12.0, 9.0, 2.0);
        pop.add_cover(0, 0, 1.0, 0, 12.0);
        pop.add_cover(1, 0, 1.0, 0, 9.0);
        pop.add_cover(1, 0, 1.0, 1, 3.0);
        pop.consume_at(&world(vec![plain(1), plain(2), plain(3)]), Some(&market));
        near(row(&pop, 1).consumed, 12.0);
        near(row(&pop, 2).consumed, 9.0);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[0][0].satisfaction, 12.0);
        near(pop.desires[1][0].satisfaction, 12.0);
    }

    #[test]
    fn the_cover_survives_release_holds_until_the_pop_has_eaten() {
        // The day runs reserve, shop, release holds, then eating. The cover the shop stored
        // must still be there at night, so basic does not eat the bread common was bought.
        let market = priced([3.0, 2.0, 9.0]);
        let factuals = world(vec![plain(1), plain(2), plain(3)]);
        let mut pop = bread_and_beer_pop(12.0, 9.0, 2.0);
        pop.add_cover(0, 0, 1.0, 0, 12.0);
        pop.add_cover(1, 0, 1.0, 0, 9.0);
        pop.add_cover(1, 0, 1.0, 1, 3.0);
        pop.release_holds();
        near(pop.cover_slot(0, 0, 1.0, 0), 12.0);
        near(pop.cover_slot(1, 0, 1.0, 0), 9.0);
        pop.consume_at(&factuals, Some(&market));
        near(row(&pop, 1).consumed, 12.0);
        near(row(&pop, 2).consumed, 9.0);
        near(row(&pop, 3).consumed, 2.0);
        near(pop.desires[1][0].satisfaction, 12.0);
        // Eating clears the cover, so the next morning starts without it.
        near(pop.cover_slot(0, 0, 1.0, 0), 0.0);
        near(pop.cover_slot(1, 0, 1.0, 0), 0.0);
        near(pop.desire_hold_at(1, 0, 1.0), 0.0);
    }

    #[test]
    fn a_level_short_by_rounding_dust_lets_the_next_tier_be_eaten() {
        // Basic sits 1e-14 under its amount, which is met within the tolerance the reserve
        // uses. Common is eaten instead of being gated out.
        let mut pop = Pop::new(1);
        let mut basic = desire(3.0, vec![target(1, 1.0)]);
        basic.tier = 0;
        basic.satisfaction = 3.0 - 1e-14;
        pop.desires[0].push(basic);
        pop.desires[1].push(desire(5.0, vec![target(2, 1.0)]));
        pop.property.insert(2, PopPRow::new(5.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        near(pop.desires[1][0].satisfaction, 5.0);
        near(row(&pop, 2).consumed, 5.0);
    }

    #[test]
    fn a_reserve_stores_the_cover_each_good_was_held_for() {
        let market = priced([3.0, 2.0, 9.0]);
        let factuals = world(vec![plain(1), plain(2), plain(3)]);
        let mut pop = bread_and_beer_pop(3.0, 13.5, 2.0);
        pop.split_priced_goods(&factuals, Some(&market));
        // Basic holds 3 grain and 9 bread satisfaction. Common holds 9 bread and 3 beer.
        near(pop.cover_slot(0, 0, 1.0, 0), 3.0);
        near(pop.cover_slot(0, 0, 1.0, 1), 9.0);
        near(pop.cover_slot(1, 0, 1.0, 0), 9.0);
        near(pop.cover_slot(1, 0, 1.0, 1), 3.0);
    }

    #[test]
    fn eat_each_desire_by_the_same_shares_as_the_morning_reserve() {
        let market = priced([3.0, 2.0, 9.0]);
        let factuals = world(vec![plain(1), plain(2), plain(3)]);
        let mut pop = bread_and_beer_pop(3.0, 13.5, 2.0);
        pop.split_priced_goods(&factuals, Some(&market));
        // Everything held is spoken for, and nothing is left to sell.
        near(row(&pop, 1).reserved, 3.0);
        near(row(&pop, 2).reserved, 13.5);
        near(row(&pop, 3).reserved, 2.0);
        near(pop.desire_hold_at(0, 0, 1.0), 12.0);
        near(pop.desire_hold_at(1, 0, 1.0), 12.0);
    }

    #[test]
    fn a_basic_desire_with_no_grain_eats_the_bread_it_has() {
        // No grain is held, so basic takes all of its 12 from the bread, 6 units.
        // Common is left 7.5 bread and beer, and the bread is under its 9 aim.
        let market = priced([3.0, 2.0, 9.0]);
        let mut pop = bread_and_beer_pop(0.0, 13.5, 2.0);
        pop.consume_at(&world(vec![plain(1), plain(2), plain(3)]), Some(&market));
        near(row(&pop, 2).consumed, 13.5);
        near(pop.desires[0][0].satisfaction, 12.0);
        near(pop.desires[1][0].satisfaction, 7.5 + 3.0);
    }

    #[test]
    fn a_short_basic_desire_eats_before_common_runs() {
        let market = priced([3.0, 2.0, 9.0]);
        let mut pop = bread_and_beer_pop(0.0, 3.0, 2.0);
        pop.consume_at(&world(vec![plain(1), plain(2), plain(3)]), Some(&market));
        near(row(&pop, 2).consumed, 3.0);
        near(pop.desires[0][0].satisfaction, 6.0);
        // Basic is not covered, so common eats nothing.
        near(row(&pop, 3).quantity, 2.0);
        near(pop.desires[1][0].satisfaction, 0.0);
    }

    #[test]
    fn every_desire_takes_its_share_before_any_takes_more() {
        // Both want bread. The first also wants beer, which is missing. Its share
        // of the bread is half, not the whole cap, so the second still gets its half.
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(8.0, vec![target(1, 1.0), target(2, 1.0)]));
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.property.insert(1, PopPRow::new(8.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        near(pop.desires[0][0].satisfaction, 4.0);
        near(pop.desires[0][1].satisfaction, 4.0);
        near(row(&pop, 1).quantity, 0.0);
    }

    #[test]
    fn a_later_level_still_stops_at_the_cap() {
        let mut pop = Pop::new(1);
        let mut luxury = desire(10.0, vec![target(1, 1.0), target(2, 1.0)]);
        luxury.tier = 2;
        pop.desires[0].clear();
        pop.desires.resize(3, Vec::new());
        pop.desires[2].push(luxury);
        pop.property.insert(1, PopPRow::new(100.0));
        pop.consume(&world(vec![plain(1), plain(2)]));
        // One good fills the first level alone, then the second level up to its cap of 7.5.
        near(row(&pop, 1).consumed, 10.0 + 7.5);
    }

    #[test]
    fn one_good_fills_the_first_level_alone_and_the_next_tier_follows() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(8.0, vec![target(1, 1.0), target(2, 1.0)]));
        pop.desires[1].push(desire(4.0, vec![target(3, 1.0)]));
        pop.property.insert(1, PopPRow::new(100.0));
        pop.property.insert(3, PopPRow::new(4.0));
        pop.consume(&world(vec![]));
        // The missing good leaves its share to the one held, past its cap of 6.
        near(row(&pop, 1).consumed, 8.0);
        near(pop.desires[0][0].satisfaction, 8.0);
        near(row(&pop, 3).quantity, 0.0);
        near(pop.desires[1][0].satisfaction, 4.0);
    }

    #[test]
    fn one_good_covers_a_basic_desire_alone() {
        let mut pop = Pop::new(1);
        let mut basic = desire(8.0, vec![target(1, 1.0), target(2, 1.0)]);
        basic.tier = 0;
        pop.desires[0].push(basic);
        pop.property.insert(1, PopPRow::new(100.0));
        pop.consume(&world(vec![]));
        // A basic desire has no cap below the whole desire, so the held good meets all of it.
        near(row(&pop, 1).consumed, 8.0);
        near(pop.desires[0][0].satisfaction, 8.0);
    }

    #[test]
    fn an_efficiency_tie_consumes_the_lower_good_id() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(2, 1.0), target(1, 1.0)]));
        pop.property.insert(1, PopPRow::new(2.0));
        pop.property.insert(2, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        near(row(&pop, 1).quantity, 0.0);
        near(row(&pop, 2).quantity, 8.0);
        near(pop.desires[0][0].satisfaction, 4.0);
    }

    #[test]
    fn a_consumed_good_adds_its_decay_results() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.property.insert(1, PopPRow::new(4.0));
        let mut good = plain(1);
        good.decay_result.insert(7, 0.5);
        pop.consume(&world(vec![good]));
        near(row(&pop, 1).quantity, 0.0);
        near(row(&pop, 1).consumed, 4.0);
        near(row(&pop, 7).quantity, 2.0);
        near(row(&pop, 7).produced, 0.0);
    }

    #[test]
    fn a_use_target_is_set_aside() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(
            4.0,
            vec![DesireTarget::new(1, DesireTargetType::Use, 1.0)],
        ));
        pop.property.insert(1, PopPRow::new(10.0).with_fresh(10.0));
        let mut good = plain(1);
        good.decay_result.insert(7, 1.0);
        pop.consume(&world(vec![good]));
        let tool = row(&pop, 1);
        near(tool.quantity, 6.0);
        near(tool.used, 4.0);
        near(tool.consumed, 0.0);
        near(tool.fresh, 6.0);
        assert!(pop.property.get(&7).is_none());
        near(pop.desires[0][0].satisfaction, 4.0);
    }

    #[test]
    fn luxury_repeats_until_a_level_cannot_be_finished() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[0][0].satisfaction = 1.0;
        pop.desires[1].push(desire(1.0, vec![target(2, 1.0)]));
        pop.desires[1][0].satisfaction = 1.0;
        pop.desires[2].push(desire(4.0, vec![target(3, 1.0).with_cap(1.0)]));
        pop.property.insert(1, PopPRow::new(5.0));
        pop.property.insert(3, PopPRow::new(10.0));
        pop.consume(&world(vec![]));
        // Two full levels take eight. The third level takes the two that remain.
        near(row(&pop, 1).quantity, 5.0);
        near(row(&pop, 3).quantity, 0.0);
        near(row(&pop, 3).consumed, 10.0);
        near(pop.desires[2][0].satisfaction, 10.0);
    }

    #[test]
    fn an_unmet_common_tier_holds_luxury() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(1.0, vec![target(1, 1.0)]));
        pop.desires[1].push(desire(4.0, vec![target(2, 1.0)]));
        pop.desires[2].push(desire(4.0, vec![target(3, 1.0)]));
        pop.property.insert(1, PopPRow::new(1.0));
        pop.property.insert(2, PopPRow::new(1.0));
        pop.property.insert(3, PopPRow::new(4.0));
        pop.consume(&world(vec![]));
        near(pop.desires[0][0].satisfaction, 1.0);
        // Common eats the one unit it holds and is still short.
        near(pop.desires[1][0].satisfaction, 1.0);
        near(row(&pop, 2).quantity, 0.0);
        near(row(&pop, 3).quantity, 4.0);
        near(pop.desires[2][0].satisfaction, 0.0);
    }

    #[test]
    fn a_met_desire_records_its_bonus() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[0][0].effect.push(DesireEffect::Development(5.0, true));
        pop.desires[0][0]
            .effect
            .push(DesireEffect::Satisfaction(2.0, true));
        pop.property.insert(1, PopPRow::new(4.0));
        pop.consume(&world(vec![plain(1)]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(5.0)]);
    }

    #[test]
    fn an_unmet_desire_records_its_malus() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[0][0].effect.push(DesireEffect::Birthrate(0.2, false));
        pop.consume(&world(vec![]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Birthrate(-0.2)]);
    }

    #[test]
    fn a_half_met_bonus_keeps_half_its_rate() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[0][0].effect.push(DesireEffect::Development(8.0, true));
        pop.property.insert(1, PopPRow::new(2.0));
        pop.consume(&world(vec![plain(1)]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(4.0)]);
    }

    #[test]
    fn an_unsatisfied_bonus_is_left_out() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[0][0].effect.push(DesireEffect::Development(5.0, true));
        pop.consume(&world(vec![]));
        assert!(pop.stored_effects.is_empty());
    }

    #[test]
    fn luxury_development_keeps_levels_past_the_first() {
        let mut pop = Pop::new(1);
        pop.desires[2].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[2][0].satisfaction = 8.0;
        pop.desires[2][0].effect.push(DesireEffect::Development(3.0, true));
        pop.consume(&world(vec![]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(6.0)]);
    }

    #[test]
    fn common_development_stops_at_one_level() {
        let mut pop = Pop::new(1);
        pop.desires[1].push(desire(4.0, vec![target(1, 1.0)]));
        pop.desires[1][0].satisfaction = 8.0;
        pop.desires[1][0].effect.push(DesireEffect::Development(3.0, true));
        pop.consume(&world(vec![]));
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(3.0)]);
    }
}

#[cfg(test)]
mod growth_phase_should {
    use super::{Pop, PopEffect};
    use crate::game::factuals::Factuals;
    use crate::game::household::{DemographicRates, Household, HouseholdTarget};
    use crate::game::sentiment::Sentiment;
    use crate::game::species::Species;

    fn tick(household: Household, rates: &DemographicRates, factuals: &Factuals) -> Household {
        let mut household = household;
        household.update(rates, factuals.config.pop.turn_length, &factuals.config.pop);
        household
    }

    fn pop_at(count: f64) -> Pop {
        let mut pop = Pop::new(1);
        pop.demographics.household = Household::with_count(count);
        pop
    }

    #[test]
    fn a_content_pop_follows_the_baseline_for_one_year() {
        let factuals = Factuals::new();
        let mut pop = pop_at(10.0);
        let expected = tick(pop.demographics.household, &DemographicRates::baseline(), &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
    }

    #[test]
    fn a_zero_species_bundle_keeps_the_baseline_partnership() {
        let factuals = Factuals::new().with_species(Species::new(0, "human"));
        let mut pop = pop_at(10.0);
        pop.demographics.species = 0;
        let expected = tick(pop.demographics.household, &DemographicRates::baseline(), &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
    }

    #[test]
    fn hope_scales_births_per_woman() {
        let factuals = Factuals::new().with_species(Species::new(0, "human"));
        let mut pop = pop_at(10.0);
        pop.demographics.species = 0;
        pop.sentiment = Sentiment::from_parts(0.0, 0.0, 0.0, 0.0, 1.0);
        let mut rates = DemographicRates::baseline();
        rates.birth_per_woman *= 1.25;
        let expected = tick(pop.demographics.household, &rates, &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
    }

    #[test]
    fn stored_birth_and_mortality_are_applied_and_removed() {
        let factuals = Factuals::new();
        let mut pop = pop_at(10.0);
        pop.stored_effects = vec![
            PopEffect::Birthrate(0.1),
            PopEffect::Mortality(HouseholdTarget::INFANTS, 0.2),
            PopEffect::Development(2.0),
        ];
        let mut rates = DemographicRates::baseline();
        rates.birth_per_woman += 0.1;
        rates.apply_mortality(HouseholdTarget::INFANTS, 0.2);
        let expected = tick(pop.demographics.household, &rates, &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(2.0)]);
    }

    #[test]
    fn a_pop_under_one_household_skips_the_tick() {
        let factuals = Factuals::new();
        let mut pop = pop_at(0.5);
        pop.stored_effects = vec![PopEffect::Birthrate(0.1)];
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household.count, 0.5);
        assert_eq!(pop.stored_effects, vec![PopEffect::Birthrate(0.1)]);
    }

    #[test]
    fn turn_length_comes_from_config() {
        let mut factuals = Factuals::new();
        factuals.config.pop.turn_length = 4.0;
        let mut pop = pop_at(10.0);
        let expected = tick(pop.demographics.household, &DemographicRates::baseline(), &factuals);
        pop.growth_phase(&factuals);
        assert_eq!(pop.demographics.household, expected);
    }

    #[test]
    fn growth_records_the_population_before_the_tick() {
        let factuals = Factuals::new();
        let mut pop = pop_at(10.0);
        let before = pop.demographics.total_population();
        pop.growth_phase(&factuals);
        assert_eq!(pop.pre_growth_population, before);
    }

    #[test]
    fn growth_records_the_change_in_households_and_survives_the_rescale() {
        let factuals = Factuals::new();
        let mut pop = pop_at(10.0);
        pop.growth_phase(&factuals);
        let change = pop.demographics.household.count - 10.0;
        assert_eq!(pop.records.growth_households, change);
        pop.rescale();
        assert_eq!(pop.records.growth_households, change);
    }

    #[test]
    fn a_pop_under_one_household_records_no_growth() {
        let factuals = Factuals::new();
        let mut pop = pop_at(0.5);
        pop.records.growth_households = 3.0;
        pop.growth_phase(&factuals);
        assert_eq!(pop.records.growth_households, 0.0);
    }
}

#[cfg(test)]
mod apply_demographic_changes_should {
    use super::Pop;
    use crate::game::culture::Culture;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{DemoDesire, Desire, DesireEffect, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::household::Household;
    use crate::game::scalingfactor::ScalingFactor;
    use crate::game::species::Species;

    fn target(good: usize, efficiency: f64) -> DesireTarget {
        DesireTarget::new(good, DesireTargetType::Consume, efficiency)
    }

    fn pop_desire(source: DemographicSource, goods: Vec<DesireTarget>, amount: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source,
            demo_desire_id: 1,
            priority: 3,
            target: goods,
            amount,
            satisfaction: 4.0,
            category: None,
            effect: vec![DesireEffect::Satisfaction(2.0, true)],
            scalar: ScalingFactor::Household(1.0),
            decay: 0.0,
        }
    }

    #[test]
    fn a_changed_amount_is_scaled_and_satisfaction_stays() {
        let demo = DemoDesire::new(1)
            .with_tier(0)
            .with_scalar(ScalingFactor::Household(1.0))
            .with_good(target(1, 1.0))
            .with_amount(2.0);
        let factuals = Factuals::new().with_species(Species::new(0, "human").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.demographics.species = 0;
        pop.demographics.household = Household::with_count(10.0);
        pop.desires[0].push(pop_desire(
            DemographicSource::Species(0),
            vec![target(1, 1.0)],
            10.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[0][0].amount, 20.0);
        assert_eq!(pop.desires[0][0].satisfaction, 4.0);
        assert_eq!(
            pop.desires[0][0].effect,
            vec![DesireEffect::Satisfaction(2.0, true)]
        );
        assert_eq!(pop.desires[0][0].priority, 3);
    }

    #[test]
    fn a_changed_bucket_replaces_the_goods() {
        let demo = DemoDesire::new(1)
            .with_tier(0)
            .with_good(target(1, 1.0))
            .with_good(target(3, 4.0));
        let factuals = Factuals::new().with_species(Species::new(0, "human").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.desires[0].push(pop_desire(
            DemographicSource::Species(0),
            vec![target(1, 9.0), target(2, 9.0)],
            1.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[0][0].target[0].good, 1);
        assert_eq!(pop.desires[0][0].target[0].efficiency, 1.0);
        assert_eq!(pop.desires[0][0].target[1].good, 3);
        assert_eq!(pop.desires[0][0].target[1].efficiency, 4.0);
        assert_eq!(pop.desires[0][0].satisfaction, 4.0);
    }

    #[test]
    fn a_reordered_bucket_is_replaced() {
        let demo = DemoDesire::new(1)
            .with_tier(0)
            .with_good(target(2, 1.0))
            .with_good(target(1, 6.0));
        let factuals = Factuals::new().with_species(Species::new(0, "human").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.desires[0].push(pop_desire(
            DemographicSource::Species(0),
            vec![target(1, 9.0), target(2, 9.0)],
            1.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[0][0].target[0].good, 2);
        assert_eq!(pop.desires[0][0].target[1].good, 1);
        assert_eq!(pop.desires[0][0].target[1].efficiency, 6.0);
    }

    #[test]
    fn the_same_goods_keep_the_pop_bucket() {
        let demo = DemoDesire::new(1)
            .with_tier(0)
            .with_good(target(1, 1.0))
            .with_good(target(2, 1.0));
        let factuals = Factuals::new().with_species(Species::new(0, "human").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.desires[0].push(pop_desire(
            DemographicSource::Species(0),
            vec![target(1, 9.0), target(2, 8.0)],
            1.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[0][0].target[0].efficiency, 9.0);
        assert_eq!(pop.desires[0][0].target[1].efficiency, 8.0);
        assert_eq!(pop.desires[0][0].amount, 1.0);
    }

    #[test]
    fn a_missing_demographic_desire_is_left_as_it_is() {
        let factuals = Factuals::new();
        let mut pop = Pop::new(1);
        pop.desires[1].push(pop_desire(
            DemographicSource::Culture(4),
            vec![target(1, 3.0)],
            6.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[1][0].amount, 6.0);
        assert_eq!(pop.desires[1][0].target[0].efficiency, 3.0);
    }

    #[test]
    fn a_culture_desire_scales_with_the_pop() {
        let demo = DemoDesire::new(1)
            .with_tier(1)
            .with_scalar(ScalingFactor::Household(1.0))
            .with_good(target(5, 1.0))
            .with_amount(3.0);
        let factuals = Factuals::new().with_culture(Culture::new(2, "river").with_desire(demo));
        let mut pop = Pop::new(1);
        pop.demographics.household = Household::with_count(4.0);
        pop.desires[1].push(pop_desire(
            DemographicSource::Culture(2),
            vec![target(5, 1.0)],
            4.0,
        ));
        pop.apply_demographic_changes(&factuals);
        assert_eq!(pop.desires[1][0].amount, 12.0);
    }
}

#[cfg(test)]
mod decay_should {
    use std::collections::{HashMap, HashSet};

    use super::Pop;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::Desire;
    use crate::game::effects::PopEffect;
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::pop_property::PopPRow;
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn good(id: usize, decay_rate: f64) -> Good {
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 1.0,
            tags: HashSet::new(),
            categories: vec![],
        }
    }

    fn desire(amount: f64, satisfaction: f64, decay: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 1,
            target: vec![],
            amount,
            satisfaction,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay,
        }
    }

    #[test]
    fn wear_each_used_member_of_a_bucket_by_its_own_wear() {
        // Wood wears 0.10 and iron 0.04. A used unit is left out of the
        // night's rot, so only the idle wood rots, 2% of 1.
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.02).with_wear_rate(0.10));
        factuals.goods.insert(2, good(2, 0.02).with_wear_rate(0.04));
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(1.0).with_used(1.0));
        pop.property.insert(2, PopPRow::new(0.0).with_used(1.0));
        pop.decay_goods(&factuals);
        near(pop.property[&1].quantity, 1.88);
        near(pop.property[&1].lost, 0.12);
        near(pop.property[&2].quantity, 0.96);
        near(pop.property[&2].lost, 0.04);
    }

    #[test]
    fn a_used_exposure_good_with_no_wear_does_not_wear_or_rot() {
        let mut factuals = Factuals::new();
        let mut kind = good(1, 0.5);
        kind.tags.insert(GoodTag::Exposure);
        factuals.goods.insert(1, kind);
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(1.0).with_used(1.0));
        pop.decay_goods(&factuals);
        near(pop.property[&1].quantity, 2.0);
        near(pop.property[&1].lost, 0.0);
    }

    #[test]
    fn aging_stock_rots_and_fresh_stays() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.25));
        let mut pop = Pop::new(1);
        pop.property.insert(
            1,
            PopPRow::new(10.0)
                .with_fresh(6.0)
                .with_consumed(3.0)
                .with_reserve(2.0),
        );
        pop.decay_goods(&factuals);
        let row = pop.property.get(&1).unwrap();
        near(row.quantity, 9.0);
        near(row.fresh, 6.0);
        near(row.lost, 1.0);
        near(row.consumed, 3.0);
        near(row.reserved, 2.0);
    }

    #[test]
    fn a_zero_rate_keeps_the_stock() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.0));
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(10.0));
        pop.decay_goods(&factuals);
        let row = pop.property.get(&1).unwrap();
        near(row.quantity, 10.0);
        near(row.lost, 0.0);
    }

    #[test]
    fn excess_time_is_lost() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(TIME, good(TIME, 1.0));
        let mut pop = Pop::new(1);
        pop.property.insert(TIME, PopPRow::new(12.0));
        pop.decay_goods(&factuals);
        let row = pop.property.get(&TIME).unwrap();
        near(row.quantity, 0.0);
        near(row.lost, 12.0);
    }

    #[test]
    fn an_owned_exposure_good_stays_whole() {
        let mut kind = good(1, 1.0);
        kind.tags.insert(GoodTag::Exposure);
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, kind);
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(10.0));
        pop.decay_goods(&factuals);
        let row = pop.property.get(&1).unwrap();
        near(row.quantity, 10.0);
        near(row.lost, 0.0);
    }

    #[test]
    fn rot_credits_the_decay_result() {
        let mut kind = good(1, 1.0);
        kind.decay_result.insert(2, 0.5);
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, kind);
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(4.0));
        pop.decay_goods(&factuals);
        near(pop.property.get(&1).unwrap().quantity, 0.0);
        near(pop.property.get(&1).unwrap().lost, 4.0);
        near(pop.property.get(&2).unwrap().quantity, 2.0);
    }

    #[test]
    fn used_returns_and_then_rots() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.5));
        let mut pop = Pop::new(1);
        pop.property
            .insert(1, PopPRow::new(4.0).with_fresh(2.0).with_used(6.0));
        pop.decay_goods(&factuals);
        let row = pop.property.get(&1).unwrap();
        near(row.quantity, 6.0);
        near(row.used, 0.0);
        near(row.fresh, 2.0);
        near(row.lost, 4.0);
    }

    #[test]
    fn a_bonus_good_is_added_after_the_rot() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(4, good(4, 1.0));
        let mut pop = Pop::new(1);
        pop.property.insert(4, PopPRow::new(10.0));
        pop.stored_effects = vec![
            PopEffect::BonusGood { good: 4, amount: 1.5 },
            PopEffect::Development(2.0),
        ];
        pop.decay_goods(&factuals);
        let row = pop.property.get(&4).unwrap();
        near(row.quantity, 1.5);
        near(row.lost, 10.0);
        assert_eq!(pop.stored_effects, vec![PopEffect::Development(2.0)]);
    }

    #[test]
    fn satisfaction_is_kept_by_one_minus_decay() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(10.0, 10.0, 0.2));
        pop.desires[1].push(desire(8.0, 4.0, 1.0));
        pop.desires[2].push(desire(6.0, 3.0, 0.0));
        pop.decay_desires();
        near(pop.desires[0][0].satisfaction, 8.0);
        near(pop.desires[1][0].satisfaction, 0.0);
        near(pop.desires[2][0].satisfaction, 3.0);
        assert_eq!(pop.desires[0][0].amount, 10.0);
        assert_eq!(pop.desires[1][0].amount, 8.0);
        assert_eq!(pop.desires[2][0].amount, 6.0);
    }
}

#[cfg(test)]
mod rescale_should {
    use super::Pop;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::household::Household;
    use crate::game::job::JobLine;
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn desire(amount: f64, satisfaction: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 1,
            target: vec![DesireTarget::new(1, DesireTargetType::Consume, 9.0)],
            amount,
            satisfaction,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay: 0.0,
        }
    }

    fn pop_of(count: f64, recorded: f64) -> Pop {
        let mut pop = Pop::new(1);
        pop.demographics.household = Household::with_count(count);
        pop.pre_growth_population = recorded;
        pop
    }

    #[test]
    fn a_larger_pop_raises_plans_and_desire_amounts() {
        let mut pop = pop_of(3.0, 10.0);
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, None, vec![]);
        pop.desires[0].push(desire(20.0, 8.0));
        pop.desires[1].push(desire(10.0, 4.0));
        pop.rescale();
        near(pop.job.lines[0].target.unwrap(), 6.0);
        assert!(pop.job.lines[1].target.is_none());
        near(pop.desires[0][0].amount, 30.0);
        near(pop.desires[0][0].satisfaction, 8.0);
        near(pop.desires[0][0].target[0].efficiency, 9.0);
        near(pop.desires[1][0].amount, 15.0);
        near(pop.pre_growth_population, 15.0);
        pop.rescale();
        near(pop.job.lines[0].target.unwrap(), 6.0);
        near(pop.desires[0][0].amount, 30.0);
    }

    #[test]
    fn a_smaller_pop_lowers_them() {
        let mut pop = pop_of(1.0, 10.0);
        pop.job.lines[0] = JobLine::new(1, Some(2.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(0.0), vec![]);
        pop.desires[0].push(desire(8.0, 3.0));
        pop.rescale();
        near(pop.job.lines[0].target.unwrap(), 1.0);
        near(pop.job.lines[1].target.unwrap(), 0.0);
        near(pop.desires[0][0].amount, 4.0);
        near(pop.desires[0][0].satisfaction, 3.0);
    }

    #[test]
    fn the_same_population_keeps_the_values() {
        let mut pop = pop_of(2.0, 10.0);
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.desires[0].push(desire(20.0, 8.0));
        pop.rescale();
        near(pop.job.lines[0].target.unwrap(), 4.0);
        near(pop.desires[0][0].amount, 20.0);
        near(pop.desires[0][0].satisfaction, 8.0);
    }
}

#[cfg(test)]
mod record_keeping_should {
    use super::Pop;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::Desire;
    use crate::game::pop_property::PopPRow;
    use crate::game::scalingfactor::ScalingFactor;

    fn desire(satisfaction: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 1,
            target: vec![],
            amount: 10.0,
            satisfaction,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay: 0.0,
        }
    }

    #[test]
    fn satisfaction_is_summed_and_the_day_flows_clear() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(desire(4.0));
        pop.desires[2].push(desire(6.0));
        pop.property.insert(
            1,
            PopPRow::new(7.0)
                .with_produced(4.0)
                .with_consumed(1.0)
                .with_spent(2.0)
                .with_lost(0.5)
                .with_fresh(3.0)
                .with_reserve(2.0)
                .with_used(1.0),
        );
        pop.record_keeping();
        assert_eq!(pop.records.satisfaction, 10.0);
        let row = pop.property[&1];
        assert_eq!(row.quantity, 7.0);
        assert_eq!(row.produced, 0.0);
        assert_eq!(row.consumed, 0.0);
        assert_eq!(row.spent, 0.0);
        assert_eq!(row.lost, 0.0);
        assert_eq!(row.fresh, 0.0);
        assert_eq!(row.reserved, 0.0);
        assert_eq!(row.used, 1.0);
    }

    #[test]
    fn sold_survives_until_the_next_market_day() {
        let mut pop = Pop::new(1);
        pop.property.insert(1, PopPRow::new(4.0).with_sold(3.0).with_consumed(1.0));
        pop.record_keeping();
        assert_eq!(pop.property[&1].sold, 3.0);
        assert_eq!(pop.property[&1].consumed, 0.0);
        pop.clear_sold();
        assert_eq!(pop.property[&1].sold, 0.0);
    }

    #[test]
    fn a_pop_with_no_desires_is_fully_satisfied() {
        let mut pop = Pop::new(1);
        pop.record_keeping();
        assert!(pop.records.satisfaction.is_infinite());
    }
}

#[cfg(test)]
mod plan_votes_should {
    use std::collections::HashSet;

    use super::{line_value, plan_votes, Pop, PopPRow};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::effects::DesireEffect;
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::job::JobLine;
    use crate::game::market::{Market, MarketGood};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::scalingfactor::ScalingFactor;

    /// # Craft
    ///
    /// One iteration takes 1 time and, when `input` is above 0, destroys that
    /// much of good 2. It makes `output` of good 1. At a price of 1 the profit
    /// per unit of time is `output - input`.
    fn craft(output: f64, input: f64) -> Process {
        let mut process = Process::new(1, "craft", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false));
        if input > 0.0 {
            process = process.with_input(ProcessInput::new(2, input, false, InputType::Destroyed, false));
        }
        process.with_output(ProcessOutput::new(1, output, false))
    }

    /// # Line
    ///
    /// A job line that finished `completed` iterations of process 1.
    ///
    /// The target is one iteration, so this line already has time.
    fn line(completed: f64) -> JobLine {
        let mut line = JobLine::new(1, Some(1.0), vec![]);
        line.completed = completed;
        line
    }

    /// # Held
    ///
    /// A pop whose good 1 row has this stock, use, and rot.
    ///
    /// `living` is the previous standard of living and the latest one. The
    /// change is the latest minus the previous. `None` leaves no samples.
    fn held(stock: f64, consumed: f64, lost: f64, living: Option<(f64, f64)>) -> Pop {
        let mut pop = Pop::new(1);
        if stock != 0.0 || consumed != 0.0 || lost != 0.0 {
            pop.property.insert(1, PopPRow::new(stock).with_consumed(consumed).with_lost(lost));
        }
        if let Some((earlier, later)) = living {
            pop.sol_samples.push_back(earlier);
            pop.sol_samples.push_back(later);
        }
        pop
    }

    /// # Market For
    ///
    /// A market where good 1 has this salability.
    fn market_for(salability: f64) -> Market {
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood::new().with_salability(salability));
        market
    }

    /// # Book
    ///
    /// A market where good 1 has this salability, sought, and volume.
    fn book(salability: f64, sought: f64, volume: f64) -> Market {
        let mut market = market_for(salability);
        let row = market.goods.get_mut(&1).unwrap();
        row.sought = sought;
        row.volume = volume;
        market
    }

    /// # Ask
    ///
    /// The planning direction for this pop, recipe, and finished iterations.
    ///
    /// `market` prices the goods and supplies salability. `None` uses the
    /// default salability. `bar` is the subsistence value an expansion has to
    /// beat. Returns +1, 0, or -1.
    fn ask(
        pop: &Pop, process: &Process, completed: f64, market: Option<&Market>, bar: f64,
    ) -> i32 {
        plan_votes(pop, process, &line(completed), market, &Factuals::new(), bar, None).direction
    }

    #[test]
    fn one_vote_holds() {
        let quiet = Pop::new(1);
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        // Nothing has been made, so luck, rot, and price stay quiet. Paper profit is the only yay.
        assert_eq!(ask(&quiet, &craft(4.0, 0.0), 0.0, Some(&band), 0.0), 0);
        // A paper loss is the only nay.
        assert_eq!(ask(&quiet, &craft(1.0, 2.0), 0.0, Some(&band), 0.0), 0);
        // A rise under one point stays quiet, so paper profit is still the only vote.
        let small = held(0.0, 0.0, 0.0, Some((5.0, 5.9)));
        assert_eq!(ask(&small, &craft(4.0, 0.0), 0.0, Some(&band), 0.0), 0);
        // A whole point either way is one vote on a break-even recipe, and one vote holds.
        let rose = held(0.0, 0.0, 0.0, Some((5.0, 6.0)));
        assert_eq!(ask(&rose, &craft(1.0, 1.0), 0.0, Some(&band), 0.0), 0);
        let fell = held(0.0, 0.0, 0.0, Some((6.0, 5.0)));
        assert_eq!(ask(&fell, &craft(1.0, 1.0), 0.0, Some(&band), 0.0), 0);
    }

    #[test]
    fn two_votes_move() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        // Profit and a whole point of living are two yays, and the recipe beats the bar.
        let rose = held(0.0, 0.0, 0.0, Some((5.0, 6.0)));
        assert_eq!(ask(&rose, &craft(4.0, 0.0), 0.0, Some(&band), 0.0), 1);
        // A paper loss and a whole point drop are two nays.
        let fell = held(0.0, 0.0, 0.0, Some((6.0, 5.0)));
        assert_eq!(ask(&fell, &craft(1.0, 2.0), 0.0, Some(&band), 0.0), -1);
        // The market is taking the good. Nothing has been made, so rot stays quiet.
        let hot = market_for(0.81);
        assert_eq!(ask(&Pop::new(1), &craft(4.0, 0.0), 0.0, Some(&hot), 0.0), 1);
        // A cold market joins a paper loss.
        let cold = market_for(0.39);
        assert_eq!(ask(&Pop::new(1), &craft(1.0, 2.0), 0.0, Some(&cold), 0.0), -1);
    }

    #[test]
    fn living_follows_the_earlier_mean() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        let even = craft(1.0, 1.0);
        // Each step is under a point. Today is still a point under the earlier mean.
        let mut slow = Pop::new(1);
        for sample in [6.0, 6.0, 5.5, 5.5, 4.6] {
            slow.sol_samples.push_back(sample);
        }
        let grind = plan_votes(&slow, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(grind.living, -1);
        // Two full points under the mean contracts a break-even line.
        let mut drop = Pop::new(1);
        for sample in [8.0, 8.0, 6.0] {
            drop.sol_samples.push_back(sample);
        }
        let deep = plan_votes(&drop, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(deep.living, -2);
        assert_eq!(deep.direction, -1);
        // A deeper drop does not vote past two.
        let mut crash = Pop::new(1);
        for sample in [8.0, 8.0, 4.0] {
            crash.sol_samples.push_back(sample);
        }
        let capped = plan_votes(&crash, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(capped.living, -2);
        // Two points above the mean is still one yay, so the line holds.
        let mut rise = Pop::new(1);
        for sample in [2.0, 2.0, 4.0] {
            rise.sol_samples.push_back(sample);
        }
        let up = plan_votes(&rise, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(up.living, 1);
        assert_eq!(up.direction, 0);
    }

    /// # Level Desire
    ///
    /// A desire of amount 5 with no satisfaction effects.
    fn level_desire(id: usize) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: id,
            priority: 0,
            target: vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)],
            amount: 5.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    #[test]
    fn living_under_basic_needs_adds_one_nay() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        let even = craft(1.0, 1.0);
        // Two basic desires and one common. Full basic needs record 2.
        let mut low = Pop::new(1);
        low.desires[0].push(level_desire(1));
        low.desires[0].push(level_desire(2));
        low.desires[1].push(level_desire(3));
        assert_eq!(low.basic_living_potential(), 2.0);
        // Flat, and this is the first short day. The trend is quiet, so living is the one nay.
        for sample in [1.0, 1.0, 1.0] {
            low.sol_samples.push_back(sample);
        }
        low.days_below_basic = 1;
        let flat = plan_votes(&low, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(flat.living, -1);
        assert_eq!(flat.direction, 0);
        // The same flat reading, three days short. The count is the nay.
        low.days_below_basic = 3;
        let longer = plan_votes(&low, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(longer.living, -3);
        assert_eq!(longer.direction, -1);
        // A rise that is still under full basic needs does not expand.
        let mut climbing = Pop::new(1);
        climbing.desires[0].push(level_desire(1));
        climbing.desires[0].push(level_desire(2));
        for sample in [0.5, 0.5, 1.5] {
            climbing.sol_samples.push_back(sample);
        }
        climbing.days_below_basic = 1;
        let rising = plan_votes(&climbing, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(rising.living, -1);
        assert_eq!(rising.direction, 0);
        // Today at full basic needs leaves the trend in charge. A stale count does not vote.
        let mut steady = Pop::new(1);
        steady.desires[0].push(level_desire(1));
        steady.desires[0].push(level_desire(2));
        for sample in [2.0, 2.0, 2.0] {
            steady.sol_samples.push_back(sample);
        }
        steady.days_below_basic = 4;
        let quiet = plan_votes(&steady, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(quiet.living, 0);
        // The drop is past the trend cap, and this is the first short day.
        let mut deep = Pop::new(1);
        deep.desires[0].push(level_desire(1));
        deep.desires[0].push(level_desire(2));
        for sample in [4.0, 4.0, 1.0] {
            deep.sol_samples.push_back(sample);
        }
        deep.days_below_basic = 1;
        let stacked = plan_votes(&deep, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(stacked.living, -3);
        assert_eq!(stacked.direction, -1);
        // A satisfaction bonus raises the basic line. The common desire does not.
        let mut bonus = level_desire(1);
        bonus.effect.push(DesireEffect::Satisfaction(2.0, true));
        let mut raised = Pop::new(1);
        raised.desires[0].push(bonus);
        raised.desires[1].push(level_desire(2));
        assert_eq!(raised.basic_living_potential(), 3.0);
        for sample in [2.0, 2.0, 2.0] {
            raised.sol_samples.push_back(sample);
        }
        raised.days_below_basic = 1;
        let short = plan_votes(&raised, &even, &line(0.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(short.living, -1);
    }

    #[test]
    fn basic_shortfall_grows_each_day_and_clears_when_met() {
        let mut pop = Pop::new(1);
        pop.desires[0].push(level_desire(1));
        pop.desires[0].push(level_desire(2));
        // Nothing is satisfied, so today is under full basic needs.
        pop.record_sol();
        assert_eq!(pop.days_below_basic, 1);
        pop.record_sol();
        assert_eq!(pop.days_below_basic, 2);
        pop.record_sol();
        assert_eq!(pop.days_below_basic, 3);
        // Both basic desires are met. The count clears.
        pop.desires[0][0].satisfaction = 5.0;
        pop.desires[0][1].satisfaction = 5.0;
        pop.record_sol();
        assert_eq!(pop.days_below_basic, 0);
    }

    #[test]
    fn salability_outside_the_band_votes() {
        let pop = Pop::new(1);
        let even = craft(1.0, 1.0);
        // The edges of the band are silent. A break-even line with no run holds.
        let high_edge = market_for(0.8);
        assert_eq!(ask(&pop, &even, 0.0, Some(&high_edge), 0.0), 0);
        let low_edge = market_for(0.4);
        assert_eq!(ask(&pop, &even, 0.0, Some(&low_edge), 0.0), 0);
        // One step outside the band is a single vote, which still holds.
        let hot = market_for(0.81);
        assert_eq!(ask(&pop, &even, 0.0, Some(&hot), 0.0), 0);
        let cold = market_for(0.39);
        assert_eq!(ask(&pop, &even, 0.0, Some(&cold), 0.0), 0);
        // No market record uses the default. That default is a full share, so it joins profit.
        assert_eq!(ask(&pop, &craft(4.0, 0.0), 0.0, None, 0.0), 1);
    }

    #[test]
    fn unsatisfied_demand_votes() {
        let pop = Pop::new(1);
        let even = craft(1.0, 1.0);
        // Buyers wanted more than traded. On a break-even line that is the only vote, so it holds.
        let short = book(0.5, 5.0, 3.0);
        let votes = plan_votes(&pop, &even, &line(0.0), Some(&short), &Factuals::new(), 0.0, None);
        assert_eq!(votes.demand, 1);
        assert_eq!(votes.direction, 0);
        // The bids were filled, so demand nays. One nay still holds.
        let filled = book(0.5, 5.0, 5.0);
        let filled_votes = plan_votes(&pop, &even, &line(0.0), Some(&filled), &Factuals::new(), 0.0, None);
        assert_eq!(filled_votes.demand, -1);
        assert_eq!(filled_votes.direction, 0);
        // No bids stay quiet. Profit alone still holds.
        let quiet = book(0.5, 0.0, 0.0);
        let quiet_votes = plan_votes(
            &pop, &craft(4.0, 0.0), &line(0.0), Some(&quiet), &Factuals::new(), 0.0, None,
        );
        assert_eq!(quiet_votes.demand, 0);
        assert_eq!(quiet_votes.direction, 0);
        // Unsatisfied demand beside profit expands.
        assert_eq!(ask(&pop, &craft(4.0, 0.0), 0.0, Some(&short), 0.0), 1);
        // A filled book beside a paper loss contracts.
        assert_eq!(ask(&pop, &craft(1.0, 2.0), 0.0, Some(&filled), 0.0), -1);
    }

    #[test]
    fn a_glut_nays_even_when_bids_are_open() {
        let pop = Pop::new(1);
        let even = craft(1.0, 1.0);
        // Buyers still want more than traded, and the offer is many times the sale.
        let mut glut = book(0.5, 84.0, 11.0);
        glut.goods.get_mut(&1).unwrap().offered = 762.0;
        let votes = plan_votes(&pop, &even, &line(0.0), Some(&glut), &Factuals::new(), 0.0, None);
        assert_eq!(votes.demand, -1);
        // The offer sold through. The open bid is the only vote, so the line holds.
        let mut short = book(0.5, 15.0, 10.0);
        short.goods.get_mut(&1).unwrap().offered = 10.0;
        let open = plan_votes(&pop, &even, &line(0.0), Some(&short), &Factuals::new(), 0.0, None);
        assert_eq!(open.demand, 1);
        assert_eq!(open.direction, 0);
    }

    #[test]
    fn luck_follows_the_sellers_own_book() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        let process = craft(10.0, 0.0);
        // Sold the whole run, and the stock is within a few of those sales.
        let mut cleared = held(10.0, 0.0, 0.0, None);
        cleared.property.get_mut(&1).unwrap().sold = 10.0;
        let yay = plan_votes(&cleared, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(yay.luck, 1);
        // The same sales against a warehouse.
        let mut piled = held(100.0, 0.0, 0.0, None);
        piled.property.get_mut(&1).unwrap().sold = 10.0;
        let heavy = plan_votes(&piled, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(heavy.luck, -1);
        // Sold a small slice of the run.
        let mut slow = held(10.0, 0.0, 0.0, None);
        slow.property.get_mut(&1).unwrap().sold = 1.0;
        let thin = plan_votes(&slow, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(thin.luck, -1);
        // Half the run sold, and the stock is not a warehouse. The band stays quiet.
        let mut mid = held(5.0, 0.0, 0.0, None);
        mid.property.get_mut(&1).unwrap().sold = 5.0;
        let band_vote = plan_votes(&mid, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(band_vote.luck, 0);
        // Nothing sold, and the stock is only this run.
        let fresh = held(10.0, 0.0, 0.0, None);
        let quiet = plan_votes(&fresh, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(quiet.luck, 0);
        // Nothing sold, and the stock is older than this run.
        let older = held(30.0, 0.0, 0.0, None);
        let old = plan_votes(&older, &process, &line(1.0), Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(old.luck, -1);
    }

    #[test]
    fn a_short_finish_nays_even_when_the_run_sold() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        let process = craft(10.0, 0.0);
        // Sold the one finished iteration. The ask was ten, so the line missed it.
        let mut pop = held(10.0, 0.0, 0.0, None);
        pop.property.get_mut(&1).unwrap().sold = 10.0;
        let mut short = line(1.0);
        short.attempted = 10.0;
        let missed = plan_votes(&pop, &process, &short, Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(missed.luck, -1);
        // The same sale, and the line finished the one iteration it was asked for.
        let mut met = line(1.0);
        met.attempted = 1.0;
        let yay = plan_votes(&pop, &process, &met, Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(yay.luck, 1);
        // Four fifths of the ask still leaves the sales check in charge.
        let mut near_ask = held(80.0, 0.0, 0.0, None);
        near_ask.property.get_mut(&1).unwrap().sold = 64.0;
        let mut almost = line(8.0);
        almost.attempted = 10.0;
        let stood = plan_votes(&near_ask, &process, &almost, Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(stood.luck, 1);
        // One iteration under that share nays, even though those units sold.
        let mut under = held(70.0, 0.0, 0.0, None);
        under.property.get_mut(&1).unwrap().sold = 70.0;
        let mut shy = line(7.0);
        shy.attempted = 10.0;
        let nays = plan_votes(&under, &process, &shy, Some(&band), &Factuals::new(), 0.0, None);
        assert_eq!(nays.luck, -1);
        // The other yays would expand. A short finish keeps the target.
        let mut rising = held(10.0, 0.0, 0.0, Some((5.0, 6.0)));
        rising.property.get_mut(&1).unwrap().sold = 10.0;
        let mut missed_run = line(1.0);
        missed_run.attempted = 10.0;
        let held_back = plan_votes(
            &rising, &process, &missed_run, Some(&market_for(0.81)), &Factuals::new(), 0.0, None,
        );
        assert_eq!(held_back.luck, -1);
        assert!(held_back.tally > 1);
        assert_eq!(held_back.direction, 0);
        // The same miss on a losing line still contracts.
        let mut losing = held(1.0, 0.0, 0.0, Some((6.0, 5.0)));
        losing.property.get_mut(&1).unwrap().sold = 1.0;
        let mut lost = line(1.0);
        lost.attempted = 10.0;
        let down = plan_votes(
            &losing, &craft(1.0, 2.0), &lost, Some(&market_for(0.39)), &Factuals::new(), 0.0, None,
        );
        assert_eq!(down.luck, -1);
        assert_eq!(down.direction, -1);
    }

    #[test]
    fn a_short_run_does_not_vote_on_luck() {
        let idle = Pop::new(1);
        // Salability of one half is the share these runs are measured against.
        let band = market_for(0.5);
        // Nothing sold, and the stock is empty, so luck stays quiet. The output is still worth
        // its price, so durability yays beside profit and the line expands.
        assert_eq!(ask(&idle, &craft(10.0, 0.0), 1.0, Some(&band), 0.0), 1);
        // The whole run was used and then rotted. Durability and decay stay quiet, so profit
        // alone holds.
        let lucky = held(0.0, 10.0, 10.0, None);
        assert_eq!(ask(&lucky, &craft(10.0, 0.0), 1.0, Some(&band), 0.0), 0);
        // No iterations finished. A pile is not a sale, and profit alone holds.
        let piled = held(100.0, 0.0, 0.0, None);
        assert_eq!(ask(&piled, &craft(10.0, 0.0), 0.0, Some(&band), 0.0), 0);
    }

    #[test]
    fn decay_and_price_vote_on_sign() {
        // Salability of one half keeps that vote quiet.
        let band = market_for(0.5);
        // The output good was used and nothing rotted. No iterations finished, so durability
        // stays quiet. That use yays beside profit, and the line expands.
        let used = held(0.0, 5.0, 0.0, None);
        assert_eq!(ask(&used, &craft(4.0, 0.0), 0.0, Some(&band), 0.0), 1);
        // Break-even, and rot equal to the run. Durability is even. The input plus the rot
        // still exceed that use, so decay is the only nay and the line holds.
        let short = held(0.0, 5.0, 10.0, None);
        assert_eq!(ask(&short, &craft(10.0, 10.0), 1.0, Some(&band), 0.0), 0);
        // The same run, with use covering the input and the rot. Decay is the only yay and holds.
        let covered = held(0.0, 21.0, 10.0, None);
        assert_eq!(ask(&covered, &craft(10.0, 10.0), 1.0, Some(&band), 0.0), 0);
        // The pile lost more than the run made. Decay and durability nay, and profit holds
        // them to a tally of one, so the line holds.
        let rotted = held(0.0, 0.0, 15.0, None);
        assert_eq!(ask(&rotted, &craft(10.0, 0.0), 1.0, Some(&band), 0.0), 0);
        // No earlier price is stored, so a price move is 0. A pile with no run and no rot,
        // on a break-even recipe, does not vote.
        let stock = held(100.0, 0.0, 0.0, None);
        assert_eq!(ask(&stock, &craft(1.0, 1.0), 0.0, Some(&band), 0.0), 0);
    }

    #[test]
    fn expansion_must_beat_subsistence() {
        // Salability sits inside the band, so it casts no vote.
        let band = market_for(0.5);
        // Two yays would expand, but the recipe does not beat subsistence per unit of time.
        let rose = held(0.0, 0.0, 0.0, Some((5.0, 6.0)));
        assert_eq!(ask(&rose, &craft(4.0, 0.0), 0.0, Some(&band), 1000.0), 0);
        // A contraction does not have to beat that bar.
        let fell = held(0.0, 0.0, 0.0, Some((6.0, 5.0)));
        assert_eq!(ask(&fell, &craft(1.0, 2.0), 0.0, Some(&band), 1000.0), -1);
    }

    #[test]
    fn an_idle_share_adds_expand_weight() {
        let loss = craft(1.0, 2.0);
        let idle = JobLine::new(1, Some(0.0), vec![]);
        let hot = market_for(1.0);
        // Both shares are 0. The idle votes add three, and a full salability share joins
        // them, so a paper loss still expands. Subsistence does not take that expansion back.
        assert_eq!(
            plan_votes(&Pop::new(1), &loss, &idle, Some(&hot), &Factuals::new(), 1000.0, None).direction,
            1,
        );
        // Salability inside the band is silent. The loss is one nay and both idle shares
        // add three, so the line expands.
        let band = market_for(0.5);
        assert_eq!(
            plan_votes(&Pop::new(1), &loss, &idle, Some(&band), &Factuals::new(), 0.0, None).direction,
            1,
        );
        // Labor already has time, so the idle craft adds one vote. With a full share that holds.
        let mut labor = Process::new(2, "labor", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(5, 1.0, false));
        labor.process_tags.push(ProcessTag::Labor);
        let mut factuals = Factuals::new();
        factuals.processes.insert(2, labor);
        let mut pop = Pop::new(1);
        pop.job.lines[1] = JobLine::new(2, Some(1.0), vec![]);
        assert_eq!(plan_votes(&pop, &loss, &idle, Some(&hot), &factuals, 0.0, None).direction, 0);
    }

    #[test]
    fn the_votes_name_each_check() {
        let loss = craft(1.0, 2.0);
        let idle = JobLine::new(1, Some(0.0), vec![]);
        let hot = market_for(1.0);
        // A paper loss, a full share, and both shares idle. Luck, rot, price, and living stay quiet.
        let votes = plan_votes(&Pop::new(1), &loss, &idle, Some(&hot), &Factuals::new(), 1000.0, None);
        assert_eq!(votes.profit, -1);
        assert_eq!(votes.salability, 1);
        assert_eq!(votes.demand, 0);
        assert_eq!(votes.luck, 0);
        assert_eq!(votes.decay, 0);
        assert_eq!(votes.durability, 0);
        assert_eq!(votes.living, 0);
        assert_eq!(votes.idle, 3);
        assert_eq!(votes.tally, 3);
        assert_eq!(votes.direction, 1);
        assert!(!votes.barred);
        // Two yays would expand, and the recipe does not beat the bar.
        let rose = held(0.0, 0.0, 0.0, Some((5.0, 6.0)));
        let blocked = plan_votes(
            &rose, &craft(4.0, 0.0), &line(0.0), Some(&market_for(0.5)), &Factuals::new(), 1000.0, None,
        );
        assert_eq!(blocked.profit, 1);
        assert_eq!(blocked.living, 1);
        assert_eq!(blocked.idle, 0);
        assert_eq!(blocked.tally, 2);
        assert_eq!(blocked.direction, 0);
        assert!(blocked.barred);
        // The pay the line can expect, not the recipe, meets the bar.
        let paid = plan_votes(
            &rose, &craft(4.0, 0.0), &line(0.0), Some(&market_for(0.5)), &Factuals::new(), 1000.0, Some(1500.0),
        );
        assert_eq!(paid.direction, 1);
        assert!(!paid.barred);
        let unpaid = plan_votes(
            &rose, &craft(4.0, 0.0), &line(0.0), Some(&market_for(0.5)), &Factuals::new(), 0.0, Some(0.0),
        );
        assert_eq!(unpaid.direction, 0);
        assert!(unpaid.barred);
    }

    #[test]
    fn a_step_makes_what_the_line_has_been_making() {
        // A run of 4 hours makes 3 units. A 2-hour step makes 1.5 by the recipe.
        assert_eq!(super::step_units(2.0, 4.0, 3.0, None), 1.5);
        // A line making 2.25 units an hour with its skill makes 4.5 a step.
        assert_eq!(super::step_units(2.0, 4.0, 3.0, Some(2.25)), 4.5);
        assert_eq!(super::step_units(2.0, 4.0, 3.0, Some(0.0)), 1.5);
        assert_eq!(super::step_units(2.0, 0.0, 3.0, Some(2.25)), 0.0);
    }

    #[test]
    fn the_largest_output_is_measured() {
        // Good 3 is listed first and time is largest, but good 1 is the largest non-time output.
        // Both outputs sit inside the band. The use sits on good 1, so decay yays beside profit.
        // Measuring either other good would leave decay quiet and the line would hold.
        let process = Process::new(1, "craft", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(3, 4.0, false))
            .with_output(ProcessOutput::new(TIME, 99.0, false))
            .with_output(ProcessOutput::new(1, 10.0, false));
        let used = held(0.0, 5.0, 0.0, None);
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood::new().with_salability(0.5));
        market.goods.insert(3, MarketGood::new().with_salability(0.5));
        assert_eq!(ask(&used, &process, 0.0, Some(&market), 0.0), 1);
    }

    #[test]
    fn line_value_is_the_profit_the_vote_uses() {
        let pop = Pop::new(1);
        // Prices are 1, and one iteration takes 1 time.
        let gain_process = craft(4.0, 1.0);
        let gain = line_value(&gain_process, None, &Factuals::new());
        assert_eq!(gain.output, 4.0);
        assert_eq!(gain.cost, 1.0);
        assert_eq!(gain.per_time, 3.0);
        assert_eq!(gain.margin_percent(), Some(300.0));
        let gain_votes = plan_votes(&pop, &gain_process, &line(0.0), None, &Factuals::new(), 0.0, None);
        assert_eq!(gain_votes.profit, 1);
        // A paper loss is a negative percentage, and the profit vote follows it.
        let loss_process = craft(1.0, 2.0);
        let loss = line_value(&loss_process, None, &Factuals::new());
        assert_eq!(loss.per_time, -1.0);
        assert_eq!(loss.margin_percent(), Some(-50.0));
        let loss_votes = plan_votes(&pop, &loss_process, &line(0.0), None, &Factuals::new(), 0.0, None);
        assert_eq!(loss_votes.profit, -1);
        // Time is the only input, so the percentage has no cost to stand on.
        let free = line_value(&craft(4.0, 0.0), None, &Factuals::new());
        assert_eq!(free.per_time, 4.0);
        assert_eq!(free.margin_percent(), None);
        // Labor is its output per unit of time. A destroyed input is not a cost.
        let mut labor = Process::new(2, "labor", 0)
            .with_input(ProcessInput::new(TIME, 2.0, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(2, 5.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(5, 4.0, false));
        labor.process_tags.push(ProcessTag::Labor);
        let wage = line_value(&labor, None, &Factuals::new());
        assert_eq!(wage.cost, 0.0);
        assert_eq!(wage.per_time, 2.0);
        assert_eq!(wage.margin_percent(), None);
    }

    #[test]
    fn leave_an_output_nobody_can_buy_out_of_line_value() {
        // Labor makes 4 labor and 1 skill in 2 time. The skill is
        // untradeable, so only the labor counts, though both price at 1.
        let mut labor = Process::new(2, "labor", 0)
            .with_input(ProcessInput::new(TIME, 2.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(5, 4.0, false))
            .with_output(ProcessOutput::new(6, 1.0, false));
        labor.process_tags.push(ProcessTag::Labor);
        assert_eq!(line_value(&labor, None, &Factuals::new()).per_time, 2.5);
        let mut factuals = Factuals::new();
        let skill = Good {
            id: 6,
            name: "skill".to_string(),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 0.0,
            volume: 0.0,
            tags: HashSet::from([GoodTag::Untradeable]),
            categories: vec![],
        };
        factuals.goods.insert(6, skill);
        let value = line_value(&labor, None, &factuals);
        assert_eq!(value.output, 4.0);
        assert_eq!(value.per_time, 2.0);
    }
}

#[cfg(test)]
mod planning_should {
    use std::collections::{HashMap, HashSet};

    use super::{Pop, PopPRow};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::job::JobLine;
    use crate::game::market::{Market, MarketGood};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::scalingfactor::ScalingFactor;

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn good(id: usize, decay: f64) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: decay,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 0.0,
            tags: Default::default(),
            categories: vec![],
        }
    }

    /// Steps of 2.5% of the grant, so one step of a grant of 10 is 0.25.
    fn world(goods: &[(usize, f64)]) -> Factuals {
        let mut factuals = Factuals::new();
        factuals.config.labor.time_per_labor = 10.0;
        factuals.config.pop.plan_step_share = 0.025;
        for &(id, decay) in goods {
            factuals.goods.insert(id, good(id, decay));
        }
        factuals
    }

    fn worker() -> Pop {
        let mut pop = Pop::new(1);
        let home = &mut pop.demographics.household;
        home.count = 1.0;
        home.adult = 1.0;
        home.elder = 0.0;
        home.child = 0.0;
        home.adult_labor = 1.0;
        pop
    }

    fn desire(amount: f64, good_id: usize) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(good_id, DesireTargetType::Consume, 1.0)],
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn input(good_id: usize, amount: f64) -> ProcessInput {
        ProcessInput::new(good_id, amount, false, InputType::Destroyed, false)
    }

    fn process(id: usize, inputs: Vec<ProcessInput>, output: usize, amount: f64) -> Process {
        let mut process = Process::new(id, format!("p{id}"), 0);
        for row in inputs {
            process = process.with_input(row);
        }
        process.with_output(ProcessOutput::new(output, amount, false))
    }

    /// # Band
    ///
    /// A market where each listed good has salability inside the quiet band.
    fn band(goods: &[usize]) -> Market {
        let mut market = Market::new(1);
        for &good in goods {
            market.goods.insert(good, MarketGood::new().with_salability(0.5));
        }
        market
    }

    /// A worker on two time-only lines: process 10 makes one of good 2 a
    /// unit of time and process 11 one of good 3. Good 3 sells for more.
    fn two_lines() -> (Pop, Factuals, Market) {
        let mut factuals = world(&[(TIME, 1.0), (2, 1.0), (3, 1.0)]);
        for (id, output) in [(10, 2), (11, 3)] {
            factuals.processes.insert(id, process(id, vec![ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false)], output, 1.0));
        }
        let mut market = band(&[2, 3]);
        market.set_amv(2, 0.2);
        market.set_amv(3, 0.5);
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(10, Some(1.0), vec![]);
        pop.job.lines[1] = JobLine::new(11, Some(1.0), vec![]);
        (pop, factuals, market)
    }

    #[test]
    fn price_time_at_the_best_other_use_leaving_out_the_priced_line() {
        let (pop, factuals, market) = two_lines();
        let first = pop.line_per_time(0, factuals.get_process(10).unwrap(), &factuals, Some(&market));
        let second = pop.line_per_time(1, factuals.get_process(11).unwrap(), &factuals, Some(&market));
        assert!(second > first && first > 0.0, "{first} {second}");
        let floor = pop.best_option_next_hour(&factuals, Some(&market)).max(0.0);
        // Pricing line 0 reads line 1, and pricing line 1 reads line 0.
        near(pop.time_price(Some(0), &factuals, Some(&market)), second.max(floor));
        near(pop.time_price(Some(1), &factuals, Some(&market)), first.max(floor));
        // With no line left out the best line sets it.
        near(pop.time_price(None, &factuals, Some(&market)), second.max(floor));
    }

    #[test]
    fn value_the_next_leisure_step_lower_the_more_leisure_there_is() {
        let factuals = world(&[]);
        let mut pop = worker();
        // No passive revenue: leisure is worth nothing.
        assert_eq!(pop.leisure_step_value(&factuals), 0.0);
        // 0.05 an hour of a grant of 10 is 0.5 a day of revenue.
        pop.records.leisure_rate = 0.05;
        pop.subsistence_rate = 0.5;
        near(pop.leisure_time(&factuals), 5.0);
        near(pop.leisure_step_value(&factuals), 0.5 / 5.0);
        let busy = pop.leisure_step_value(&factuals);
        pop.subsistence_rate = 0.2;
        near(pop.leisure_step_value(&factuals), 0.5 / 8.0);
        assert!(pop.leisure_step_value(&factuals) < busy);
        // No leisure left prices the next step against one plan step, 0.25.
        pop.subsistence_rate = 1.0;
        near(pop.leisure_time(&factuals), 0.25);
        near(pop.leisure_step_value(&factuals), 0.5 / 0.25);
        // The leisure value is a floor on the time price.
        assert!(pop.time_price(None, &factuals, None) >= 0.5 / 0.25 - 1e-9);
    }

    #[test]
    fn idle_time_goes_to_subsistence() {
        let mut pop = worker();
        pop.planning(&world(&[]), None);
        // Each hold rises to the cushion. The other 9.5 of the grant is subsistence.
        near(pop.held_desire_time, 0.25);
        near(pop.held_transport_time, 0.25);
        near(pop.subsistence_rate, 0.95);
        assert_eq!(pop.job.lines[0].target, Some(0.0));
        assert_eq!(pop.job.lines[1].target, Some(0.0));
    }

    #[test]
    fn consumed_time_is_held_after_record_keeping() {
        let mut empty = worker();
        empty.record_keeping();
        assert_eq!(empty.time_consumed, 0.0);

        let mut pop = worker();
        pop.property.insert(TIME, PopPRow::new(10.0).with_consumed(4.0));
        pop.record_keeping();
        assert_eq!(pop.time_consumed, 4.0);
        assert_eq!(pop.property[&TIME].consumed, 0.0);
        pop.planning(&world(&[]), None);
        near(pop.held_desire_time, 4.25);
        near(pop.held_transport_time, 0.25);
        near(pop.subsistence_rate, 0.55);
    }

    #[test]
    fn haul_steps_down_when_less_time_was_spent() {
        let mut pop = worker();
        pop.transport_spent = 3.5;
        pop.planning(&world(&[]), None);
        near(pop.held_transport_time, 3.75);
        near(pop.held_desire_time, 0.25);
        near(pop.subsistence_rate, 0.6);

        pop.transport_spent = 0.0;
        pop.planning(&world(&[]), None);
        near(pop.held_transport_time, 3.5);
        near(pop.subsistence_rate, 0.625);
    }

    #[test]
    fn purchased_transport_replaces_time_spent() {
        let mut pop = worker();
        pop.transport_spent = 2.0;
        pop.transport_purchased = 2.0;
        pop.planning(&world(&[]), None);
        near(pop.held_transport_time, 0.25);
        near(pop.subsistence_rate, 0.95);
    }

    #[test]
    fn a_held_line_stays_on_the_step() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        // 0.26 sits just past one step. A hold returns it to the step.
        pop.job.lines[0] = JobLine::new(1, Some(0.26), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let market = band(&[1]);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 0.25);
        near(pop.subsistence_rate, 0.925);
    }

    #[test]
    fn a_profitable_craft_holds_on_one_vote() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![9]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let market = band(&[1]);
        pop.planning(&factuals, Some(&market));
        assert_eq!(pop.job.lines[0].target, Some(1.0));
        assert_eq!(pop.job.lines[0].inputs, vec![9]);
    }

    #[test]
    fn living_and_profit_step_a_craft_up() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(0.0), vec![]);
        pop.sol_samples.push_back(5.0);
        pop.sol_samples.push_back(6.0);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        // Unmet bids, so the step is not blocked as thin.
        let mut market = band(&[1]);
        market.goods.get_mut(&1).unwrap().sought = 10.0;
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 0.25);
        assert_eq!(pop.line_votes[0].direction, 1);
    }

    #[test]
    fn size_a_step_to_sales_and_unmet_bids() {
        // Each step makes 2 units. Selling 4 with 6 more sought than traded,
        // and all the volume ours, aims at 10 units, 5 steps. A line on 2
        // steps has a gap of 3 and closes a quarter of it, so it grows 1.
        let row = MarketGood { sought: 10.0, volume: 4.0, ..MarketGood::new() };
        assert_eq!(super::sized_steps(2, 1, 2.0, 4.0, Some(&row), 5), 1);
        // Half the volume is ours, so half the unmet bids: 4 + 3 = 7 units,
        // 4 steps. Gap of 2 closes to 1.
        let row = MarketGood { sought: 14.0, volume: 8.0, ..MarketGood::new() };
        assert_eq!(super::sized_steps(2, 1, 2.0, 4.0, Some(&row), 5), 1);
        // Shrinking aims at the 4 units sold, 2 steps. A 7-step gap closes
        // a quarter, which is 1. A 2-step gap closes to 1.
        assert_eq!(super::sized_steps(9, -1, 2.0, 4.0, Some(&row), 5), 1);
        assert_eq!(super::sized_steps(4, -1, 2.0, 4.0, Some(&row), 5), 1);
        // An aim already met moves nothing. A hold or no market moves one.
        assert_eq!(super::sized_steps(9, 1, 2.0, 4.0, Some(&row), 5), 0);
        assert_eq!(super::sized_steps(2, 0, 2.0, 4.0, Some(&row), 5), 1);
        assert_eq!(super::sized_steps(2, 1, 2.0, 4.0, None, 5), 1);
        // A line growing from no steps takes one.
        assert_eq!(super::sized_steps(0, 1, 2.0, 4.0, Some(&row), 5), 1);
    }

    #[test]
    fn a_negative_direction_steps_down() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[0].completed = 1.0;
        pop.line_made[0] = 4.0;
        // The finished run rotted, so decay nays with the cold market and the living drop.
        // It sold none, so it closes a quarter of the 16-step gap to its
        // sales, four of 0.25.
        pop.property.insert(1, PopPRow::new(0.0).with_lost(4.0));
        pop.sol_samples.push_back(6.0);
        pop.sol_samples.push_back(5.0);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (2, 0.0)]);
        factuals.processes.insert(
            1,
            process(1, vec![input(TIME, 1.0), input(2, 1.0)], 1, 4.0),
        );
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood::new().with_salability(0.2));
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 3.0);
        assert_eq!(pop.line_votes[0].direction, -1);
    }

    #[test]
    fn a_craft_under_the_subsistence_bar_stays_off() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 0.5));
        // The line already has time. Profit and a full share would expand, and subsistence keeps it.
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood::new().with_salability(1.0));
        pop.planning(&factuals, Some(&market));
        assert_eq!(pop.job.lines[0].target, Some(1.0));
    }

    #[test]
    fn an_idle_craft_takes_one_step() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[0] = JobLine::new(1, Some(0.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (2, 0.0)]);
        factuals.processes.insert(
            1,
            process(1, vec![input(TIME, 1.0), input(2, 2.0)], 1, 1.0),
        );
        // Unmet bids, so the step is not blocked as thin.
        let mut market = Market::new(1);
        market.goods.insert(1, MarketGood { sought: 10.0, ..MarketGood::new().with_salability(1.0) });
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 0.25);
    }

    #[test]
    fn split_for_the_best_paying_labor_that_has_traded_long_enough() {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0), (6, 0.0), (7, 0.0)]);
        factuals.config.pop.labor_trade_days = 3;
        factuals.config.pop.labor_trade_min_days = 3;
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        // Labor 2 pays 6 an hour and labor 3 pays 5. Labor 4 pays 9, but its
        // good has traded only 2 days in a row.
        for (id, good, amount) in [(2, 5, 6.0), (3, 6, 5.0), (4, 7, 9.0)] {
            let mut labor = process(id, vec![input(TIME, 1.0)], good, amount);
            labor.process_tags.push(ProcessTag::Labor);
            factuals.processes.insert(id, labor);
        }
        let mut market = band(&[1, 5, 6, 7]);
        for (good, days) in [(5, 3), (6, 3), (7, 2)] {
            let row = market.goods.get_mut(&good).unwrap();
            row.trade_days = days;
            row.salability = 1.0;
        }
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        // Labor 2 pays more, but 3 is close enough to be drawn.
        let pick = pop.labor_to_split_for(&factuals, &market, &HashSet::new());
        assert!(pick == Some(2) || pick == Some(3), "{pick:?}");
        // A pop with a labor line may take another labor that pays more than its own, and never its own.
        let mut labored = pop.clone();
        labored.job.lines[1] = JobLine::new(3, Some(1.0), vec![]);
        assert_eq!(labored.labor_to_split_for(&factuals, &market, &HashSet::new()), Some(2));
        labored.job.lines[1] = JobLine::new(2, Some(1.0), vec![]);
        assert_eq!(labored.labor_to_split_for(&factuals, &market, &HashSet::new()), None);
        // Labor 2 selling a third of what is offered pays 2, under labor 3.
        market.goods.get_mut(&5).unwrap().salability = 1.0 / 3.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), Some(3));
        market.goods.get_mut(&5).unwrap().salability = 1.0;
        // Labor under the craft is not worth leaving for.
        factuals.processes.get_mut(&1).unwrap().outputs[0].amount = 7.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), None);
        // A full labor is skipped for the next best.
        factuals.processes.get_mut(&1).unwrap().outputs[0].amount = 4.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::from([2])), Some(3));
        // Nor is labor whose good has not traded long enough.
        factuals.config.pop.labor_trade_min_days = 4;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), None);
        // Labor 4 pays more than twice the craft's 4, so it needs 3 times
        // (4 / 9) squared, rounded up, one day. Its 2 days are enough.
        factuals.config.pop.labor_trade_min_days = 1;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), Some(4));
    }

    #[test]
    fn split_for_a_craft_the_pop_does_not_run_once_its_good_has_stayed_short() {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0), (6, 0.0)]);
        factuals.config.pop.labor_trade_days = 3;
        factuals.config.pop.labor_trade_min_days = 3;
        // The pop's craft 1 pays 4 an hour. Craft 2 pays 6 an hour, and craft 3
        // pays 6 but is industrial, so no pop may run it. Craft 4 pays 6 and
        // costs an input, which leaves it 3. Subsistence 5 is never a craft.
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        factuals.processes.insert(2, process(2, vec![input(TIME, 1.0)], 5, 6.0));
        let mut industrial = process(3, vec![input(TIME, 1.0)], 6, 6.0);
        industrial.process_tags.push(ProcessTag::Industrial);
        factuals.processes.insert(3, industrial);
        let costly = process(4, vec![input(TIME, 1.0), input(1, 3.0)], 6, 6.0);
        factuals.processes.insert(4, costly);
        let mut subsistence = process(5, vec![input(TIME, 1.0)], 6, 9.0);
        subsistence.process_tags.push(ProcessTag::Subsistence);
        factuals.processes.insert(5, subsistence);
        let mut market = band(&[1, 5, 6]);
        for good in [1, 5, 6] {
            let row = market.goods.get_mut(&good).unwrap();
            row.salability = 1.0;
        }
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        // Nothing has traded or been short, so no craft has a price to trust.
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), None);
        // Good 5 has no maker, so it cannot trade, but it has a shortage
        // pressure of three short days.
        market.goods.get_mut(&5).unwrap().shortage_pressure = 3.0 * factuals.config.market.pressure_day_share;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), Some(2));
        // Good 6 is made by an industrial process and a subsistence one, never a craft.
        market.goods.get_mut(&6).unwrap().trade_days = 30;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), Some(2));
        // The craft the pop already runs is not a choice, and a full one is passed over.
        pop.job.lines[0] = JobLine::new(2, Some(1.0), vec![]);
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), None);
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::from([2])), None);
        // A craft that pays no more than the pop's own is not worth leaving for.
        factuals.processes.get_mut(&2).unwrap().outputs[0].amount = 4.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), None);
    }

    #[test]
    fn pass_over_a_craft_whose_materials_nobody_offers() {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.config.pop.labor_trade_days = 3;
        factuals.config.pop.labor_trade_min_days = 3;
        // The pop's craft 1 pays 4. Craft 2 pays 8 less a unit of good 1, 7 an hour.
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        factuals.processes.insert(2, process(2, vec![input(TIME, 1.0), input(1, 1.0)], 5, 8.0));
        let mut market = band(&[1, 5]);
        market.goods.get_mut(&5).unwrap().short_days = 3;
        market.goods.get_mut(&5).unwrap().salability = 1.0;
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), None);
        market.goods.get_mut(&1).unwrap().offered = 1.0;
        assert_eq!(pop.labor_to_split_for(&factuals, &market, &HashSet::new()), Some(2));
    }

    #[test]
    fn weigh_a_craft_at_what_it_sold_unless_its_good_is_short() {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        let craft = process(1, vec![input(TIME, 1.0)], 1, 4.0);
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 6.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(1, craft.clone());
        let mut market = band(&[1, 5]);
        let mut pop = worker();
        let full = super::line_value(&craft, Some(&market), &factuals);
        // With no sales yet the craft counts all its output.
        near(pop.line_per_time(0, &craft, &factuals, Some(&market)), full.per_time);
        // Selling half of it counts half the output against the whole cost.
        pop.sell_through[0] = Some(0.5);
        let time = craft.required_time();
        near(pop.line_per_time(0, &craft, &factuals, Some(&market)), (full.output * 0.5 - full.cost) / time);
        // Labor selling half of what it offers is worth half its output.
        let wage = super::line_value(&labor, Some(&market), &factuals);
        pop.sell_through[1] = Some(0.5);
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), wage.per_time * 0.5);
        // Selling 4.5 an hour, more than its recipe's half, it is worth that at its price.
        pop.sold_per_time[1] = Some(4.5);
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), 4.5 * market.price(5));
        // Runs drawing a skill have made 18 an hour, so selling 4.5 of them
        // is a quarter, under the half its sell-through gives: 9 an hour.
        pop.made_per_time[1] = Some(18.0);
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), 9.0 * market.price(5));
        // Selling never counts for more than the runs made.
        pop.sold_per_time[1] = Some(30.0);
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), 18.0 * market.price(5));
        pop.made_per_time[1] = None;
        pop.sold_per_time[1] = Some(4.5);
        // A short labor good would sell, so all of it counts.
        market.goods.get_mut(&5).unwrap().short_days = 1;
        near(pop.line_per_time(1, &labor, &factuals, Some(&market)), wage.per_time);
        // A short good would sell, so all of it counts.
        market.goods.get_mut(&1).unwrap().short_days = 1;
        near(pop.line_per_time(0, &craft, &factuals, Some(&market)), full.per_time);
    }

    #[test]
    fn take_the_households_share_of_skill_and_money_into_a_split() {
        let mut pop = worker();
        pop.demographics.household.count = 10.0;
        pop.property.insert(5, PopPRow::new(100.0));
        pop.property.insert(9, PopPRow::new(10.0));
        pop.property.insert(1, PopPRow::new(50.0));
        let new = pop.split_off(2, 2.0, &[5], &[9]);
        near(new.holding(5), 20.0);
        near(new.holding(9), 2.0);
        near(new.holding(1), 0.0);
        near(pop.holding(5), 80.0);
        near(pop.holding(9), 8.0);
        near(pop.holding(1), 50.0);
    }

    #[test]
    fn split_half_keeps_every_total() {
        // Ten and a half households, coin in stock and savings, a skill and
        // a stock good: each half takes half of each, and the totals stay.
        let mut pop = worker();
        pop.demographics.household.count = 10.5;
        pop.property.insert(5, PopPRow::new(101.0));
        pop.savings.insert(5, 7.0);
        pop.property.insert(9, PopPRow::new(0.03));
        pop.property.insert(1, PopPRow::new(3.0));
        let new = pop.split_half(2);
        near(new.demographics.household.count, 5.25);
        near(pop.demographics.household.count, 5.25);
        for (good, total) in [(5, 108.0), (9, 0.03), (1, 3.0)] {
            near(new.holding(good), 0.5 * total);
            near(pop.holding(good) + new.holding(good), total);
        }
        assert_eq!(new.id, 2);
    }

    #[test]
    fn split_half_leaves_one_household_of_two() {
        let mut pop = worker();
        pop.demographics.household.count = 2.0;
        let new = pop.split_half(2);
        near(pop.demographics.household.count, 1.0);
        near(new.demographics.household.count, 1.0);
    }

    #[test]
    fn an_even_tally_holds_both_lines() {
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        // Both lines earn 4 an hour, so neither gives the other a step.
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 4.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let market = band(&[1, 5]);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 4.0);
        near(pop.job.lines[1].target.unwrap(), 4.0);
        near(pop.subsistence_rate, 0.15);
    }

    #[test]
    fn a_line_far_behind_in_profit_gives_a_step_to_the_better_line() {
        // The craft earns 4 an hour and labor 1, under half of it. Labor
        // steps down one step and the craft steps up one.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 1.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let market = band(&[1, 5]);
        let mut held = pop.clone();
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 4.25);
        near(pop.job.lines[1].target.unwrap(), 3.75);

        // A held better line takes nothing, and the worse one keeps its time.
        held.craft_held[0] = true;
        held.planning(&factuals, Some(&market));
        near(held.job.lines[0].target.unwrap(), 4.0);
        near(held.job.lines[1].target.unwrap(), 4.0);

        // A switch share of 0 never switches.
        let mut off = worker();
        off.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        off.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        factuals.config.pop.switch_share = 0.0;
        off.planning(&factuals, Some(&market));
        near(off.job.lines[0].target.unwrap(), 4.0);
        near(off.job.lines[1].target.unwrap(), 4.0);
    }

    #[test]
    fn a_line_paying_far_under_subsistence_gives_it_a_step() {
        // Labor pays a thousandth of a Duckat an hour, far under subsistence,
        // which makes 5 of good 1 from a quarter of a household-day.
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 1.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let mut subsist = process(3, vec![input(TIME, 0.25)], 1, 5.0);
        subsist.process_tags.push(ProcessTag::Subsistence);
        factuals.processes.insert(3, subsist);
        let mut market = band(&[1, 5]);
        market.amv.insert(1, 1.0);
        market.amv.insert(5, 0.001);
        let bar = pop.best_option_next_hour(&factuals, Some(&market));
        assert!(0.001 < factuals.config.pop.switch_share * bar, "bar {bar}");
        let mut short = pop.clone();
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[1].target.unwrap(), 3.75);

        // A short output keeps its time.
        market.goods.get_mut(&5).expect("labor row").short_days = 1;
        short.planning(&factuals, Some(&market));
        assert!(short.job.lines[1].target.unwrap() >= 4.0);
    }

    #[test]
    fn a_labor_line_that_does_not_sell_is_cut() {
        let mut pop = worker();
        // Sixteen steps of labor, and none of it sold over the window.
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        pop.job.lines[1].completed = 4.0;
        pop.line_made[1] = 4.0;
        pop.craft_window[1] = vec![(4.0, 0.0), (4.0, 0.0)];
        let mut factuals = world(&[(TIME, 0.0), (5, 1.0)]);
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 1.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let market = band(&[5]);
        pop.planning(&factuals, Some(&market));
        // Nothing sold, so the cut trims a quarter of the 16 steps, and labor
        // that does not sell works one step less: 11 of 0.25. The line is
        // held down.
        near(pop.job.lines[1].target.unwrap(), 2.75);
        assert!(pop.craft_held[1]);
        assert!(pop.craft_window[1].is_empty());
    }

    #[test]
    fn a_short_line_takes_a_step_from_a_line_paying_the_same() {
        // Both lines earn 2 an hour. The craft's good is short, so it is not
        // far behind and takes a step from labor.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 2.0));
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 2.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let mut market = band(&[1, 5]);
        let mut level = pop.clone();
        market.goods.get_mut(&1).unwrap().short_days = 1;
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 4.25);
        near(pop.job.lines[1].target.unwrap(), 3.75);

        // Without a shortage the equal lines hold.
        market.goods.get_mut(&1).unwrap().short_days = 0;
        level.planning(&factuals, Some(&market));
        near(level.job.lines[0].target.unwrap(), 4.0);
        near(level.job.lines[1].target.unwrap(), 4.0);
    }

    #[test]
    fn the_better_paid_short_line_takes_the_step() {
        // Both goods are short. Labor earns 3 an hour against the craft's 2,
        // so labor takes the step.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0), (5, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 2.0));
        let mut labor = process(2, vec![input(TIME, 1.0)], 5, 3.0);
        labor.process_tags.push(ProcessTag::Labor);
        factuals.processes.insert(2, labor);
        let mut market = band(&[1, 5]);
        market.goods.get_mut(&1).unwrap().short_days = 1;
        market.goods.get_mut(&5).unwrap().short_days = 1;
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 3.75);
        near(pop.job.lines[1].target.unwrap(), 4.25);
    }

    #[test]
    fn a_short_line_keeps_its_last_step_through_a_cut() {
        // One step of craft sold a tenth of what it made over the window,
        // but buyers want more than is offered, so the step stays.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(0.25), vec![]);
        pop.job.lines[0].completed = 0.25;
        pop.line_made[0] = 1.0;
        pop.craft_window[0] = vec![(1.0, 0.1), (1.0, 0.1)];
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let mut market = band(&[1]);
        market.goods.get_mut(&1).unwrap().short_days = 1;
        let mut glut = pop.clone();
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[0].target.unwrap() >= 0.25 - 1e-9);

        // Without a shortage the cut takes the line to nothing.
        market.goods.get_mut(&1).unwrap().short_days = 0;
        glut.planning(&factuals, Some(&market));
        near(glut.job.lines[0].target.unwrap(), 0.0);
    }

    #[test]
    fn a_kept_labor_line_stays_at_one_household_through_a_cut() {
        // The glut of the test above cuts the line to nothing. A pop of 2
        // households that keeps the line holds one household's worth of its
        // grant: half its steps.
        let mut pop = worker();
        pop.demographics.household.count = 2.0;
        pop.job.lines[0] = JobLine::new(1, Some(0.25), vec![]);
        pop.job.lines[0].completed = 0.25;
        pop.line_made[0] = 1.0;
        pop.craft_window[0] = vec![(1.0, 0.1), (1.0, 0.1)];
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let mut market = band(&[1]);
        // Buyers have sought plenty of it, so the keeper floor is the whole
        // household.
        market.goods.get_mut(&1).unwrap().sought_avg = 1e6;
        let mut cut = pop.clone();
        cut.planning(&factuals, Some(&market));
        near(cut.job.lines[0].target.unwrap(), 0.0);
        pop.labor_keep = vec![1];
        let share = factuals.config.pop.plan_step_share;
        let step = share * pop.time_grant(&factuals);
        let floor = ((1.0 / share).round() / 2.0).ceil();
        assert_eq!(crate::game::pop::household_floor_steps(share, 2.0), floor as i32);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), floor * step);
        // A kept line already at nothing is raised to the floor.
        let mut idle = cut.clone();
        idle.labor_keep = vec![1];
        idle.planning(&factuals, Some(&market));
        near(idle.job.lines[0].target.unwrap(), floor * step);
        // With nobody seeking the labor the floor is a single step.
        market.goods.get_mut(&1).unwrap().sought_avg = 0.0;
        let mut quiet = cut.clone();
        quiet.labor_keep = vec![1];
        quiet.planning(&factuals, Some(&market));
        near(quiet.job.lines[0].target.unwrap(), step);
    }

    #[test]
    fn size_the_keeper_floor_to_the_sought_labor_under_one_household() {
        use crate::game::pop::keeper_floor_steps;
        // 2 units a step: 1.25 times 10 sought takes 7 steps (6.25).
        assert_eq!(keeper_floor_steps(50, 12.5, 2.0), 7);
        // Never over the household floor, never under one step.
        assert_eq!(keeper_floor_steps(5, 12.5, 2.0), 5);
        assert_eq!(keeper_floor_steps(50, 0.0, 2.0), 1);
        // A step that makes nothing keeps the household floor.
        assert_eq!(keeper_floor_steps(50, 12.5, 0.0), 50);
    }

    #[test]
    fn size_the_owner_floor_for_a_whole_unit_of_labor_a_firm_and_hold_it_to_the_grant() {
        // 0.075 units a step: one unit takes 14 steps, two units 27 (26.7).
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 0.75, None, 1.0, 1, 100), 14);
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 0.75, None, 2.0, 1, 100), 27);
        // A line that has been making twice the recipe needs half the steps.
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 0.75, Some(1.5), 1.0, 1, 100), 7);
        // Never over the grant's steps, never under the craft minimum.
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 0.75, None, 2.0, 1, 5), 5);
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 1.0, 40.0, None, 1.0, 3, 100), 3);
        // A line that makes nothing a step gets the minimum.
        assert_eq!(crate::game::pop::owner_floor_steps(0.1, 0.0, 0.75, None, 1.0, 2, 100), 2);
    }

    #[test]
    fn hold_an_owner_s_line_of_its_firms_labor_at_a_whole_unit_through_a_cut() {
        // The cut of the keeper test takes a line to nothing, and a line at
        // nothing stays there. An owner's line for its firm's labor ends the
        // day at the steps that make one whole unit, the more with two firms.
        let mut pop = worker();
        pop.job.lines[0] = JobLine::new(1, Some(0.25), vec![]);
        pop.job.lines[0].completed = 0.25;
        // A quarter run made an eighth of a unit: half a unit an hour.
        pop.line_made[0] = 0.125;
        pop.craft_window[0] = vec![(1.0, 0.1), (1.0, 0.1)];
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 0.5));
        let market = band(&[1]);
        let mut cut = pop.clone();
        cut.planning(&factuals, Some(&market));
        near(cut.job.lines[0].target.unwrap(), 0.0);
        let share = factuals.config.pop.plan_step_share;
        let step = share * pop.time_grant(&factuals);
        let per_step = step * 0.5;
        let one = (1.0 / per_step - 1e-9).ceil();
        let mut own = pop.clone();
        own.owner_labor = vec![(1, 1)];
        own.planning(&factuals, Some(&market));
        near(own.job.lines[0].target.unwrap(), one * step);
        // A line already at nothing is raised to the floor.
        let mut idle = cut.clone();
        idle.owner_labor = vec![(1, 1)];
        idle.planning(&factuals, Some(&market));
        near(idle.job.lines[0].target.unwrap(), one * step);
        // Two firms need two units.
        let mut two = cut.clone();
        two.owner_labor = vec![(1, 2)];
        two.planning(&factuals, Some(&market));
        near(two.job.lines[0].target.unwrap(), (2.0 / per_step - 1e-9).ceil() * step);
        // A line the owner does not work for its firm is cut as before.
        let mut other = pop.clone();
        other.owner_labor = vec![(2, 1)];
        other.planning(&factuals, Some(&market));
        near(other.job.lines[0].target.unwrap(), 0.0);
    }

    /// An owner with one share of firm 1, one labor process that pays 0.5 for
    /// a unit of time, and leisure worth 1 a unit of the good, so that
    /// leisure takes half of any labor offered beyond the floor.
    fn leisure_owner() -> (Pop, Factuals, Market) {
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        let mut labor = process(1, vec![input(TIME, 1.0)], 1, 0.5);
        labor.process_tags.push(crate::game::process::ProcessTag::Labor);
        factuals.processes.insert(1, labor);
        let mut market = band(&[1]);
        market.firms.insert(1);
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(1), 1, 1.0);
        let mut pop = worker();
        pop.records.leisure_rate = 1.0;
        (pop, factuals, market)
    }

    fn post_labor(amount: f64) -> Vec<super::SellOffer> {
        vec![super::SellOffer { seller: crate::game::actor::Actor::Pop(1), good: 1, amount }]
    }

    #[test]
    fn leave_only_the_floor_of_the_labor_an_owner_works_for_its_firm_on_offer_whole() {
        // An owner that holds a share keeps back labor that leisure
        // out-pays. The floor units of the labor its own firm spends are left
        // whole and what it offers past them is held back as any other labor.
        let (mut pop, factuals, market) = leisure_owner();
        let price = market.price(1);
        let share = price / (price + pop.records.leisure_rate);
        assert!(share > 0.0 && share < 1.0, "{share}");
        let mut offers = post_labor(4.0);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, 4.0 * share);

        pop.owner_labor = vec![(1, 1)];
        let floor = super::buy_step(&market, &factuals, 1);
        assert!(floor > 0.0 && floor < 4.0, "{floor}");
        let mut offers = post_labor(4.0);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, floor + (4.0 - floor) * share);

        // Two firms need two floors, and an offer under the floor is whole.
        pop.owner_labor = vec![(1, 2)];
        let mut offers = post_labor(4.0);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, 2.0 * floor + (4.0 - 2.0 * floor) * share);
        let mut offers = post_labor(floor);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, floor);

        // No leisure holds nothing back.
        pop.records.leisure_rate = 0.0;
        let mut offers = post_labor(4.0);
        pop.hold_back_leisure(&mut offers, &factuals, &market);
        near(offers[0].amount, 4.0);
    }

    /// An owner on a labor line with a 10 hour grant, 4 steps of it past a
    /// floor of 1 unit. The line pays 0.5 an hour.
    fn owner_on_labor(leisure_rate: f64, owner_labor: bool) -> (Pop, Factuals, Market) {
        let (mut pop, factuals, market) = leisure_owner();
        pop.records.leisure_rate = leisure_rate;
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        if owner_labor {
            pop.owner_labor = vec![(1, 1)];
        }
        (pop, factuals, market)
    }

    #[test]
    fn cut_an_owner_s_labor_line_above_the_floor_when_leisure_pays_more() {
        // Leisure is worth far more an hour than the line, so the line steps
        // down a day. With no leisure the owner's line is left to grow.
        let (mut pop, factuals, market) = owner_on_labor(5.0, false);
        assert!(pop.time_price(Some(0), &factuals, Some(&market)) > 0.5);
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[0].target.unwrap() < 4.0 - 1e-9, "{:?}", pop.job.lines[0].target);

        let (mut pop, factuals, market) = owner_on_labor(0.0, false);
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[0].target.unwrap() >= 4.0 - 1e-9, "{:?}", pop.job.lines[0].target);
    }

    #[test]
    fn hold_the_floor_of_an_owner_s_labor_line_whatever_leisure_pays() {
        // The same line cut every day for a month stops at the floor, the
        // units the firm needs, and a pop with no floor keeps going under it.
        let (mut owner, factuals, market) = owner_on_labor(5.0, true);
        let (mut free, _, _) = owner_on_labor(5.0, false);
        for _ in 0..60 {
            owner.planning(&factuals, Some(&market));
            free.planning(&factuals, Some(&market));
        }
        let floor = owner.job.lines[0].target.unwrap();
        assert!(floor >= super::buy_step(&market, &factuals, 1) / 0.5 - 1e-9, "{floor}");
        assert!(free.job.lines[0].target.unwrap() < floor - 1e-9, "{:?} {floor}", free.job.lines[0].target);
    }

    #[test]
    fn leave_an_owner_s_leisure_out_of_the_ask_on_labor_for_its_own_firm() {
        // The same owner, with and without its firm needing this labor.
        let (owner, factuals, market) = owner_on_labor(5.0, true);
        let (free, _, _) = owner_on_labor(5.0, false);
        let leisure = owner.leisure_step_value(&factuals);
        assert!(leisure > 0.0);
        // Labor for no firm of its own asks at its full time price.
        near(free.ask_time_price(0, &factuals, Some(&market)), free.time_price(Some(0), &factuals, Some(&market)));
        // Labor for its own firm leaves the leisure step out.
        let ask = owner.ask_time_price(0, &factuals, Some(&market));
        assert!(ask < owner.time_price(Some(0), &factuals, Some(&market)) - 1e-9, "{ask}");
        near(owner.time_price(Some(0), &factuals, Some(&market)), leisure.max(ask));
    }

    #[test]
    fn cost_a_labor_unit_at_the_time_price_over_what_the_line_makes_an_hour() {
        let (mut pop, factuals, market) = owner_on_labor(5.0, false);
        let time = pop.ask_time_price(0, &factuals, Some(&market));
        assert!(time > 0.0);
        // No realized rate yet: a unit counts as one unit of time.
        near(pop.labor_yield(0), 1.0);
        near(pop.labor_unit_cost(0, &factuals, Some(&market)).unwrap(), time);
        // A line making 4 an hour costs a quarter of that a unit.
        pop.made_per_time[0] = Some(4.0);
        near(pop.labor_unit_cost(0, &factuals, Some(&market)).unwrap(), time / 4.0);
    }

    #[test]
    fn leave_a_non_owner_s_bar_at_subsistence_when_no_other_line_pays_more() {
        // A pop with no share has no leisure value, so its bar is what it
        // was before: the next step of subsistence, or a better other line.
        let (mut pop, factuals, market) = two_lines();
        pop.desires[0].push(desire(6.0, 2));
        let time_price = pop.time_price(Some(0), &factuals, Some(&market));
        let subsistence = pop.best_option_next_hour(&factuals, Some(&market));
        near(pop.leisure_step_value(&factuals), 0.0);
        let other = pop.line_per_time(1, factuals.get_process(11).unwrap(), &factuals, Some(&market));
        near(time_price, subsistence.max(other));
        // A held other line is no alternative for the planning bar.
        pop.craft_held[1] = true;
        near(pop.time_price_of(Some(0), true, true, &factuals, Some(&market)), subsistence);
    }

    #[test]
    fn a_household_s_worth_of_steps_is_the_grant_s_steps_over_the_count() {
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 50.0), 2);
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 30.0), 4);
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 1.0), 100);
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 0.5), 100);
        assert_eq!(crate::game::pop::household_floor_steps(0.01, 500.0), 1);
    }

    #[test]
    fn a_line_that_makes_money_is_not_cut_for_unsold_coin() {
        // Sixteen steps of minting. The window sold half of what it made, and
        // today the pop sold no coin. Money is not sold, so today's coin
        // counts as sold, the window clears the sales share and the line
        // keeps its time.
        let mut pop = worker();
        pop.job.lines[1] = JobLine::new(2, Some(4.0), vec![]);
        pop.job.lines[1].completed = 4.0;
        pop.line_made[1] = 4.0;
        pop.craft_window[1] = vec![(4.0, 2.0), (4.0, 2.0)];
        let mut factuals = world(&[(TIME, 0.0), (5, 1.0)]);
        factuals.goods.get_mut(&5).unwrap().tags.insert(GoodTag::Money);
        factuals.processes.insert(2, process(2, vec![input(TIME, 1.0)], 5, 1.0));
        let mut market = band(&[5]);
        let mut uncoined = pop.clone();
        market.currencies.push(5);
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[1].target.unwrap() >= 4.0);
        assert!(!pop.craft_held[1]);

        // A market that does not take the coin weighs it at its sales, and
        // the unsold half cuts the line.
        market.currencies.clear();
        uncoined.planning(&factuals, Some(&market));
        assert!(uncoined.job.lines[1].target.unwrap() < 4.0);
    }

    #[test]
    fn a_line_that_makes_money_grows_against_an_unwanted_coin_book() {
        // The coin book is all offers and no bids, since every pop holds
        // coin and none shops for it. A mint line that finished its runs and
        // beats subsistence still takes a step, because coin is always
        // taken. The same recipe for a good the market does not take as
        // money meets that book as a glut and holds.
        let mut pop = worker();
        pop.job.lines[1] = JobLine::new(2, Some(1.0), vec![]);
        pop.job.lines[1].completed = 1.0;
        pop.line_made[1] = 1.0;
        let mut factuals = world(&[(TIME, 0.0), (5, 1.0)]);
        factuals.goods.get_mut(&5).unwrap().tags.insert(GoodTag::Money);
        factuals.processes.insert(2, process(2, vec![input(TIME, 1.0)], 5, 1.0));
        let mut market = band(&[5]);
        market.goods.get_mut(&5).unwrap().offered = 50.0;
        let mut uncoined = pop.clone();
        market.currencies.push(5);
        pop.planning(&factuals, Some(&market));
        assert!(pop.job.lines[1].target.unwrap() > 1.0);
        assert_eq!(pop.line_votes[1].demand, 0);
        assert_eq!(pop.line_votes[1].salability, 0);

        market.currencies.clear();
        uncoined.planning(&factuals, Some(&market));
        near(uncoined.job.lines[1].target.unwrap(), 1.0);
    }

    #[test]
    fn holds_yield_so_a_craft_stays_on_its_step() {
        let mut pop = worker();
        pop.time_consumed = 9.0;
        pop.desires[0].push(desire(6.0, 1));
        // Four steps, and profit is the only vote, so the line holds.
        pop.job.lines[0] = JobLine::new(1, Some(1.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let market = band(&[1]);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 1.0);
        near(pop.held_desire_time + pop.held_transport_time, 9.0);
        near(pop.subsistence_rate, 0.0);
    }

    #[test]
    fn a_full_grant_does_not_take_a_partial_step() {
        let mut pop = worker();
        pop.desires[0].push(desire(6.0, 1));
        // The line already has every step. Profit and a rise in living would take another.
        pop.job.lines[0] = JobLine::new(1, Some(10.0), vec![]);
        pop.sol_samples.push_back(5.0);
        pop.sol_samples.push_back(6.0);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        let market = band(&[1]);
        pop.planning(&factuals, Some(&market));
        near(pop.job.lines[0].target.unwrap(), 10.0);
        assert_eq!(pop.line_votes[0].direction, 1);
        near(pop.held_desire_time, 0.0);
        near(pop.held_transport_time, 0.0);
        near(pop.subsistence_rate, 0.0);
    }

    #[test]
    fn no_morning_time_clears_the_plan() {
        let mut pop = worker();
        pop.demographics.household.adult_labor = 0.0;
        pop.held_desire_time = 2.0;
        pop.held_transport_time = 2.0;
        pop.job.lines[0] = JobLine::new(1, Some(4.0), vec![]);
        let mut factuals = world(&[(TIME, 0.0), (1, 0.0)]);
        factuals.processes.insert(1, process(1, vec![input(TIME, 1.0)], 1, 4.0));
        pop.planning(&factuals, None);
        near(pop.subsistence_rate, 0.0);
        assert_eq!(pop.job.lines[0].target, Some(0.0));
        assert_eq!(pop.job.lines[1].target, Some(0.0));
        assert_eq!(pop.held_desire_time, 0.0);
        assert_eq!(pop.held_transport_time, 0.0);
    }
}

#[cfg(test)]
mod buy_should {
    use std::collections::{HashMap, HashSet};

    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use super::{buy_from_offers, pick_seller, Pop, PopPRow, SellOffer, ShopBook, ShopStop};
    use crate::game::config::{BULK_HAUL_SHARE, TRANSACTION_COST};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::job::{Job, JobLine};
    use crate::game::market::Market;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};
    use crate::game::scalingfactor::ScalingFactor;

    const GRAIN: usize = 1;
    const BREAD: usize = 3;
    const BEER: usize = 25;
    const WOOD: usize = 7;
    const CABIN: usize = 8;
    const GOLD: usize = 9;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn plain(id: usize, untradeable: bool) -> Good {
        let mut tags = HashSet::new();
        if untradeable {
            tags.insert(GoodTag::Untradeable);
        }
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 1.0,
            volume: 0.0,
            tags,
            categories: vec![],
        }
    }

    fn world(untradeable: &[usize]) -> Factuals {
        let mut factuals = Factuals::new();
        for id in [GRAIN, BREAD, BEER, CABIN, 7] {
            factuals.goods.insert(id, plain(id, untradeable.contains(&id)));
        }
        // Grain is the market's currency, so it carries the money tag.
        factuals.goods.get_mut(&GRAIN).expect("grain").tags.insert(GoodTag::Money);
        factuals
    }

    /// A gold coin: money the market can take as a currency.
    fn gold() -> Good {
        let mut gold = plain(GOLD, false);
        gold.tags.insert(GoodTag::Money);
        gold
    }

    fn market() -> Market {
        let mut market = Market::new(1);
        market.currencies.push(GRAIN);
        market
    }

    fn desire(amount: f64, targets: Vec<(usize, f64)>) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 1,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: targets
                .into_iter()
                .map(|(good, efficiency)| DesireTarget::new(good, DesireTargetType::Consume, efficiency))
                .collect(),
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 1.0,
        }
    }

    fn with_grain(id: usize, loose: f64) -> Pop {
        let mut pop = Pop::new(id);
        if loose > 0.0 {
            pop.property.insert(GRAIN, PopPRow::new(loose));
        }
        pop
    }

    fn offer(pop: usize, good: usize, amount: f64) -> SellOffer {
        SellOffer { seller: crate::game::actor::Actor::Pop(pop), good, amount }
    }

    fn shop(
        pops: &mut [Pop], market: &Market, factuals: &Factuals, offers: &mut Vec<SellOffer>,
    ) -> HashMap<usize, f64> {
        shop_book(pops, market, factuals, offers).sought
    }

    fn shop_book(
        pops: &mut [Pop], market: &Market, factuals: &Factuals, offers: &mut Vec<SellOffer>,
    ) -> ShopBook {
        let mut rng = StdRng::seed_from_u64(1);
        buy_from_offers(pops, &mut [], market, factuals, offers, &mut rng)
    }

    fn qty(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
    }

    fn saved(pop: &Pop, good: usize) -> f64 {
        pop.savings.get(&good).copied().unwrap_or(0.0)
    }

    fn plan(pop: &mut Pop, listed: Vec<usize>) {
        pop.job = Job::new([
            JobLine::new(1, Some(1.0), listed),
            JobLine::new(0, Some(0.0), Vec::new()),
        ]);
    }

    fn bake(inputs: Vec<ProcessInput>) -> Process {
        let mut process = Process::new(1, "work", 0);
        for input in inputs {
            process = process.with_input(input);
        }
        process
    }

    fn destroyed(good: usize, amount: f64, optional: bool) -> ProcessInput {
        ProcessInput::new(good, amount, false, InputType::Destroyed, optional)
    }

    #[test]
    fn a_bid_is_cut_to_what_the_purse_pays() {
        // Four satisfaction asks for five loaves at one coin each. Two coins
        // pay for two, so two are bid and the market sees no shortage.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 2.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.sought[&BREAD], 2.0);
        near(book.volume[&BREAD], 2.0);
        near(qty(&pops[0], BREAD), 2.0);
    }

    /// The world of [`world`] with bids and asks on, on a tick of a cent,
    /// and `tries` random draws before the lowest ask.
    fn dealing(tries: u32) -> Factuals {
        let mut factuals = world(&[]);
        factuals.config.deal.enabled = true;
        factuals.config.deal.random_tries = tries;
        factuals.config.market.price_tick = 0.01;
        factuals
    }

    #[test]
    fn meet_an_ask_the_bid_covers_at_the_midpoint() {
        // Bread is at 1. A bid of 1.10 meets an ask of 0.80 at 0.95, so
        // two coins buy two loaves for 1.90.
        let factuals = dealing(2);
        let mut market = market();
        let seller = crate::game::actor::Actor::Pop(2);
        market.deal_asks.insert((seller, BREAD), 0.80);
        let mut buyer = with_grain(1, 2.0);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller_pop = Pop::new(2);
        seller_pop.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller_pop];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 2.0);
        near(qty(&pops[1], GRAIN), 1.9);
        near(book.deal.traded_value[&BREAD], 1.9);
        // Each take of the walk is one met first try.
        assert_eq!(book.deal.tries.len(), 1);
        assert!(book.deal.tries[0] >= 1);
        assert_eq!(book.deal.misses, vec![0]);
        // The purse ran out before the want was filled: no raise. The ask was
        // far under the bid, so the buyer notes it overbid.
        let outcome = book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)];
        assert!(!outcome.raises() && outcome.bought && outcome.overbid);
    }

    #[test]
    fn pass_over_an_ask_over_the_bid_and_meet_the_lowest_ask() {
        // With no random draws the buyer goes to the lowest ask. The large
        // seller asks 1.50 and is never met; the small one asks 0.90.
        let factuals = dealing(0);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 1.50);
        market.deal_asks.insert((crate::game::actor::Actor::Pop(3), BREAD), 0.90);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut dear = Pop::new(2);
        dear.property.insert(BREAD, PopPRow::new(50.0));
        let mut cheap = Pop::new(3);
        cheap.property.insert(BREAD, PopPRow::new(1.0));
        let mut pops = [buyer, dear, cheap];
        let mut offers = vec![offer(2, BREAD, 50.0), offer(3, BREAD, 1.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[2], BREAD), 0.0);
        near(qty(&pops[1], BREAD), 50.0);
        // One loaf met at 0.95. The second loaf finds only the dear ask, a
        // miss on the last try, so the buyer is priced out.
        near(book.deal.traded_value[&BREAD], 0.95);
        assert_eq!(book.deal.tries, vec![2]);
        assert_eq!(book.deal.misses, vec![1]);
        assert_eq!(book.deal.priced_out_takes, 1);
        // Priced out is an unmet want, not a purse stop.
        assert!(!matches!(pops[0].shop_stop, ShopStop::Purse { .. }));
    }

    #[test]
    fn note_the_gap_of_a_refusal_for_the_buyer_and_the_seller() {
        // Bread is at 1. A bid of 1.00 meets no ask of 1.03: a 3% gap, noted
        // for the buyer and for the seller. An ask under the bid notes no
        // gap.
        let factuals = dealing(0);
        let mut first = market();
        let dear = crate::game::actor::Actor::Pop(2);
        first.deal_asks.insert((dear, BREAD), 1.03);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut big = Pop::new(2);
        big.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [buyer, big];
        let mut offers = vec![offer(2, BREAD, 5.0)];
        let book = shop_book(&mut pops, &first, &factuals, &mut offers);
        near(book.deal.seller_gaps[&(dear, BREAD)], 0.03);
        near(book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)].gap.unwrap(), 0.03);
        assert!(book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)].raise);
        // A buyer that meets an ask it covers notes no gap.
        let mut cheap_market = market();
        cheap_market.deal_asks.insert((dear, BREAD), 0.95);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut big = Pop::new(2);
        big.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [buyer, big];
        let mut offers = vec![offer(2, BREAD, 5.0)];
        let book = shop_book(&mut pops, &cheap_market, &factuals, &mut offers);
        assert!(book.deal.seller_gaps.is_empty());
    }

    #[test]
    fn note_a_buyer_overbid_when_the_ask_it_struck_is_far_under_its_bid() {
        // A bid of 1.10 meets an ask of 0.80: 30% over, past the 5% margin.
        let factuals = dealing(2);
        let mut far = market();
        let seller = crate::game::actor::Actor::Pop(2);
        far.deal_asks.insert((seller, BREAD), 0.80);
        let mut buyer = with_grain(1, 2.0);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller_pop = Pop::new(2);
        seller_pop.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller_pop];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &far, &factuals, &mut offers);
        let outcome = book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)];
        assert!(outcome.overbid);
        assert!(!outcome.raise);
        // An ask 4% under the bid is inside the margin: no overbid.
        let mut near_ask = market();
        near_ask.deal_asks.insert((seller, BREAD), 1.06);
        let mut buyer = with_grain(1, 2.0);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller_pop = Pop::new(2);
        seller_pop.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller_pop];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &near_ask, &factuals, &mut offers);
        let outcome = book.deal.outcomes.get(&(crate::game::actor::Actor::Pop(1), BREAD)).copied().unwrap_or_default();
        assert!(!outcome.overbid);
    }

    #[test]
    fn raise_by_the_most_a_buyer_that_found_no_seller() {
        // Nobody offers bread: the take is empty and the buyer, whose purse
        // pays its bid, notes a raise with no gap to size it by.
        let factuals = dealing(2);
        let empty_market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = Vec::new();
        let book = shop_book(&mut pops, &empty_market, &factuals, &mut offers);
        let outcome = book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)];
        assert!(outcome.raises() && outcome.finds_no_seller());
        assert!(outcome.gap.is_none());
        assert!(book.deal.stand_in.contains_key(&BREAD));
        assert_eq!(book.deal.priced_out_takes, 0);
    }

    #[test]
    fn leave_the_bid_of_a_buyer_that_bought_some_and_ran_out_of_sellers() {
        // Two loaves on offer against a want of four: the buyer got a seller,
        // so its bid is not raised by the most. The want is short, but there
        // was no one left to bid against.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 0.9);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller_pop = Pop::new(2);
        seller_pop.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller_pop];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 2.0);
        let outcome = book.deal.outcomes.get(&(crate::game::actor::Actor::Pop(1), BREAD)).copied().unwrap_or_default();
        assert!(outcome.bought);
        assert!(!outcome.finds_no_seller());
        assert!(!outcome.raises());
    }

    #[test]
    fn price_out_a_buyer_only_after_its_last_try_and_record_its_bid() {
        // Three sellers all ask 2 against a bid of 1. No ask is one the bid
        // can meet, so the take is priced out at once. That is a stand-in bid,
        // since the purse could pay the bid, and raises it. It is no purse
        // stop. The want stays sought and unmet, as with no seller at all.
        let factuals = dealing(2);
        let mut market = market();
        for id in [2, 3, 4] {
            market.deal_asks.insert((crate::game::actor::Actor::Pop(id), BREAD), 2.0);
        }
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = vec![buyer];
        let mut offers = Vec::new();
        for id in [2, 3, 4] {
            let mut seller = Pop::new(id);
            seller.property.insert(BREAD, PopPRow::new(5.0));
            pops.push(seller);
            offers.push(offer(id, BREAD, 5.0));
        }
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.volume.get(&BREAD).is_none());
        // Every take of bread is one miss, and only the cheapest ask, the
        // first listed on a tie, is refused.
        let takes = book.deal.priced_out_takes;
        assert!(takes >= 1);
        assert_eq!(book.deal.tries, vec![takes]);
        assert_eq!(book.deal.misses, vec![takes]);
        assert_eq!(book.deal.refused.len(), 1);
        assert_eq!(book.deal.seller_gaps.len(), 1);
        assert!(!matches!(pops[0].shop_stop, ShopStop::Purse { .. }));
        let (_, bids, count) = book.deal.priced_out[&BREAD];
        near(bids / count as f64, 1.0);
        near(book.deal.stand_in[&BREAD].0 / book.deal.stand_in[&BREAD].1 as f64, 1.0);
        assert!(book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)].raise);
        // The sought ledger is what the purse pays at the market price, as before.
        near(book.sought[&BREAD], 5.0);
    }

    #[test]
    fn meet_only_an_ask_the_bid_covers_and_refuse_only_the_cheapest_over_it() {
        // The bid is 1. Pop 3 asks 0.9 and has one loaf, pop 2 asks 1.5 and
        // pop 4 asks 2. The buyer meets pop 3 first, with no strike on the
        // dearer two. The second loaf finds no ask it can meet: the take is
        // priced out, and only the cheapest ask left, pop 2's, is refused.
        let factuals = dealing(2);
        let mut market = market();
        for (id, ask) in [(2, 1.5), (3, 0.9), (4, 2.0)] {
            market.deal_asks.insert((crate::game::actor::Actor::Pop(id), BREAD), ask);
        }
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.desires[0].push(desire(2.0, vec![(BREAD, 1.0)]));
        let mut pops = vec![buyer];
        let mut offers = Vec::new();
        for (id, units) in [(2, 50.0), (3, 1.0), (4, 50.0)] {
            let mut seller = Pop::new(id);
            seller.property.insert(BREAD, PopPRow::new(units));
            pops.push(seller);
            offers.push(offer(id, BREAD, units));
        }
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(book.deal.traded_value[&BREAD], 0.95);
        // The one meeting was a hit, and every priced-out take is one miss.
        assert_eq!(book.deal.misses.iter().sum::<u64>(), book.deal.priced_out_takes);
        assert!(book.deal.priced_out_takes >= 1);
        assert!(book.deal.tries.iter().sum::<u64>() > book.deal.misses.iter().sum::<u64>());
        let actor = crate::game::actor::Actor::Pop;
        assert!(book.deal.refused.contains(&(actor(2), BREAD)));
        assert!(!book.deal.refused.contains(&(actor(4), BREAD)));
        assert_eq!(book.deal.seller_gaps.len(), 1);
        near(book.deal.seller_gaps[&(actor(2), BREAD)], 0.5);
    }

    #[test]
    fn trade_at_a_meet_price_the_purse_pays_though_not_the_market_price() {
        // The bid 1.10 meets the ask 0.40 at 0.75. A purse of 0.8 cannot pay
        // the market price 1 but pays 0.75, so the loaf is bought and the
        // buyer is not stopped on its purse.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 0.4);
        let mut buyer = with_grain(1, 0.8);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(book.deal.traded_value[&BREAD], 0.75);
    }

    #[test]
    fn buy_from_a_preferred_owner_at_the_market_price_whatever_its_ask() {
        // A firm takes its owner's labor outside the bids and asks: the
        // preferred seller asks 1.5 against a market price of 1, and the firm
        // still buys two at 1.
        use crate::game::firm::{Firm, FirmPRow};
        let factuals = dealing(2);
        let mut market = market();
        let owner = crate::game::actor::Actor::Pop(2);
        market.deal_asks.insert((owner, BREAD), 1.5);
        let mut firm = Firm::new(1, "mill".to_string());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(10.0));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [seller];
        let mut offers = vec![offer(2, BREAD, 5.0)];
        let mut rng = StdRng::seed_from_u64(1);
        let mut index = super::OfferIndex::default();
        let mut ctx = super::ShopCtx {
            market: &market,
            factuals: &factuals,
            offers: &mut offers,
            index: &mut index,
            subsistence: None,
            book: ShopBook::default(),
            rng: &mut rng,
            buyer_firm: true,
            buyer: crate::game::actor::Actor::Firm(1),
            firms_before: &mut [],
            firms_after: &mut [],
        };
        let take = super::take_for_firm(&mut firm, &mut pops, &mut ctx, BREAD, 2.0, Some(owner));
        near(take.units, 2.0);
        near(firm.property[&BREAD].quantity, 2.0);
        near(qty(&pops[0], GRAIN), 2.0);
        assert!(ctx.book.deal.refused.is_empty());
    }

    #[test]
    fn go_on_to_the_next_good_after_a_priced_out_one() {
        // Bread asks 2 against a bid of 1, so the buyer is priced out of it.
        // Beer asks 1 and is on the same list, so the buyer buys it.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 2.0);
        market.deal_asks.insert((crate::game::actor::Actor::Pop(3), BEER), 1.0);
        let mut buyer = with_grain(1, 10.0);
        buyer.deal.bid.insert(BREAD, 0.0);
        buyer.deal.bid.insert(BEER, 0.0);
        buyer.desires[0].push(desire(2.0, vec![(BREAD, 1.0)]));
        buyer.desires[0].push(desire(2.0, vec![(BEER, 1.0)]));
        let mut baker = Pop::new(2);
        baker.property.insert(BREAD, PopPRow::new(5.0));
        let mut brewer = Pop::new(3);
        brewer.property.insert(BEER, PopPRow::new(5.0));
        let mut pops = [buyer, baker, brewer];
        let mut offers = vec![offer(2, BREAD, 5.0), offer(3, BEER, 5.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 0.0);
        assert!(qty(&pops[0], BEER) >= 2.0);
        assert!(book.deal.priced_out_takes >= 1);
        assert!(book.sought[&BREAD] > 0.0);
        assert!(!matches!(pops[0].shop_stop, ShopStop::Purse { .. }));
    }

    #[test]
    fn still_stop_at_a_good_the_purse_cannot_pay_at_the_market_price() {
        // Half a coin cannot pay one loaf at the market price 1, whatever
        // the ask. The buyer stops on its purse and trades nothing.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 0.4);
        let mut buyer = with_grain(1, 0.5);
        buyer.deal.bid.insert(BREAD, 0.10);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.volume.get(&BREAD).is_none());
        assert!(book.deal.priced_out.is_empty());
    }

    #[test]
    fn miss_a_meeting_the_purse_pays_at_market_but_not_at_the_meet_price() {
        // The bid 1.20 covers the ask 1.16 and meets at 1.18. A purse of 1.1
        // pays the market price 1, but not 1.18, so the meeting is a miss,
        // not a purse stop.
        let factuals = dealing(2);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 1.16);
        let mut buyer = with_grain(1, 1.1);
        buyer.deal.bid.insert(BREAD, 0.20);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.volume.get(&BREAD).is_none());
        assert!(book.deal.priced_out_takes >= 1);
        assert!(!matches!(pops[0].shop_stop, ShopStop::Purse { .. }));
    }

    #[test]
    fn draw_a_first_bid_differential_and_record_a_stand_in_with_no_seller() {
        // No one sells bread. The buyer draws its first bid differential,
        // from 0 to a tenth, and its affordable bid is a stand-in.
        let factuals = dealing(2);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = Vec::new();
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        let diff = pops[0].deal.bid[&BREAD];
        assert!((0.0..=0.10).contains(&diff), "{diff}");
        // Each empty take of the walk records the same bid.
        let (bids, count) = book.deal.stand_in[&BREAD];
        let mean = bids / count as f64;
        assert!(mean >= 1.0 && mean <= 1.10 + 1e-9, "{mean}");
        // It found no seller all day, so its bid is raised by the most.
        let outcome = book.deal.outcomes[&(crate::game::actor::Actor::Pop(1), BREAD)];
        assert!(outcome.finds_no_seller() && !outcome.raise);
    }

    #[test]
    fn trade_at_the_market_price_with_deals_off() {
        // The same meeting with deals off pays the market price.
        let factuals = world(&[]);
        let mut market = market();
        market.deal_asks.insert((crate::game::actor::Actor::Pop(2), BREAD), 0.80);
        let mut buyer = with_grain(1, 2.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[1], GRAIN), 2.0);
        near(book.deal.traded_value[&BREAD], 2.0);
        assert!(book.deal.tries.is_empty());
        assert!(pops[0].deal.bid.is_empty());
    }

    #[test]
    fn a_purse_short_of_one_step_bids_nothing() {
        // Half a coin cannot pay for one loaf, so the want is not a bid.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 0.5);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.sought.get(&BREAD).is_none());
        assert!(book.volume.get(&BREAD).is_none());
    }

    #[test]
    fn buys_the_offered_good_and_pays_the_seller() {
        // Four satisfaction rounds up by 2%, so the pop buys five loaves and reserves them.
        // One basic day costs four coins. The three-day total then parks the last coin.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0), offer(1, GRAIN, 10.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        near(sought[&BREAD], 5.0);
        assert!(sought.get(&GRAIN).is_none());
        near(qty(&pops[0], BREAD), 5.0);
        near(pops[0].property[&BREAD].reserved, 5.0);
        near(pops[0].property[&BREAD].fresh, 0.0);
        // The loaves are set aside for the one desire that bought them.
        near(pops[0].cover_slot(0, 0, 1.0, 0), 5.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].savings()[&GRAIN], 5.0);
        near(pops[0].effective_savings, 5.0);
        near(qty(&pops[1], BREAD), 1.0);
        near(qty(&pops[1], GRAIN), 5.0);
        near(pops[1].property[&GRAIN].fresh, 0.0);
        near(offers[0].amount, 1.0);
        near(offers[1].amount, 0.0);
        near(offers[2].amount, 5.0);
        assert_eq!(offers[2].seller, crate::game::actor::Actor::Pop(2));
        assert_eq!(offers[2].good, GRAIN);
        // Three days cost twelve coins. Five were parked, so the walk stops there.
        assert_eq!(pops[0].shop_stop, ShopStop::Savings { days: 3.0 });
    }

    #[test]
    fn does_not_buy_its_own_offer() {
        // Four loaves on hand cover half the desire. The rest of the offer is this pop's own.
        let factuals = world(&[]);
        let market = market();
        let mut pop = with_grain(1, 10.0);
        pop.desires[0].push(desire(8.0, vec![(BREAD, 1.0)]));
        pop.property.insert(BREAD, PopPRow::new(4.0));
        let mut pops = [pop];
        let mut offers = vec![offer(1, BREAD, 4.0), offer(1, GRAIN, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        // The loaves on hand are claimed, so they leave the offer. The own listing is not bought.
        near(qty(&pops[0], BREAD), 4.0);
        near(pops[0].property[&BREAD].reserved, 4.0);
        near(pops[0].cover_slot(0, 0, 1.0, 0), 4.0);
        near(qty(&pops[0], GRAIN), 10.0);
        near(offers[0].amount, 0.0);
    }

    #[test]
    fn holdings_cover_the_desire() {
        // The loaves already in the house cover the desire, so the offer stays up.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(4.0));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        // Holdings that already meet the aim are not topped up by the overshoot.
        near(qty(&pops[0], BREAD), 4.0);
        near(pops[0].property[&BREAD].reserved, 4.0);
        near(qty(&pops[1], BREAD), 4.0);
        near(offers[0].amount, 4.0);
        // One day costs four. The three-day total parks the other six.
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].savings()[&GRAIN], 10.0);
    }

    #[test]
    fn a_reserved_meal_is_not_bought_again() {
        // The morning reserve already holds the four loaves. The shop buys none of them.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(4.0));
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.property[&BREAD].reserved, 4.0);
        near(buyer.desire_hold_at(0, 0, 1.0), 4.0);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        assert!(sought.get(&BREAD).is_none());
        near(qty(&pops[0], BREAD), 4.0);
        near(qty(&pops[1], BREAD), 6.0);
    }

    #[test]
    fn a_partial_reserve_buys_only_the_gap() {
        // Two of the four loaves are reserved. The gap of two rounds up by 2% to three.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.desire_hold_at(0, 0, 1.0), 2.0);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        near(sought[&BREAD], 3.0);
        near(qty(&pops[0], BREAD), 5.0);
        near(qty(&pops[1], BREAD), 3.0);
    }

    #[test]
    fn a_meal_is_reserved_before_a_job_input() {
        // Basic desires reserve before production, so the meal holds the
        // four loaves and the desire has nothing left to buy.
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 4.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(4.0));
        plan(&mut buyer, vec![]);
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.property[&BREAD].reserved, 4.0);
        near(buyer.desire_hold_at(0, 0, 1.0), 4.0);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(8.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 8.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        assert!(!sought.contains_key(&BREAD));
        near(qty(&pops[0], BREAD), 4.0);
    }

    fn covered(amount: f64, targets: Vec<(usize, f64)>) -> Desire {
        let mut desire = desire(amount, targets);
        desire.satisfaction = amount;
        desire
    }

    #[test]
    fn a_partial_second_luxury_level_buys_only_its_gap() {
        // Six cabins finish level 1 and part of level 2. The shop buys level 2's gap only.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 8.0);
        buyer.desires[0].push(covered(1.0, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(covered(1.0, vec![(BEER, 1.0)]));
        buyer.desires[2].push(desire(4.0, vec![(CABIN, 1.0)]));
        buyer.property.insert(CABIN, PopPRow::new(6.0));
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.desire_hold_at(2, 0, 1.0), 4.0);
        near(buyer.desire_hold_at(2, 0, 2.0), 2.0);
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(10.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 10.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        near(sought[&CABIN], 3.0);
        near(qty(&pops[0], CABIN), 9.0);
    }

    #[test]
    fn a_satisfied_luxury_level_keeps_the_next_reserve() {
        // Stored satisfaction covers level 1, so the four cabins are level 2. Neither is bought.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 5.0);
        buyer.desires[0].push(covered(1.0, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(covered(1.0, vec![(BEER, 1.0)]));
        buyer.desires[2].push(covered(4.0, vec![(CABIN, 1.0)]));
        buyer.property.insert(CABIN, PopPRow::new(4.0));
        buyer.split_goods_sale_reserve(&factuals);
        near(buyer.desire_hold_at(2, 0, 1.0), 0.0);
        near(buyer.desire_hold_at(2, 0, 2.0), 4.0);
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(6.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 6.0)];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        assert!(sought.get(&CABIN).is_none());
        near(qty(&pops[0], CABIN), 4.0);
        near(qty(&pops[1], CABIN), 6.0);
    }

    #[test]
    fn cheapest_satisfaction_is_bought() {
        // Beer satisfies twice what bread does, at the same price, so the pop buys beer.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 2.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(8.0));
        seller.property.insert(BEER, PopPRow::new(8.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 8.0), offer(2, BEER, 8.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BEER), 2.0);
        near(qty(&pops[0], BREAD), 0.0);
        near(qty(&pops[1], GRAIN), 2.0);
    }

    fn three_goods(min_on_last: f64) -> (Factuals, Desire) {
        let mut factuals = world(&[]);
        for id in [11, 12, 13] {
            factuals.goods.insert(id, plain(id, false));
        }
        let mut row = desire(6.0, vec![(11, 1.0), (12, 1.0), (13, 1.0)]);
        row.target[2] = DesireTarget::new(13, DesireTargetType::Consume, 1.0).with_min(min_on_last);
        (factuals, row)
    }

    #[test]
    fn a_zero_minimum_is_not_bought_when_another_good_can_cover() {
        // Equal prices. Good 13 names no floor. Good 11 takes the cap and good 12 takes the rest.
        let (mut factuals, row) = three_goods(0.0);
        factuals.config.pop.desire_share_by_price = false;
        let market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        buyer.property.insert(11, PopPRow::new(4.0));
        buyer.property.insert(12, PopPRow::new(2.0));
        buyer.property.insert(13, PopPRow::new(5.0));
        let mut seller = Pop::new(2);
        seller.property.insert(13, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, 13, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&11].reserved, 4.0);
        near(pops[0].property[&12].reserved, 2.0);
        near(pops[0].property[&13].reserved, 0.0);
        near(qty(&pops[0], 13), 5.0);
        near(offers[0].amount, 5.0);
    }

    #[test]
    fn by_price_equal_prices_split_evenly_and_half_price_takes_double() {
        // Three goods at equal prices weigh the same, so each takes a third
        // of the level of 6: 2 each. Halving good 13's price doubles its
        // weight, so it takes half, 3, and the others a quarter, 1.5 each.
        let (factuals, row) = three_goods(0.0);
        let mut market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row.clone());
        for good in [11, 12, 13] {
            buyer.property.insert(good, PopPRow::new(5.0));
        }
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        for good in [11, 12, 13] {
            near(pops[0].property[&good].reserved, 2.0);
        }
        market.set_amv(13, 0.5);
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        for good in [11, 12, 13] {
            buyer.property.insert(good, PopPRow::new(5.0));
        }
        let mut pops = [buyer];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&13].reserved, 3.0);
        near(pops[0].property[&11].reserved, 1.5);
        near(pops[0].property[&12].reserved, 1.5);
    }

    #[test]
    fn by_price_a_good_that_runs_short_leaves_its_share_to_the_others() {
        // Equal prices, but only 1 of good 11 is held, so the other two
        // cover the rest of the level of 6 up to their caps.
        let (factuals, row) = three_goods(0.0);
        let market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        buyer.property.insert(11, PopPRow::new(1.0));
        buyer.property.insert(12, PopPRow::new(5.0));
        buyer.property.insert(13, PopPRow::new(5.0));
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&11].reserved, 1.0);
        let rest = pops[0].property[&12].reserved + pops[0].property[&13].reserved;
        near(rest, 5.0);
    }

    #[test]
    fn a_zero_minimum_is_bought_when_it_is_the_cheapest() {
        // Good 13 is half the price of the others, so the no-floor good takes the cap.
        let (factuals, row) = three_goods(0.0);
        let mut market = market();
        market.set_amv(13, 0.5);
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        buyer.property.insert(11, PopPRow::new(1.0));
        buyer.property.insert(12, PopPRow::new(1.0));
        buyer.property.insert(13, PopPRow::new(4.0));
        let mut seller = Pop::new(2);
        seller.property.insert(13, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, 13, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&13].reserved, 4.0);
        near(pops[0].property[&11].reserved, 1.0);
        near(pops[0].property[&12].reserved, 1.0);
        near(qty(&pops[0], 13), 4.0);
        near(offers[0].amount, 5.0);
    }

    #[test]
    fn a_zero_minimum_covers_what_the_other_goods_miss() {
        // Goods 11 and 12 are not for sale and not on hand. Good 13 is all that is left, so it fills the level.
        let (factuals, row) = three_goods(0.0);
        let market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(row);
        buyer.property.insert(13, PopPRow::new(10.0));
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(pops[0].property[&13].reserved, 6.0);
        near(qty(&pops[0], 13), 10.0);
    }

    #[test]
    fn a_missing_good_leaves_the_other_to_fill_the_full_level() {
        // Bread and beer split the level, each capped at three of four. Nobody offers beer.
        // The second walk drops the cap, so bread fills the whole level, with or without price shares.
        for by_price in [true, false] {
            let mut factuals = world(&[]);
            factuals.config.pop.desire_share_by_price = by_price;
            let market = market();
            let mut buyer = with_grain(1, 20.0);
            buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 1.0)]));
            let mut seller = Pop::new(2);
            seller.property.insert(BREAD, PopPRow::new(10.0));
            let mut pops = [buyer, seller];
            let mut offers = vec![offer(2, BREAD, 10.0)];
            shop(&mut pops, &market, &factuals, &mut offers);
            assert!(qty(&pops[0], BREAD) > 3.5, "bread stopped at its cap, by_price {by_price}");
            near(pops[0].property[&BREAD].reserved, qty(&pops[0], BREAD));
            near(qty(&pops[0], BEER), 0.0);
        }
    }

    #[test]
    fn the_second_walk_goes_cheapest_per_satisfaction_first_and_ignores_minimums() {
        // Three goods share a level of 120. The first walk aims the best good at its cap of 80 and
        // each other good at its minimum of 20, each rounded up to whole units. Wood, the dearest,
        // is not offered, so the level is left short. The second walk gives the rest to the
        // cheapest per satisfaction, past its cap, and holds nothing back for the other minimums.
        let mut factuals = world(&[]);
        factuals.config.pop.desire_share_by_price = false;
        let run = |bread_price: f64, beer_price: f64, beer_efficiency: f64| {
            let mut market = market();
            market.set_amv(BREAD, bread_price);
            market.set_amv(BEER, beer_price);
            market.set_amv(WOOD, 4.0);
            let mut buyer = with_grain(1, 1000.0);
            buyer.desires[0].push(desire(
                120.0,
                vec![(BREAD, 1.0), (BEER, beer_efficiency), (WOOD, 1.0)],
            ));
            let mut seller = Pop::new(2);
            seller.property.insert(BREAD, PopPRow::new(500.0));
            seller.property.insert(BEER, PopPRow::new(500.0));
            let mut pops = [buyer, seller];
            let mut offers = vec![offer(2, BREAD, 500.0), offer(2, BEER, 500.0)];
            shop(&mut pops, &market, &factuals, &mut offers);
            (qty(&pops[0], BREAD), qty(&pops[0], BEER), qty(&pops[0], WOOD))
        };
        // Bread costs 1 a satisfaction and beer 2: bread goes past its cap to 100. Beer keeps its minimum.
        let (bread, beer, wood) = run(1.0, 2.0, 1.0);
        near(bread, 100.0);
        near(beer, 21.0);
        near(wood, 0.0);
        // Beer at 1.5 a unit and twice the satisfaction costs 0.75 a satisfaction, so it goes first.
        let (bread, beer, wood) = run(1.0, 1.5, 2.0);
        near(bread, 21.0);
        near(beer, 50.0);
        near(wood, 0.0);
    }

    #[test]
    fn an_absolute_shortage_is_still_sought() {
        // Nobody offers bread or beer. The pop seeks both, the walk stops short, and no good is
        // sought twice over for the same level.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 20.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        assert!(sought[&BREAD] > 0.0 && sought[&BREAD] <= 5.0 + 1e-9);
        assert!(sought[&BEER] > 0.0 && sought[&BEER] <= 5.0 + 1e-9);
        near(qty(&pops[0], GRAIN), 20.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Short { tier: 0 });
    }

    #[test]
    fn the_second_walk_stops_when_the_purse_runs_out() {
        // Bread costs two coins and beer is not offered. Three coins buy one loaf, and the
        // second loaf the level still needs cannot be paid.
        let factuals = world(&[]);
        let mut market = market();
        market.set_amv(BREAD, 2.0);
        let mut buyer = with_grain(1, 3.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(10.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], GRAIN), 1.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Purse { good: BREAD });
    }

    #[test]
    fn stops_at_money_and_whole_units() {
        // 2.4 grain buys two whole loaves. An offer of 1.9 sells one.
        let factuals = world(&[]);
        let market = market();
        let mut short = with_grain(1, 2.4);
        short.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(10.0));
        let mut pops = [short, seller];
        let mut offers = vec![offer(2, BREAD, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 2.0);
        near(qty(&pops[0], GRAIN), 0.4);

        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.9));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.9)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(offers[0].amount, 0.9);
    }

    #[test]
    fn savings_are_not_a_purse() {
        // One loose coin buys one loaf. Three coins already saved stay saved.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 1.0);
        buyer.savings.insert(GRAIN, 3.0);
        buyer.desires[0].push(desire(3.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(3.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 3.0), offer(1, GRAIN, 1.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].savings()[&GRAIN], 3.0);
        near(qty(&pops[1], GRAIN), 1.0);
        near(offers[1].amount, 0.0);
    }

    #[test]
    fn reserved_tender_stays_put() {
        // Four of the five coins are earmarked. Only the loose coin can pay.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(5.0).with_reserve(4.0));
        buyer.desires[0].push(desire(3.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(3.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 3.0), offer(1, GRAIN, 1.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], GRAIN), 4.0);
        near(pops[0].property[&GRAIN].reserved, 4.0);
    }

    #[test]
    fn common_waits_until_basic_is_covered() {
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 2.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        // Basic bread is not on offer and not in hand, so the cabin stays unsold.
        near(qty(&pops[0], CABIN), 0.0);
        near(offers[0].amount, 4.0);

        buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        buyer.property.insert(BREAD, PopPRow::new(5.0));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 2.0)]));
        seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(4.0));
        pops = [buyer, seller];
        offers = vec![offer(2, CABIN, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        // One basic day parks five coins. Three cabins cover the common desire. The three-day total then parks the rest.
        near(qty(&pops[0], CABIN), 3.0);
        near(pops[0].property[&CABIN].reserved, 3.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].savings()[&GRAIN], 7.0);
        near(qty(&pops[1], GRAIN), 3.0);
    }

    #[test]
    fn an_untradeable_good_is_skipped() {
        // Wood would be the cheaper satisfaction, and it cannot be bought. Bread can.
        let factuals = world(&[7]);
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(7, 10.0), (BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(7, PopPRow::new(4.0));
        seller.property.insert(BREAD, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, 7, 4.0), offer(2, BREAD, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 4.0);
        near(qty(&pops[0], 7), 0.0);
        near(offers[0].amount, 4.0);
    }

    #[test]
    fn the_rng_draws_which_pop_buys_first() {
        // One loaf is offered to two pops that each want it. The seed picks who shops first.
        // Both pops win under some seed, and one seed always picks the same pop.
        let factuals = world(&[]);
        let market = market();
        let winner = |seed: u64| {
            let mut first = with_grain(1, 5.0);
            first.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
            let mut second = with_grain(2, 5.0);
            second.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
            let mut seller = Pop::new(3);
            seller.property.insert(BREAD, PopPRow::new(1.0));
            let mut pops = [first, second, seller];
            let mut offers = vec![offer(3, BREAD, 1.0)];
            let mut rng = StdRng::seed_from_u64(seed);
            buy_from_offers(&mut pops, &mut [], &market, &factuals, &mut offers, &mut rng);
            near(qty(&pops[0], BREAD) + qty(&pops[1], BREAD), 1.0);
            if qty(&pops[0], BREAD) > 0.5 { 1 } else { 2 }
        };
        let winners: Vec<u8> = (0..32).map(winner).collect();
        assert!(winners.contains(&1) && winners.contains(&2), "{winners:?}");
        for seed in 0..32 {
            assert_eq!(winner(seed), winners[seed as usize]);
        }
    }

    #[test]
    fn a_sale_keeps_fresh_inside_quantity() {
        // Four loaves leave a pile of six that was four fresh: the two aged go first.
        // Four coins leave a stack of five that was four fresh. The leftover fresh coin is parked.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(5.0).with_fresh(4.0));
        buyer.desires[0].push(desire(3.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(6.0).with_fresh(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[1], BREAD), 2.0);
        near(pops[1].property[&BREAD].fresh, 2.0);
        near(qty(&pops[0], BREAD), 4.0);
        near(pops[0].property[&BREAD].fresh, 0.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(pops[0].property[&GRAIN].fresh, 0.0);
        near(pops[0].savings()[&GRAIN], 1.0);
        near(qty(&pops[1], GRAIN), 4.0);
        near(pops[1].property[&GRAIN].fresh, 0.0);
    }

    #[test]
    fn a_required_input_is_bought_before_an_optional_or_a_desire() {
        // One coin buys one of the two wood the plan needs. Beer and bread are not reached.
        let mut factuals = world(&[]);
        let optional = destroyed(BEER, 1.0, true).with_optional(InputEffect::ExtraOutput(5, 20.0));
        factuals.processes.insert(
            1,
            bake(vec![destroyed(WOOD, 2.0, false), optional])
                .with_output(ProcessOutput::new(5, 1.0, false)),
        );
        let market = market();
        let mut buyer = with_grain(1, 1.0);
        plan(&mut buyer, vec![BEER]);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        seller.property.insert(BEER, PopPRow::new(5.0));
        seller.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0), offer(2, BEER, 5.0), offer(2, BREAD, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(pops[0].property[&WOOD].reserved, 1.0);
        near(qty(&pops[0], BEER), 0.0);
        near(qty(&pops[0], BREAD), 0.0);
        near(qty(&pops[0], GRAIN), 0.0);
    }

    #[test]
    fn a_costly_optional_is_not_bought() {
        // The listed beer only adds cost, so the plan buys the wood and leaves the beer.
        let mut factuals = world(&[]);
        factuals.processes.insert(
            1,
            bake(vec![destroyed(WOOD, 1.0, false), destroyed(BEER, 1.0, true)])
                .with_output(ProcessOutput::new(5, 1.0, false)),
        );
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![BEER]);
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        seller.property.insert(BEER, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0), offer(2, BEER, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(qty(&pops[0], BEER), 0.0);
        near(qty(&pops[0], GRAIN), 9.0);
        near(offers[1].amount, 5.0);
    }

    #[test]
    fn a_worthwhile_optional_is_bought() {
        // Extra output of 20 covers the beer's cost, so the listed optional is bought and reserved.
        let mut factuals = world(&[]);
        let optional = destroyed(BEER, 1.0, true).with_optional(InputEffect::ExtraOutput(5, 20.0));
        factuals.processes.insert(
            1,
            bake(vec![destroyed(WOOD, 1.0, false), optional])
                .with_output(ProcessOutput::new(5, 1.0, false)),
        );
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![BEER]);
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        seller.property.insert(BEER, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0), offer(2, BEER, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(qty(&pops[0], BEER), 1.0);
        near(pops[0].property[&BEER].reserved, 1.0);
        near(qty(&pops[0], GRAIN), 8.0);
    }

    /// A pop whose one job line needs one tool of a bucket of WOOD and CABIN,
    /// WOOD current, with `split` the day's demand split.
    fn bucket_world(split: Vec<(usize, f64)>, amount: f64) -> Factuals {
        let mut factuals = world(&[]);
        let mut slot = ProcessInput::new(WOOD, amount, false, InputType::Capital, false).with_bucket(vec![WOOD, CABIN]);
        slot.split = split;
        factuals.processes.insert(1, bake(vec![slot]).with_output(ProcessOutput::new(5, 1.0, false)));
        factuals
    }

    fn bucket_pops(offered: &[(usize, f64)], purse: f64) -> ([Pop; 2], Vec<SellOffer>) {
        let mut buyer = with_grain(1, purse);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        let mut offers = Vec::new();
        for &(good, amount) in offered {
            seller.property.insert(good, PopPRow::new(amount));
            offers.push(offer(2, good, amount));
        }
        ([buyer, seller], offers)
    }

    #[test]
    fn a_bucket_slot_buys_its_split_member_first() {
        // The split sends the whole gap to cabins, which are offered.
        let factuals = bucket_world(vec![(CABIN, 1.0)], 1.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        let sought = shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 1.0);
        near(qty(&pops[0], WOOD), 0.0);
        near(sought.get(&CABIN).copied().unwrap_or(0.0), 1.0);
    }

    #[test]
    fn a_bucket_slot_falls_back_to_its_current_good_when_a_member_has_no_seller() {
        // Nobody sells cabins, so the same buy takes the wood instead.
        let factuals = bucket_world(vec![(CABIN, 1.0)], 1.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0)], 10.0);
        shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 0.0);
        near(qty(&pops[0], WOOD), 1.0);
    }

    #[test]
    fn a_bucket_slot_counts_what_a_member_brings_in_toward_its_need() {
        // Two tools are needed and half the gap goes to cabins: one cabin
        // and one wood, not a second set of two.
        let factuals = bucket_world(vec![(CABIN, 0.5)], 2.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 1.0);
        near(qty(&pops[0], WOOD), 1.0);
    }

    #[test]
    fn a_bucket_slot_with_no_split_buys_only_its_current_good() {
        let factuals = bucket_world(Vec::new(), 1.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(qty(&pops[0], CABIN), 0.0);
    }

    #[test]
    fn a_bucket_slot_whose_members_are_all_locked_seeks_nothing() {
        // Wood and cabins are both locked behind tech 7, so wood stays the
        // current good, and the slot asks for neither.
        let mut factuals = bucket_world(Vec::new(), 1.0);
        for (id, made) in [(20, WOOD), (21, CABIN)] {
            let mut make = bake(vec![]).with_output(ProcessOutput::new(made, 1.0, false));
            make.id = id;
            factuals.processes.insert(id, make);
        }
        crate::game::techtree::lock_behind(&mut factuals, 7, &[20, 21], &[WOOD, CABIN]);
        let market = market();
        assert!(super::is_locked_bucket_current(&factuals, &market, WOOD));
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 0.0);
        near(qty(&pops[0], CABIN), 0.0);
        near(sought.get(&WOOD).copied().unwrap_or(0.0), 0.0);
        near(sought.get(&CABIN).copied().unwrap_or(0.0), 0.0);
    }

    #[test]
    fn a_bucket_slot_held_in_another_member_needs_no_purchase() {
        // A cabin held and reserved for the slot covers its need.
        let factuals = bucket_world(vec![(CABIN, 1.0)], 1.0);
        let (mut pops, mut offers) = bucket_pops(&[(WOOD, 5.0), (CABIN, 5.0)], 10.0);
        pops[0].property.insert(CABIN, PopPRow::new(1.0));
        pops[0].reserve_production(&factuals);
        shop(&mut pops, &market(), &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 1.0);
        near(qty(&pops[0], WOOD), 0.0);
    }

    #[test]
    fn an_input_below_one_whole_unit_is_rounded_up_and_the_desire_still_buys() {
        // 0.4 wood rounds up to one whole unit. The bread desire still buys.
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(WOOD, 0.4, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        seller.property.insert(BREAD, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0), offer(2, BREAD, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 1.0);
        near(qty(&pops[0], BREAD), 2.0);
        // One day costs one coin. The three-day total parks three. The
        // wood costs one coin.
        near(qty(&pops[0], GRAIN), 4.0);
        near(saved(&pops[0], GRAIN), 3.0);
    }

    #[test]
    fn an_input_is_rounded_up_to_a_whole_unit() {
        // 1.2 wood rounds up to two units. The 0.8 left over stays in stock.
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(WOOD, 1.2, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(WOOD, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, WOOD, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], WOOD), 2.0);
        near(qty(&pops[0], GRAIN), 8.0);
        near(offers[0].amount, 3.0);
    }

    #[test]
    fn an_input_offer_that_runs_out_still_reaches_the_desire() {
        // Three bread are needed and one is offered. The cabin desire still buys two.
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 3.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        buyer.desires[0].push(desire(1.0, vec![(CABIN, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.0));
        seller.property.insert(CABIN, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.0), offer(2, CABIN, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(pops[0].property[&BREAD].reserved, 1.0);
        near(qty(&pops[0], CABIN), 2.0);
        near(pops[0].property[&CABIN].reserved, 2.0);
        // One day costs one coin. The three-day total parks three.
        near(saved(&pops[0], GRAIN), 3.0);
        near(qty(&pops[0], GRAIN), 4.0);
    }

    #[test]
    fn a_short_purse_stops_before_the_next_desire() {
        // Bread costs two coins. One loaf of the two sought leaves a coin, and the beer is not tried.
        let factuals = world(&[]);
        let mut market = market();
        market.set_amv(BREAD, 2.0);
        let mut buyer = with_grain(1, 3.0);
        buyer.desires[0].push(desire(1.0, vec![(BREAD, 1.0)]));
        buyer.desires[0].push(desire(1.0, vec![(BEER, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(5.0));
        seller.property.insert(BEER, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 5.0), offer(2, BEER, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], BEER), 0.0);
        near(qty(&pops[0], GRAIN), 1.0);
        near(offers[1].amount, 5.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Purse { good: BREAD });
    }

    #[test]
    fn a_currency_input_is_bought_in_thousandths() {
        // The plan needs 1.234 grain. Gold pays that, truncated to a thousandth.
        let mut factuals = world(&[]);
        factuals.goods.insert(GOLD, gold());
        factuals.processes.insert(1, bake(vec![destroyed(GRAIN, 1.234, false)]));
        let mut market = market();
        market.currencies.push(GOLD);
        let mut buyer = Pop::new(1);
        buyer.property.insert(GOLD, PopPRow::new(10.0));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(GRAIN, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, GRAIN, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], GRAIN), 1.234);
        near(pops[0].property[&GRAIN].reserved, 1.234);
        near(qty(&pops[0], GOLD), 8.766);
        near(saved(&pops[0], GRAIN), 0.0);
        near(saved(&pops[0], GOLD), 0.0);
        near(qty(&pops[1], GRAIN), 3.766);
        near(qty(&pops[1], GOLD), 1.234);
    }

    #[test]
    fn a_currency_food_is_bought_in_thousandths() {
        // One grain of food rounds up by 2% to 1.020. Gold pays it.
        let mut factuals = world(&[]);
        factuals.goods.insert(GOLD, gold());
        let mut market = market();
        market.currencies.push(GOLD);
        let mut buyer = Pop::new(1);
        buyer.property.insert(GOLD, PopPRow::new(10.0));
        buyer.desires[0].push(desire(1.0, vec![(GRAIN, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(GRAIN, PopPRow::new(5.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, GRAIN, 5.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], GRAIN), 1.02);
        near(pops[0].property[&GRAIN].reserved, 1.02);
        // One day parks one gold coin. The three-day total parks two more.
        near(qty(&pops[0], GOLD), 5.98);
        near(saved(&pops[0], GOLD), 3.0);
        near(qty(&pops[1], GRAIN), 3.98);
        near(qty(&pops[1], GOLD), 1.02);
    }

    #[test]
    fn the_least_durable_tender_pays_first() {
        // Grain rots and gold does not. The loaf and the saved day are both paid in grain.
        let mut factuals = world(&[]);
        factuals.goods.get_mut(&GRAIN).expect("grain").decay_rate = 0.4;
        factuals.goods.insert(GOLD, plain(GOLD, false));
        let mut market = market();
        market.currencies.push(GOLD);
        let mut buyer = with_grain(1, 20.0);
        buyer.property.insert(GOLD, PopPRow::new(5.0));
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(8.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 8.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], BREAD), 5.0);
        near(qty(&pops[0], GOLD), 5.0);
        // Five coins buy the loaves. Three days of the four-coin basket park twelve more.
        near(qty(&pops[0], GRAIN), 3.0);
        near(saved(&pops[0], GRAIN), 12.0);
        near(saved(&pops[0], GOLD), 0.0);
    }

    #[test]
    fn savings_follow_an_even_split_of_basic_desires() {
        // Holdings cover the level. One day prices half the satisfaction on each good, and that is 3.
        let mut factuals = world(&[]);
        factuals.config.pop.desire_share_by_price = false;
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(BREAD, PopPRow::new(1.0));
        buyer.property.insert(BEER, PopPRow::new(2.0));
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0), (BEER, 2.0)]));
        // The cabin is not offered, so the walk stops before the three-day save.
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![];
        let sought = shop(&mut pops, &market, &factuals, &mut offers);
        // The cabin bid is recorded even though nobody offered one.
        near(sought[&CABIN], 5.0);
        assert!(sought.get(&BREAD).is_none());
        assert!(sought.get(&BEER).is_none());
        near(pops[0].property[&BEER].reserved, 1.5);
        near(pops[0].property[&BREAD].reserved, 1.0);
        near(qty(&pops[0], GRAIN), 7.0);
        near(saved(&pops[0], GRAIN), 3.0);
        near(pops[0].effective_savings, 3.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Short { tier: 1 });
    }

    #[test]
    fn savings_buy_a_more_durable_currency() {
        // One basic day costs 1.234. Three days buy 3.702 gold into savings, and the gold stays out of property.
        let mut factuals = world(&[]);
        factuals.goods.get_mut(&GRAIN).expect("grain").decay_rate = 0.4;
        factuals.goods.insert(GOLD, gold());
        let mut market = market();
        market.currencies.push(GOLD);
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.desires[0].push(desire(1.234, vec![(BREAD, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(GOLD, PopPRow::new(10.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, GOLD, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], GOLD), 0.0);
        near(saved(&pops[0], GOLD), 3.702);
        near(saved(&pops[0], GRAIN), 0.0);
        near(qty(&pops[0], GRAIN), 6.298);
        near(pops[0].effective_savings, 3.702);
        near(qty(&pops[1], GOLD), 6.298);
        near(qty(&pops[1], GRAIN), 3.702);
    }

    #[test]
    fn a_short_savings_pile_stops_before_common() {
        // Bread on hand covers the basic desire. Two coins cannot fill one day, so the cabin stays.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 2.0);
        buyer.property.insert(BREAD, PopPRow::new(5.0));
        buyer.desires[0].push(desire(5.0, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 2.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], CABIN), 0.0);
        near(offers[0].amount, 4.0);
        near(qty(&pops[0], GRAIN), 0.0);
        near(saved(&pops[0], GRAIN), 2.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Savings { days: 1.0 });
    }

    #[test]
    fn a_reachable_day_rounds_the_deposit_up() {
        // One day costs 1.0004 and three days cost 3.0012. The pile rounds up to 3.002.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 5.0);
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.desires[0].push(desire(1.0004, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(saved(&pops[0], GRAIN), 3.002);
        near(qty(&pops[0], GRAIN), 1.998);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn a_short_thousandth_stays_short_of_the_day() {
        // The day costs 1.0004 and the purse holds 1.000, so the extra step is out of reach.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = with_grain(1, 1.0);
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.desires[0].push(desire(1.0004, vec![(BREAD, 1.0)]));
        buyer.desires[1].push(desire(4.0, vec![(CABIN, 1.0)]));
        let mut seller = Pop::new(2);
        seller.property.insert(CABIN, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, CABIN, 4.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(saved(&pops[0], GRAIN), 1.0);
        near(qty(&pops[0], CABIN), 0.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Savings { days: 1.0 });
    }

    #[test]
    fn saving_fresh_coins_leaves_fresh_inside_what_remains() {
        // Ten coins, eight fresh. One day parks the two aged coins, and the three-day total parks four fresh.
        let factuals = world(&[]);
        let market = market();
        let mut buyer = Pop::new(1);
        buyer.property.insert(GRAIN, PopPRow::new(10.0).with_fresh(8.0));
        buyer.property.insert(BREAD, PopPRow::new(2.0));
        buyer.desires[0].push(desire(2.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![offer(1, GRAIN, 10.0)];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(qty(&pops[0], GRAIN), 4.0);
        near(pops[0].property[&GRAIN].fresh, 4.0);
        near(saved(&pops[0], GRAIN), 6.0);
        near(offers[0].amount, 4.0);
    }

    #[test]
    fn a_rate_of_two_loaves_per_coin_halves_the_saved_day() {
        // Bread at two per coin costs half a coin. One day is 2 and three days park 6.
        let factuals = world(&[]);
        let mut market = market();
        market.set_amv(BREAD, 0.5);
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(BREAD, PopPRow::new(4.0));
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![];
        shop(&mut pops, &market, &factuals, &mut offers);
        near(saved(&pops[0], GRAIN), 6.0);
        near(qty(&pops[0], GRAIN), 4.0);
        near(pops[0].effective_savings, 6.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn release_holds_returns_savings_and_clears_reserves() {
        // Saved coins come back onto quantity. Fresh and produced stay as they were.
        let mut pop = Pop::new(1);
        pop.property.insert(GRAIN, PopPRow::new(4.0).with_reserve(3.0).with_fresh(1.0));
        pop.property.insert(BREAD, PopPRow::new(2.0).with_reserve(2.0).with_produced(2.0));
        pop.savings.insert(GRAIN, 5.0);
        pop.effective_savings = 5.0;
        pop.desire_hold = vec![vec![vec![4.0]]];
        pop.add_cover(0, 0, 1.0, 0, 4.0);
        pop.release_holds();
        near(qty(&pop, GRAIN), 9.0);
        near(pop.property[&GRAIN].fresh, 1.0);
        near(pop.property[&GRAIN].reserved, 0.0);
        near(pop.property[&GRAIN].produced, 0.0);
        near(pop.property[&BREAD].reserved, 0.0);
        near(pop.property[&BREAD].produced, 2.0);
        near(pop.effective_savings, 0.0);
        assert!(pop.savings().is_empty());
        // The desire hold and cover wait for eating.
        near(pop.desire_hold_at(0, 0, 1.0), 4.0);
        near(pop.cover_slot(0, 0, 1.0, 0), 4.0);
    }

    fn transport_time(factuals: &mut Factuals) {
        let mut time = plain(TIME, true);
        time.mass = 0.0;
        time.volume = 0.0;
        time.set_transport_efficiency(1.0);
        factuals.goods.insert(TIME, time);
    }

    #[test]
    fn no_tender_leaves_the_pop_idle() {
        let factuals = world(&[]);
        let market = Market::new(1);
        let mut buyer = with_grain(1, 10.0);
        buyer.desires[0].push(desire(4.0, vec![(BREAD, 1.0)]));
        let mut pops = [buyer];
        let mut offers = vec![offer(2, BREAD, 6.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        assert!(book.sought.is_empty());
        assert!(book.volume.is_empty());
        assert_eq!(pops[0].shop_stop, ShopStop::Idle);
    }

    #[test]
    fn a_seller_is_weighted_by_the_units_still_offered() {
        // Nine units against one. Across 400 draws the heavy offer is the usual seller.
        let offers = vec![offer(2, BREAD, 1.0), offer(3, BREAD, 9.0)];
        let mut light = 0;
        for seed in 0..400u64 {
            let mut rng = StdRng::seed_from_u64(seed);
            let (seller, room) = pick_seller(
                &offers, BREAD, crate::game::actor::Actor::Pop(1), 1.0, &mut rng, None,
            )
            .expect("a seller");
            if seller == crate::game::actor::Actor::Pop(2) {
                light += 1;
                near(room, 1.0);
            } else {
                assert_eq!(seller, crate::game::actor::Actor::Pop(3));
                near(room, 9.0);
            }
        }
        assert!(light > 15 && light < 70, "{light}");
        // The buyer's own pile is not a choice, however large it is.
        let mut rng = StdRng::seed_from_u64(1);
        let own = vec![offer(1, BREAD, 100.0), offer(2, BREAD, 1.0)];
        let (seller, _) = pick_seller(
            &own, BREAD, crate::game::actor::Actor::Pop(1), 1.0, &mut rng, None,
        )
        .expect("the other seller");
        assert_eq!(seller, crate::game::actor::Actor::Pop(2));
    }

    #[test]
    fn one_seller_pays_the_flat_cost_once() {
        // Friction is 0, so bulk drops out. Two loaves from one seller are one meeting.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(TRANSACTION_COST));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        near(qty(&pops[1], GRAIN), 2.0);
        near(pops[1].property[&BREAD].sold, 2.0);
        near(qty(&pops[0], TIME), 0.0);
        near(pops[0].property[&TIME].spent, TRANSACTION_COST);
        near(pops[0].transport_spent, TRANSACTION_COST);
        near(pops[0].transport_purchased, 0.0);
        assert!(pops[1].property.get(&TIME).is_none());
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn each_seller_adds_a_flat_transport_cost() {
        // The same two loaves from two sellers are two meetings. One flat fee covers one.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(TRANSACTION_COST));
        plan(&mut buyer, vec![]);
        let mut left = Pop::new(2);
        left.property.insert(BREAD, PopPRow::new(1.0));
        let mut right = Pop::new(3);
        right.property.insert(BREAD, PopPRow::new(1.0));
        let mut pops = [buyer, left, right];
        let mut offers = vec![offer(2, BREAD, 1.0), offer(3, BREAD, 1.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 1.0);
        near(qty(&pops[1], GRAIN) + qty(&pops[2], GRAIN), 1.0);
        near(pops[0].transport_spent, TRANSACTION_COST);
        near(qty(&pops[1], BREAD) + qty(&pops[2], BREAD), 1.0);
        assert!(pops[1].property.get(&TIME).is_none());
        assert!(pops[2].property.get(&TIME).is_none());
        assert_eq!(pops[0].shop_stop, ShopStop::Transport { good: BREAD });
    }

    #[test]
    fn bulk_adds_to_the_flat_fee_and_the_buyer_pays_it() {
        // Loaf bulk 1 and coin bulk 1. Friction 1. The haul charges a quarter of that.
        // Time for one loaf does not cover the second loaf in the same meeting.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let one = (1.0 + 1.0) * BULK_HAUL_SHARE + TRANSACTION_COST;
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(one));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 1.0);
        near(book.sought[&BREAD], 2.0);
        near(pops[0].transport_spent, one);
        near(pops[0].property[&TIME].spent, one);
        near(qty(&pops[0], BREAD), 1.0);
        near(qty(&pops[0], GRAIN), 9.0);
        assert!(pops[1].property.get(&TIME).is_none());
        assert_eq!(pops[0].shop_stop, ShopStop::Transport { good: BREAD });
    }

    #[test]
    fn negative_bulk_cannot_cut_the_flat_cost() {
        // Bread bulk is -10. One meeting of both loaves still costs the flat fee.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.get_mut(&BREAD).expect("bread").mass = -10.0;
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(1.0));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        near(pops[0].transport_spent, TRANSACTION_COST);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn an_immobile_good_keeps_its_bulk_off_the_bill() {
        // Bread stands in for a shelter: bulk 40, restricted, and immobile.
        // The tile trade still buys it. The bill is the flat fee plus a quarter of the coins.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        {
            let bread = factuals.goods.get_mut(&BREAD).expect("bread");
            bread.mass = 20.0;
            bread.volume = 0.05;
            bread.tags.insert(GoodTag::Immobile);
            bread.tags.insert(GoodTag::Restricted);
            assert!((bread.bulk() - 40.0).abs() < 1e-12);
            assert!(bread.is_buyable());
            assert!(!bread.may_leave_market());
        }
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let mut buyer = with_grain(1, 10.0);
        let bill = 2.0 * BULK_HAUL_SHARE + TRANSACTION_COST;
        buyer.property.insert(TIME, PopPRow::new(bill));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        near(pops[0].transport_spent, bill);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    fn haul(id: usize, efficiency: f64, mass: f64) -> Good {
        let mut good = plain(id, false);
        good.mass = mass;
        good.volume = 0.0;
        good.set_transport_efficiency(efficiency);
        good
    }

    #[test]
    fn a_short_haul_buys_cargo_and_then_the_good() {
        // No time on hand. Cargo is bulky, and the meeting still costs only the flat fee.
        // One cargo covers the bread and that fee.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.insert(46, haul(46, 4.0, 40.0));
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        seller.property.insert(46, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0), offer(2, 46, 4.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        let bread_haul = (2.0 + 2.0) * BULK_HAUL_SHARE + TRANSACTION_COST;
        near(book.volume[&BREAD], 2.0);
        near(book.sought[&46], 1.0);
        near(book.volume[&46], 1.0);
        near(qty(&pops[0], 46), 1.0 - (TRANSACTION_COST + bread_haul) / 4.0);
        near(pops[0].transport_spent, TRANSACTION_COST + bread_haul);
        near(pops[0].transport_purchased, 4.0);
        near(qty(&pops[1], 46), 3.0);
        near(qty(&pops[0], GRAIN), 7.0);
        assert!(pops[0].property.get(&TIME).is_none());
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn the_haul_buys_the_transport_with_more_cover_per_coin() {
        // Four cover at four coins is one per coin. Two cover at one coin wins.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.insert(50, haul(50, 4.0, 1.0));
        factuals.goods.insert(51, haul(51, 2.0, 1.0));
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 1.0, false)]));
        let mut market = market();
        market.set_amv(50, 4.0);
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.0));
        seller.property.insert(50, PopPRow::new(4.0));
        seller.property.insert(51, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.0), offer(2, 50, 4.0), offer(2, 51, 4.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 1.0);
        assert!(book.sought.get(&50).is_none());
        near(book.sought[&51], 1.0);
        near(qty(&pops[0], 51), 1.0 - (TRANSACTION_COST + TRANSACTION_COST) / 2.0);
        near(qty(&pops[1], 50), 4.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn enough_time_does_not_buy_cargo() {
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.insert(46, haul(46, 4.0, 0.0));
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(TIME, PopPRow::new(TRANSACTION_COST));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        seller.property.insert(46, PopPRow::new(4.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0), offer(2, 46, 4.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        assert!(book.sought.get(&46).is_none());
        near(qty(&pops[1], 46), 4.0);
        near(pops[0].transport_purchased, 0.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn a_purse_that_buys_the_haul_and_not_the_good_stops_on_the_good() {
        // One coin buys the cargo or the loaf, not both. The haul is bought first.
        let mut factuals = world(&[]);
        transport_time(&mut factuals);
        factuals.goods.insert(46, haul(46, 4.0, 0.0));
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 1.0, false)]));
        let market = market();
        let mut buyer = with_grain(1, 1.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.0));
        seller.property.insert(46, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.0), offer(2, 46, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&46], 1.0);
        assert!(book.volume.get(&BREAD).is_none());
        near(qty(&pops[0], GRAIN), 0.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Purse { good: BREAD });
    }

    #[test]
    fn friction_without_a_transport_good_moves_the_goods_for_free() {
        let mut factuals = world(&[]);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.0, false)]));
        let mut market = market();
        market.friction = 1.0;
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(book.volume[&BREAD], 2.0);
        near(pops[0].transport_spent, 0.0);
        assert_eq!(pops[0].shop_stop, ShopStop::Finished);
    }

    #[test]
    fn a_bill_off_the_grain_grid_still_buys() {
        // Gold is the principal. Grain at 2.2 cannot hit a 2.231 bill on
        // the thousandth grid. One extra thousandth of grain covers it. The
        // harder coin stays put.
        let mut factuals = world(&[]);
        factuals.goods.insert(GOLD, plain(GOLD, false));
        factuals.goods.get_mut(&GRAIN).unwrap().decay_rate = 0.05;
        factuals.goods.get_mut(&GOLD).unwrap().decay_rate = 0.001;
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 1.0, false)]));
        let mut market = Market::new(1);
        market.currencies = vec![GOLD, GRAIN];
        market.set_amv(GRAIN, 2.2);
        market.set_amv(BREAD, 2.2315);
        let mut buyer = with_grain(1, 10.0);
        buyer.property.insert(GOLD, PopPRow::new(5.0));
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(1.0));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 1.0)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(*book.volume.get(&BREAD).unwrap_or(&0.0), 1.0);
        near(qty(&pops[0], GRAIN), 8.985);
        near(qty(&pops[0], GOLD), 5.0);
        near(qty(&pops[1], GRAIN), 1.015);
        near(qty(&pops[1], BREAD), 0.0);
    }

    #[test]
    fn a_currency_buys_in_thousandths() {
        // Half a loaf is below one whole unit. A money loaf the market
        // takes as currency buys that half.
        let mut factuals = world(&[]);
        let mut loaf = plain(BREAD, false);
        loaf.tags.insert(GoodTag::Money);
        factuals.goods.insert(BREAD, loaf);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 0.5, false)]));
        let mut market = market();
        market.currencies.push(BREAD);
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(0.5));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 0.5)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(*book.volume.get(&BREAD).unwrap_or(&0.0), 0.5);
    }

    #[test]
    fn a_money_good_the_market_does_not_take_buys_whole_units() {
        // The loaf is tagged money, but the market's only currency is
        // grain. Of the 2.5 loaves offered, only the 2 whole ones sell.
        let mut factuals = world(&[]);
        let mut loaf = plain(BREAD, false);
        loaf.tags.insert(GoodTag::Money);
        factuals.goods.insert(BREAD, loaf);
        factuals.processes.insert(1, bake(vec![destroyed(BREAD, 2.5, false)]));
        let market = market();
        let mut buyer = with_grain(1, 10.0);
        plan(&mut buyer, vec![]);
        let mut seller = Pop::new(2);
        seller.property.insert(BREAD, PopPRow::new(2.5));
        let mut pops = [buyer, seller];
        let mut offers = vec![offer(2, BREAD, 2.5)];
        let book = shop_book(&mut pops, &market, &factuals, &mut offers);
        near(*book.volume.get(&BREAD).unwrap_or(&0.0), 2.0);
    }
}

#[cfg(test)]
mod sentiments_should {
    use std::collections::VecDeque;

    use super::{Pop, PopEffect, PopPRow};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireEffect, DesireTarget, DesireTargetType};
    use crate::game::good::TIME;
    use crate::game::market::Market;
    use crate::game::scalingfactor::ScalingFactor;
    use crate::game::sentiment::{Sentiment, SentimentKind};

    fn near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "{actual} != {expected}"
        );
    }

    fn make_pop() -> Pop {
        Pop::new(1)
    }

    fn desire(id: usize, targets: Vec<DesireTarget>, amount: f64) -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: id,
            priority: 0,
            target: targets,
            amount,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    #[test]
    fn standard_of_living_sums_tiers_and_desire_satisfaction_effects() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 2.0;
        basic.effect.push(DesireEffect::Satisfaction(6.0, true));
        let mut common = desire(2, vec![DesireTarget::new(2, DesireTargetType::Consume, 1.0)], 4.0);
        common.satisfaction = 4.0;
        common.effect.push(DesireEffect::Satisfaction(2.0, false));
        pop.desires[0].push(basic);
        pop.desires[1].push(common);

        let sol = pop.calculate_sol();

        near(sol, 4.5);
        near(pop.records.satisfaction, 4.5);
    }

    #[test]
    fn standard_of_living_adds_pop_satisfaction_and_drops_that_effect() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 1, amount: 1.5 });
        pop.stored_effects.push(PopEffect::Birthrate(0.01));

        let sol = pop.calculate_sol();

        near(sol, 2.5);
        assert_eq!(pop.stored_effects, vec![PopEffect::Birthrate(0.01)]);
    }

    #[test]
    fn calculate_sol_records_infinity_when_there_are_no_desires() {
        let mut pop = make_pop();
        let sol = pop.calculate_sol();
        assert!(sol.is_infinite());
        assert!(pop.records.satisfaction.is_infinite());
    }

    #[test]
    fn update_sentiments_shifts_happiness_from_a_met_desire() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        basic.effect.push(DesireEffect::SentimentFlat(SentimentKind::Happiness, 0.2, true));
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.happiness(), 0.2 / 1.2);
        near(pop.sentiment.contentment(), 1.0 / 1.2);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);
        assert_eq!(pop.sentiment.hope(), 0.0);
    }

    #[test]
    fn update_sentiments_applies_stored_hope_and_drops_it() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.effect.push(DesireEffect::SentimentFlat(SentimentKind::Anger, -0.2, false));
        pop.desires[0].push(basic);
        pop.stored_effects.push(PopEffect::SentimentFlat {
            kind: SentimentKind::Hope,
            delta: 0.2,
        });
        pop.stored_effects.push(PopEffect::Birthrate(0.01));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.24 / 1.48);
        near(pop.sentiment.fear(), 0.04 / 1.48);
        near(pop.sentiment.hope(), 0.2 / 1.48);
        near(pop.sentiment.contentment(), 1.0 / 1.48);
        assert_eq!(pop.stored_effects, vec![PopEffect::Birthrate(0.01)]);
    }

    #[test]
    fn update_sentiments_scales_one_emotion_from_its_current_share() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::even();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        basic.effect.push(DesireEffect::SentimentRelative(SentimentKind::Hope, 0.5, true));
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.27 / 1.1);
        near(pop.sentiment.happiness(), 0.17 / 1.1);
        near(pop.sentiment.contentment(), 0.32 / 1.1);
    }

    #[test]
    fn update_sentiments_moves_hope_from_wealth_per_household() {
        let mut pop = make_pop();
        pop.property.insert(1, PopPRow::new(10.0));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.10 / 1.10);
        near(pop.sentiment.contentment(), 1.0 / 1.10);
        assert_eq!(pop.sentiment.happiness(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);
    }

    #[test]
    fn update_sentiments_prices_wealth_from_the_market() {
        let mut pop = make_pop();
        pop.property.insert(1, PopPRow::new(10.0));
        let mut market = Market::new(1);
        market.currencies = vec![9];
        market.set_amv(1, 0.5);

        pop.update_sentiments(Some(&market), &[]);

        near(pop.sentiment.hope(), 0.05 / 1.05);
        near(pop.sentiment.contentment(), 1.0 / 1.05);
    }

    #[test]
    fn update_sentiments_splits_basic_shortfalls_across_desires() {
        let mut pop = make_pop();
        let mut met = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        met.satisfaction = 8.0;
        let unmet = desire(2, vec![DesireTarget::new(2, DesireTargetType::Consume, 1.0)], 4.0);
        pop.desires[0].push(met);
        pop.desires[0].push(unmet);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.02 / 1.04);
        near(pop.sentiment.fear(), 0.02 / 1.04);
        near(pop.sentiment.contentment(), 1.0 / 1.04);
    }

    #[test]
    fn update_sentiments_lets_common_satisfaction_pass_one_level() {
        let mut pop = make_pop();
        let mut common = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        common.satisfaction = 4.0;
        common.effect.push(DesireEffect::Satisfaction(0.5, true));
        pop.desires[1].push(common);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 1.03 / 1.03);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sentiment.hope(), 0.0);
    }

    #[test]
    fn update_sentiments_counts_each_luxury_level() {
        let mut pop = make_pop();
        for id in [1, 2] {
            let mut luxury = desire(id, vec![DesireTarget::new(id, DesireTargetType::Consume, 1.0)], 4.0);
            luxury.satisfaction = 8.0;
            pop.desires[2].push(luxury);
        }

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.02 / 1.04);
        near(pop.sentiment.happiness(), 0.02 / 1.04);
        near(pop.sentiment.contentment(), 1.0 / 1.04);
    }

    #[test]
    fn update_sentiments_adds_stored_satisfaction_on_its_tier() {
        let mut pop = make_pop();
        pop.desires[1].push(desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0));
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 1, amount: 1.5 });
        pop.stored_effects.push(PopEffect::Birthrate(0.01));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 1.03 / 1.03);
        assert_eq!(
            pop.stored_effects,
            vec![
                PopEffect::Satisfaction { tier: 1, amount: 1.5 },
                PopEffect::Birthrate(0.01),
            ]
        );
    }

    #[test]
    fn update_sentiments_records_living_before_it_can_shift() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sol_samples.len(), 1);
        near(pop.sol_samples[0], 1.0);
        assert_eq!(pop.recorded_living(), Some(1.0));
    }

    #[test]
    fn update_sentiments_moves_hope_and_happiness_from_a_rising_living() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(0.0);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.25 / 1.50);
        near(pop.sentiment.happiness(), 0.25 / 1.50);
        near(pop.sentiment.contentment(), 1.0 / 1.50);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);
    }

    #[test]
    fn update_sentiments_moves_anger_and_fear_from_a_falling_living() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(2.0);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.25 / 1.50);
        near(pop.sentiment.fear(), 0.25 / 1.50);
        near(pop.sentiment.contentment(), 1.0 / 1.50);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.happiness(), 0.0);
    }

    #[test]
    fn update_sentiments_lets_a_rising_living_outweigh_wealth() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(0.0);
        pop.property.insert(1, PopPRow::new(10.0));
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.35 / 1.60);
        near(pop.sentiment.happiness(), 0.25 / 1.60);
        near(pop.sentiment.contentment(), 1.0 / 1.60);
    }

    #[test]
    fn update_sentiments_drops_the_oldest_living_sample() {
        let mut pop = make_pop();
        pop.sol_samples = VecDeque::from([0.0, 1.0, 1.0, 1.0, 1.0]);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.05 / 1.10);
        near(pop.sentiment.happiness(), 0.05 / 1.10);
        near(pop.sentiment.contentment(), 1.0 / 1.10);
        assert_eq!(pop.sol_samples.len(), 5);
        assert!(pop.sol_samples.iter().all(|sample| (sample - 1.0).abs() < 1e-9));
    }

    #[test]
    fn update_sentiments_skips_an_infinite_living() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(1.0);

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sol_samples, VecDeque::from([1.0]));
    }

    #[test]
    fn update_sentiments_divides_wealth_by_households_and_skips_time() {
        let mut pop = make_pop();
        pop.demographics.household.count = 5.0;
        pop.property.insert(TIME, PopPRow::new(100.0));
        pop.property.insert(1, PopPRow::new(10.0));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.02 / 1.02);
        near(pop.sentiment.contentment(), 1.0 / 1.02);
        assert_eq!(pop.sentiment.fear(), 0.0);
    }

    #[test]
    fn update_sentiments_leaves_an_untradeable_good_out_of_wealth() {
        // Ten of good 1 is wealth. Ten of good 2, listed untradeable, is not.
        let mut pop = make_pop();
        pop.demographics.household.count = 5.0;
        pop.property.insert(1, PopPRow::new(10.0));
        pop.property.insert(2, PopPRow::new(1000.0));
        pop.savings.insert(2, 1000.0);
        near(pop.wealth_per_household(None, &[2]), 2.0);
        near(pop.wealth_per_household(None, &[]), 2.0 + 400.0);
        pop.update_sentiments(None, &[2]);
        near(pop.sentiment.hope(), 0.02 / 1.02);
    }

    #[test]
    fn update_sentiments_moves_fear_from_negative_wealth() {
        let mut pop = make_pop();
        pop.savings.insert(1, -10.0);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.fear(), 0.10 / 1.10);
        near(pop.sentiment.contentment(), 1.0 / 1.10);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.anger(), 0.0);
    }

    #[test]
    fn update_sentiments_skips_wealth_when_there_are_no_households() {
        let mut pop = make_pop();
        pop.demographics.household.count = 0.0;
        pop.property.insert(1, PopPRow::new(10.0));

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sentiment.hope(), 0.0);
    }

    #[test]
    fn update_sentiments_reduces_basic_unmet_by_stored_satisfaction() {
        let mut pop = make_pop();
        pop.desires[0].push(desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0));
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 0, amount: 0.5 });

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.02 / 1.04);
        near(pop.sentiment.fear(), 0.02 / 1.04);
        near(pop.sentiment.contentment(), 1.0 / 1.04);
        assert_eq!(
            pop.stored_effects,
            vec![PopEffect::Satisfaction { tier: 0, amount: 0.5 }]
        );
    }

    #[test]
    fn update_sentiments_lets_stored_basic_satisfaction_clear_the_gap() {
        let mut pop = make_pop();
        pop.desires[0].push(desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0));
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 0, amount: 1.5 });

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);
        assert_eq!(
            pop.stored_effects,
            vec![PopEffect::Satisfaction { tier: 0, amount: 1.5 }]
        );
    }

    #[test]
    fn update_sentiments_deepens_basic_unmet_with_a_satisfaction_malus() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.effect.push(DesireEffect::Satisfaction(0.5, false));
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.06 / 1.12);
        near(pop.sentiment.fear(), 0.06 / 1.12);
        near(pop.sentiment.contentment(), 1.0 / 1.12);
    }

    #[test]
    fn update_sentiments_leaves_a_met_basic_bonus_alone() {
        let mut pop = make_pop();
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        basic.effect.push(DesireEffect::Satisfaction(0.5, true));
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.happiness(), 0.0);
        assert_eq!(pop.sentiment.anger(), 0.0);
    }

    #[test]
    fn update_sentiments_shows_common_satisfaction_above_one_level() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::even();
        let mut common = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        common.satisfaction = 4.0;
        common.effect.push(DesireEffect::Satisfaction(0.5, true));
        pop.desires[1].push(common);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 0.35 / 1.03);
        near(pop.sentiment.happiness(), 0.17 / 1.03);
        near(pop.sentiment.hope(), 0.17 / 1.03);
        near(pop.sentiment.anger(), 0.17 / 1.03);
        near(pop.sentiment.fear(), 0.17 / 1.03);
    }

    #[test]
    fn update_sentiments_adds_luxury_bonus_levels() {
        let mut pop = make_pop();
        let mut luxury = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        luxury.satisfaction = 8.0;
        luxury.effect.push(DesireEffect::Satisfaction(0.5, true));
        pop.desires[2].push(luxury);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.hope(), 0.03 / 1.06);
        near(pop.sentiment.happiness(), 0.03 / 1.06);
        near(pop.sentiment.contentment(), 1.0 / 1.06);
    }

    #[test]
    fn update_sentiments_ignores_a_negative_common_level() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::even();
        let mut common = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        common.effect.push(DesireEffect::Satisfaction(0.5, false));
        pop.desires[1].push(common);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 0.32);
        near(pop.sentiment.happiness(), 0.17);
        near(pop.sentiment.anger(), 0.17);
        near(pop.sentiment.fear(), 0.17);
        near(pop.sentiment.hope(), 0.17);
    }

    #[test]
    fn update_sentiments_counts_stored_satisfaction_on_an_empty_tier() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::even();
        pop.stored_effects.push(PopEffect::Satisfaction { tier: 1, amount: 1.5 });

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.contentment(), 0.35 / 1.03);
        near(pop.sentiment.happiness(), 0.17 / 1.03);
        near(pop.sentiment.hope(), 0.17 / 1.03);
        assert!(pop.sol_samples.is_empty());
        assert_eq!(
            pop.stored_effects,
            vec![PopEffect::Satisfaction { tier: 1, amount: 1.5 }]
        );
    }

    #[test]
    fn update_sentiments_adds_nothing_when_living_matches_the_average() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(1.0);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);

        assert_eq!(pop.sentiment.contentment(), 1.0);
        assert_eq!(pop.sol_samples, VecDeque::from([1.0, 1.0]));
    }

    #[test]
    fn update_sentiments_adds_the_living_shift_again_on_the_next_day() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(0.0);
        let mut basic = desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0);
        basic.satisfaction = 4.0;
        pop.desires[0].push(basic);

        pop.update_sentiments(None, &[]);
        pop.update_sentiments(None, &[]);

        let carried_hope = 0.25 / 1.50;
        let carried_contentment = 1.0 / 1.50;
        let hope = carried_hope * (1.0 - 0.15) + 0.125;
        let contentment = carried_contentment + 0.15 * carried_hope * 2.0;
        let mass = hope + hope + contentment;
        near(pop.sentiment.hope(), hope / mass);
        near(pop.sentiment.happiness(), hope / mass);
        near(pop.sentiment.contentment(), contentment / mass);
        assert_eq!(pop.sentiment.anger(), 0.0);
        assert_eq!(pop.sol_samples, VecDeque::from([0.0, 1.0, 1.0]));
    }

    #[test]
    fn update_sentiments_lets_a_falling_living_outweigh_unmet_basic() {
        let mut pop = make_pop();
        pop.sol_samples.push_back(1.0);
        pop.desires[0].push(desire(1, vec![DesireTarget::new(1, DesireTargetType::Consume, 1.0)], 4.0));

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.29 / 1.58);
        near(pop.sentiment.fear(), 0.29 / 1.58);
        near(pop.sentiment.contentment(), 1.0 / 1.58);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.happiness(), 0.0);
    }

    #[test]
    fn update_sentiments_pulls_a_larger_share_harder_toward_contentment() {
        let mut far = make_pop();
        far.sentiment = Sentiment::from_parts(0.0, 0.2, 0.8, 0.0, 0.0);
        let mut near_pop = make_pop();
        near_pop.sentiment = Sentiment::from_parts(0.0, 0.8, 0.2, 0.0, 0.0);

        far.update_sentiments(None, &[]);
        near_pop.update_sentiments(None, &[]);

        near(far.sentiment.anger(), 0.68);
        near(far.sentiment.contentment(), 0.32);
        near(near_pop.sentiment.anger(), 0.17);
        near(near_pop.sentiment.contentment(), 0.83);
    }

    #[test]
    fn update_sentiments_pulls_again_when_the_cause_is_gone() {
        let mut pop = make_pop();
        pop.sentiment = Sentiment::from_parts(0.0, 0.0, 1.0, 0.0, 0.0);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.85);
        near(pop.sentiment.contentment(), 0.15);
        assert_eq!(pop.sentiment.hope(), 0.0);
        assert_eq!(pop.sentiment.happiness(), 0.0);
        assert_eq!(pop.sentiment.fear(), 0.0);

        pop.update_sentiments(None, &[]);

        near(pop.sentiment.anger(), 0.7225);
        near(pop.sentiment.contentment(), 0.2775);
    }
}

#[cfg(test)]
mod offer_scale_should {
    use super::*;
    use crate::game::config::PopConfig;
    use crate::game::pop_property::PopPRow;

    const GRAIN: usize = 3;
    const COIN: usize = 1;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn offer(good: usize, amount: f64) -> SellOffer {
        SellOffer {
            seller: Actor::Pop(7),
            good,
            amount,
        }
    }

    /// Posts `amount` grain, sells `sold` of it, and reviews the day.
    fn day(pop: &mut Pop, amount: f64, sold: f64) -> f64 {
        let config = PopConfig::default();
        let mut offers = vec![offer(GRAIN, amount)];
        pop.scale_offers(&mut offers, &[COIN, TIME]);
        pop.property.entry(GRAIN).or_default().sold = sold;
        pop.review_offers(&config);
        pop.clear_sold();
        offers[0].amount
    }

    #[test]
    fn halve_the_offer_after_three_days_that_sold_under_half() {
        let mut pop = Pop::new(7);
        pop.property.insert(GRAIN, PopPRow::new(100.0));
        near(day(&mut pop, 100.0, 10.0), 100.0);
        near(day(&mut pop, 100.0, 10.0), 100.0);
        near(day(&mut pop, 100.0, 10.0), 100.0);
        // The window sold 30 of 300, so the next offer is half.
        near(day(&mut pop, 100.0, 40.0), 50.0);
        near(day(&mut pop, 100.0, 40.0), 50.0);
        near(day(&mut pop, 100.0, 40.0), 50.0);
        // That window sold 120 of 150, so the scale doubles back to 1.
        near(day(&mut pop, 100.0, 0.0), 100.0);
        assert!(pop.offer_records[&GRAIN].scale == 1.0);
    }

    #[test]
    fn stop_at_the_lowest_scale_and_drop_a_record_back_at_one() {
        let mut pop = Pop::new(7);
        for _ in 0..30 {
            day(&mut pop, 100.0, 0.0);
        }
        near(pop.offer_records[&GRAIN].scale, PopConfig::default().offer_scale_min);
        near(day(&mut pop, 100.0, 0.0), 1.0);

        let mut pop = Pop::new(7);
        for _ in 0..3 {
            day(&mut pop, 100.0, 100.0);
        }
        assert!(!pop.offer_records.contains_key(&GRAIN));
    }

    #[test]
    fn leave_exempt_goods_and_other_sellers_whole() {
        let mut pop = Pop::new(7);
        pop.offer_records.insert(COIN, OfferRecord { scale: 0.5, ..OfferRecord::default() });
        pop.offer_records.insert(GRAIN, OfferRecord { scale: 0.5, ..OfferRecord::default() });
        let mut offers = vec![
            offer(COIN, 10.0),
            offer(GRAIN, 10.0),
            SellOffer { seller: Actor::Pop(8), good: GRAIN, amount: 10.0 },
        ];
        pop.scale_offers(&mut offers, &[COIN]);
        near(offers[0].amount, 10.0);
        near(offers[1].amount, 5.0);
        near(offers[2].amount, 10.0);
        near(pop.offer_records[&GRAIN].last_offered, 5.0);
        // An exempt offer is recorded whole, for the visualizer.
        near(pop.offer_records[&COIN].last_offered, 10.0);
    }
}

#[cfg(test)]
mod judge_craft_should {
    use super::{judge_craft, CraftVerdict};
    use crate::game::config::PopConfig;

    /// Adds `days` of (`made`, `sold`) to `window` with 8 steps and a hold
    /// vote, and returns the last answer.
    fn run(window: &mut Vec<(f64, f64)>, days: usize, made: f64, sold: f64, floor: i32) -> (i32, i32, CraftVerdict) {
        let config = PopConfig::default();
        let mut last = (8, 0, CraftVerdict::Open);
        for _ in 0..days {
            last = judge_craft(window, &config, (made, sold, 100.0), false, (8, 0), floor);
        }
        last
    }

    #[test]
    fn trim_a_quarter_of_the_gap_to_sales_after_a_window_that_sold_under_half() {
        let mut window = Vec::new();
        // Two days are not a full window.
        assert_eq!(run(&mut window, 2, 10.0, 1.0, 0), (8, 0, CraftVerdict::Open));
        // The third day judges 3 sold of 30 made: none of the 8 steps sold,
        // so a quarter of the gap of 8 goes.
        assert_eq!(run(&mut window, 1, 10.0, 1.0, 0), (6, 0, CraftVerdict::Cut));
        assert!(window.is_empty());
        // Selling 40% sold 3 of 8 steps. A quarter of the gap of 5 rounds up
        // to 2 steps.
        assert_eq!(run(&mut window, 3, 10.0, 4.0, 0), (6, 0, CraftVerdict::Cut));
    }

    #[test]
    fn step_up_after_a_window_that_sold_well() {
        let mut window = Vec::new();
        assert_eq!(run(&mut window, 3, 10.0, 9.0, 0), (8, 1, CraftVerdict::Sold));
        // Selling between the two shares leaves the vote alone.
        assert_eq!(run(&mut window, 3, 10.0, 6.0, 0), (8, 0, CraftVerdict::Open));
    }

    #[test]
    fn keep_the_floor_and_skip_days_with_nothing_made_or_sold() {
        let config = PopConfig::default();
        let mut window = Vec::new();
        for _ in 0..3 {
            judge_craft(&mut window, &config, (0.0, 0.0, 0.0), false, (1, 0), 1);
        }
        assert!(window.is_empty());
        let mut last = (1, 0, CraftVerdict::Open);
        for _ in 0..3 {
            last = judge_craft(&mut window, &config, (5.0, 0.0, 5.0), false, (1, 0), 1);
        }
        // One step is the floor, so the cut keeps it.
        assert_eq!(last, (1, 0, CraftVerdict::Cut));
        // With no floor the last step goes and the time returns to subsistence.
        for _ in 0..3 {
            last = judge_craft(&mut window, &config, (5.0, 0.0, 5.0), false, (1, 0), 0);
        }
        assert_eq!(last, (0, 0, CraftVerdict::Cut));
        // Sales with nothing made do not judge the line while a pile is left.
        for _ in 0..3 {
            last = judge_craft(&mut window, &config, (0.0, 2.0, 10.0), false, (0, 0), 0);
        }
        assert_eq!(last, (0, 0, CraftVerdict::Open));
        // Selling down past what is left counts as selling well.
        for _ in 0..3 {
            last = judge_craft(&mut window, &config, (0.0, 2.0, 4.0), false, (0, 0), 0);
        }
        assert_eq!(last, (0, 1, CraftVerdict::Sold));
    }
}

#[cfg(test)]
mod split_priced_goods_should {
    use super::*;
    use crate::game::good::Good;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::job::{Job, JobLine};
    use crate::game::market::{Market, MarketGood};
    use crate::game::pop_property::PopPRow;
    use crate::game::scalingfactor::ScalingFactor;
    use std::collections::{HashMap, HashSet};

    const GRAIN: usize = 2;
    const BREAD: usize = 3;

    fn food() -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![
                DesireTarget::new(GRAIN, DesireTargetType::Consume, 1.0),
                DesireTarget::new(BREAD, DesireTargetType::Consume, 2.0),
            ],
            amount: 3.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Fixed(1.0),
            decay: 0.0,
        }
    }

    fn plain(id: usize) -> Good {
        Good {
            id,
            name: format!("good {id}"),
            class: None,
            decay_rate: 0.0,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 1.0,
            tags: HashSet::new(),
            categories: vec![],
        }
    }

    fn world() -> Factuals {
        let mut factuals = Factuals::new();
        factuals.goods.insert(GRAIN, plain(GRAIN));
        factuals.goods.insert(BREAD, plain(BREAD));
        factuals
    }

    /// Grain and bread priced as given; bread offered when `offered` is above 0.
    fn market(grain: f64, bread: f64, offered: f64) -> Market {
        let mut market = Market::new(1);
        market.set_amv(GRAIN, grain);
        market.set_amv(BREAD, bread);
        market.goods.insert(BREAD, MarketGood { offered, ..MarketGood::new() });
        market
    }

    fn grain_holder() -> Pop {
        let mut pop = Pop::new(1);
        pop.job = Job::new([
            JobLine::new(0, Some(0.0), Vec::new()),
            JobLine::new(0, Some(0.0), Vec::new()),
        ]);
        pop.desires[0].push(food());
        pop.property.insert(GRAIN, PopPRow::new(3.0));
        pop
    }

    fn reserved(pop: &Pop, good: usize) -> f64 {
        pop.property.get(&good).map(|row| row.reserved).unwrap_or(0.0)
    }

    #[test]
    fn flag_a_good_when_an_offered_good_costs_under_the_share() {
        // Bread costs 0.5 per satisfaction, grain 1.0.
        assert_eq!(dear_targets(&food(), &world(), &market(1.0, 1.0, 5.0)), vec![true, false]);
        // Grain at 0.6: bread at 0.5 is above 0.8 of it.
        assert_eq!(dear_targets(&food(), &world(), &market(0.6, 1.0, 5.0)), vec![false, false]);
        // Bread not offered yesterday: nothing is dear.
        assert_eq!(dear_targets(&food(), &world(), &market(1.0, 1.0, 0.0)), vec![false, false]);
    }

    #[test]
    fn offer_held_grain_when_bread_is_cheaper() {
        let factuals = world();
        let mut kept = grain_holder();
        kept.split_priced_goods(&factuals, None);
        assert!(reserved(&kept, GRAIN) > 0.0);

        let mut swapped = grain_holder();
        let offers = swapped.split_priced_goods(&factuals, Some(&market(1.0, 1.0, 5.0)));
        assert_eq!(reserved(&swapped, GRAIN), 0.0);
        let grain = offers.iter().find(|offer| offer.good == GRAIN).map_or(0.0, |offer| offer.amount);
        assert!((grain - 3.0).abs() < 1e-9, "{grain}");

        // Dear bread keeps the grain.
        let mut dear = grain_holder();
        dear.split_priced_goods(&factuals, Some(&market(1.0, 4.0, 5.0)));
        assert!((reserved(&dear, GRAIN) - reserved(&kept, GRAIN)).abs() < 1e-9);
    }
}

#[cfg(test)]
mod offer_index_should {
    use super::{OfferIndex, SellOffer};
    use crate::game::actor::Actor;

    #[test]
    fn list_offers_in_the_order_a_scan_meets_them() {
        // Positions by good and by seller match a scan of the whole list,
        // also after offers are appended between lookups.
        let mut offers: Vec<SellOffer> = (0..40)
            .map(|at| SellOffer { seller: Actor::Pop(at % 7), good: at % 4, amount: 1.0 })
            .collect();
        let mut index = OfferIndex::default();
        index.sync(&offers);
        offers.push(SellOffer { seller: Actor::Firm(3), good: 2, amount: 2.0 });
        offers.push(SellOffer { seller: Actor::Pop(1), good: 5, amount: 2.0 });
        index.sync(&offers);
        for good in 0..6 {
            let scan: Vec<usize> = (0..offers.len()).filter(|&at| offers[at].good == good).collect();
            assert_eq!(index.of_good(good), scan.as_slice());
            for seller in (0..7).map(Actor::Pop).chain([Actor::Firm(3)]) {
                let scan: Vec<usize> =
                    (0..offers.len()).filter(|&at| offers[at].good == good && offers[at].seller == seller).collect();
                assert_eq!(index.of_seller(seller, good), scan.as_slice());
            }
        }
        // A shorter list is indexed again from the start.
        offers.truncate(3);
        index.sync(&offers);
        assert_eq!(index.of_good(0), &[0]);
        assert!(index.of_good(5).is_empty());
    }
}

#[cfg(test)]
mod luxury_save_days_should {
    use super::luxury_save_days;
    use crate::game::config::PopConfig;
    use crate::game::market::{Market, OwnershipSubject};

    #[test]
    fn step_one_day_a_level_for_an_owner_and_two_for_another_pop() {
        let mut market = Market::new(1);
        market.firms.insert(1);
        market.issue_ownership(OwnershipSubject::Firm(1), 1, 1.0);
        let config = PopConfig::default();
        assert_eq!(luxury_save_days(&market, &config, 1, 1.0), 5.0);
        assert_eq!(luxury_save_days(&market, &config, 1, 3.0), 7.0);
        assert_eq!(luxury_save_days(&market, &config, 2, 3.0), 9.0);
    }
}

#[cfg(test)]
mod durable_inputs_should {
    use super::*;
    use crate::game::good::Good;
    use crate::game::process::ProcessOutput;

    const LABOR: usize = 4;
    const TOOL: usize = 6;
    const LAND: usize = 7;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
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

    /// A recipe that spends one labor and uses `tools` tools a run, with a
    /// land factor when `land` is set.
    fn recipe(id: usize, tools: f64, land: bool) -> Process {
        let mut process = Process::new(id, "work", 0)
            .with_input(ProcessInput::new(LABOR, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(9, 1.0, false));
        if tools > 0.0 {
            process = process.with_input(ProcessInput::new(TOOL, tools, false, InputType::Capital, false));
        }
        if land {
            process = process.with_input(ProcessInput::new(LAND, 1.0, false, InputType::Factor, false));
        }
        process
    }

    #[test]
    fn cut_runs_to_the_held_capital_and_leave_the_rest_for_the_next_line() {
        // Four tools at two a run cover two of three runs and are all used,
        // so a second line on the same tool runs none.
        let mut held = HashMap::from([(TOOL, 4.0)]);
        near(durable_runs(&recipe(1, 2.0, false), 3.0, &mut held), 2.0);
        near(held[&TOOL], 0.0);
        near(durable_runs(&recipe(2, 1.0, false), 1.0, &mut held), 0.0);
        // A worn tool covers the share of a run it holds.
        let mut held = HashMap::from([(TOOL, 0.5)]);
        near(durable_runs(&recipe(1, 1.0, false), 1.0, &mut held), 0.5);
        // A recipe with no durable input keeps all its runs.
        near(durable_runs(&recipe(3, 0.0, false), 2.5, &mut HashMap::new()), 2.5);
    }

    #[test]
    fn need_any_of_a_factor_for_every_run_and_keep_it() {
        let mut held = HashMap::from([(LAND, 0.0)]);
        near(durable_runs(&recipe(1, 0.0, true), 3.0, &mut held), 0.0);
        let mut held = HashMap::from([(LAND, 0.5)]);
        near(durable_runs(&recipe(1, 0.0, true), 3.0, &mut held), 3.0);
        near(held[&LAND], 0.5);
    }

    #[test]
    fn order_needs_most_durable_first_and_keep_ties_in_order() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(LABOR, good(LABOR, 1.0));
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        factuals.goods.insert(LAND, good(LAND, 0.0));
        factuals.goods.insert(8, good(8, 0.2));
        let mut needs = vec![(LABOR, 1.0), (99, 1.0), (8, 1.0), (LAND, 1.0), (TOOL, 1.0)];
        sort_durable_first(&mut needs, &factuals);
        let order: Vec<usize> = needs.iter().map(|&(good, _)| good).collect();
        assert_eq!(order, vec![LAND, TOOL, 8, LABOR, 99]);
    }

    #[test]
    fn round_a_lasting_buffer_down_to_whole_units_and_never_under_the_need() {
        // A lasting good bought whole adds only whole units.
        near(buffer_target(1.0, 0.51, 1.0, true), 1.0);
        near(buffer_target(4.0, 0.51, 1.0, true), 6.0);
        // Other goods keep the share and the buy rounds it up.
        near(buffer_target(4.0, 0.01, 1.0, false), 4.04);
        // A currency step does not round.
        near(buffer_target(1.0, 0.51, 0.001, true), 1.51);
        near(buffer_target(2.0, -1.0, 1.0, true), 2.0);
    }
}

#[cfg(test)]
mod optional_efficiency_should {
    use super::*;
    use crate::game::job::{Job, JobLine};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};

    /// A tool of efficiency 1.
    const STEEL: usize = 20;
    /// A tool of efficiency 1.5.
    const MACHINE: usize = 21;
    /// Good the recipe spends.
    const INPUT: usize = 10;
    /// Good the recipe makes.
    const OUTPUT: usize = 1;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// One input makes two output, so an iteration's margin is 1 at price 1.
    fn recipe() -> Process {
        Process::new(1, "make", 0)
            .with_input(ProcessInput::new(INPUT, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(OUTPUT, 2.0, false))
    }

    /// An optional tool slot of steel at 1 and machine tools at 1.5, with
    /// `effect`.
    fn tools(kind: InputType, amount: f64, effect: InputEffect) -> ProcessInput {
        ProcessInput::new(STEEL, amount, false, kind, true)
            .with_bucket(vec![STEEL, MACHINE])
            .with_efficiency(vec![1.0, 1.5])
            .with_optional(effect)
    }

    #[test]
    fn scale_an_output_bonus_by_the_serving_members_efficiency() {
        // An output bonus of 0.5 on a run of 2 adds 1 at efficiency 1 and
        // 0.75 of the run, 1.5, at efficiency 1.5.
        let process = recipe().with_input(tools(InputType::Capital, 1.0, InputEffect::Output(0.5)));
        let slot = process.get_input(STEEL).unwrap();
        near(optional_gain(&process, slot, STEEL, None), 1.0);
        near(optional_gain(&process, slot, MACHINE, None), 1.5);
    }

    #[test]
    fn scale_throughput_input_and_extra_output_the_same_way() {
        // Throughput 0.2 lifts output and input cost together: a run of 2
        // for 1 gains 0.2 at efficiency 1 and 0.3 at 1.5.
        let process = recipe().with_input(tools(InputType::Capital, 1.0, InputEffect::Throughput(0.2)));
        let slot = process.get_input(STEEL).unwrap();
        near(optional_gain(&process, slot, STEEL, None), 0.2);
        near(optional_gain(&process, slot, MACHINE, None), 0.3);
        // An input cut of 0.2 saves 0.2 of the 1 spent, and 0.3 at 1.5.
        let process = recipe().with_input(tools(InputType::Capital, 1.0, InputEffect::Input(0.2)));
        let slot = process.get_input(STEEL).unwrap();
        near(optional_gain(&process, slot, STEEL, None), 0.2);
        near(optional_gain(&process, slot, MACHINE, None), 0.3);
        // Extra output of 2 at price 1 is worth 2, and 3 at 1.5.
        let process = recipe().with_input(tools(InputType::Capital, 1.0, InputEffect::ExtraOutput(OUTPUT, 2.0)));
        let slot = process.get_input(STEEL).unwrap();
        near(optional_gain(&process, slot, STEEL, None), 2.0);
        near(optional_gain(&process, slot, MACHINE, None), 3.0);
    }

    #[test]
    fn leave_one_good_slots_and_slots_with_no_effect_unscaled() {
        // A one-good slot has no efficiency to scale by.
        let single = recipe().with_input(
            ProcessInput::new(STEEL, 1.0, false, InputType::Capital, true).with_optional(InputEffect::Output(0.5)),
        );
        near(optional_gain(&single, single.get_input(STEEL).unwrap(), STEEL, None), 1.0);
        // A bucket with no effect gives no gain at either member, only its cost.
        let idle = recipe().with_input(
            ProcessInput::new(STEEL, 0.4, false, InputType::Destroyed, true)
                .with_bucket(vec![STEEL, MACHINE])
                .with_efficiency(vec![1.0, 1.5]),
        );
        let slot = idle.get_input(STEEL).unwrap();
        near(optional_gain(&idle, slot, STEEL, None), -0.4);
        near(optional_gain(&idle, slot, MACHINE, None), -0.4);
    }

    #[test]
    fn keep_an_optional_when_the_serving_member_earns_its_cost() {
        // The tool is spent: 1.2 a use. Steel adds 1, so it does not keep
        // its value. Machine tools add 1.5, so they do. With no member
        // named the slot is judged by its current good, steel.
        let process = recipe().with_input(tools(InputType::Destroyed, 1.2, InputEffect::Output(0.5)));
        let slot = process.get_input(STEEL).unwrap();
        assert!(!optional_keeps_value_by(&process, slot, STEEL, None));
        assert!(optional_keeps_value_by(&process, slot, MACHINE, None));
        assert!(!optional_keeps_value(&process, slot, None));
    }

    #[test]
    fn reserve_the_optional_by_the_member_the_pop_holds() {
        // Same recipe. A pop holding only machine tools reserves them for
        // two iterations, and one holding only steel reserves none.
        let process = recipe().with_input(tools(InputType::Destroyed, 1.2, InputEffect::Output(0.5)));
        let mut factuals = Factuals::new();
        factuals.processes.insert(1, process);
        let reserved = |held: usize| {
            let mut pop = Pop::new(1);
            pop.job = Job::new([JobLine::new(1, Some(2.0), vec![STEEL, MACHINE]), JobLine::new(0, Some(0.0), Vec::new())]);
            pop.property.insert(INPUT, PopPRow::new(10.0));
            pop.property.insert(held, PopPRow::new(10.0));
            pop.split_goods_sale_reserve(&factuals);
            pop.property[&held].reserved
        };
        near(reserved(MACHINE), 2.4);
        near(reserved(STEEL), 0.0);
    }
}
