#![allow(dead_code)]

use std::collections::{VecDeque};
use crate::game::util::{HashMap, HashSet};

use rand::rngs::StdRng;
use rand::SeedableRng;

use crate::game::actor::Actor;

mod subsistence;
pub use subsistence::{good_value, subsistence_cost_price, subsistence_options, InputSource, SubsistenceCache, SubsistenceRun};
use crate::game::config::{
    BASIC_UNMET_SENTIMENT, COMMON_SENTIMENT, CONTENTMENT_PULL,
    LUXURY_SENTIMENT, SOL_AVERAGE_DAYS, SOL_CHANGE_SENTIMENT,
    WEALTH_SENTIMENT,
};
use crate::game::effects::DesireEffect;
use crate::game::factuals::Factuals;
pub use crate::game::job::{Job, JobLine};
use crate::game::good::{GoodTag, TIME};
use crate::game::market::Market;
use crate::game::process::{
    fit_removal, InputType, Process, ProcessInput, ProcessResult,
};
use crate::game::scalingfactor::ScalingFactor;
use crate::game::sentiment::{Sentiment, SentimentKind, SentimentMod};
use crate::game::demographic_source::DemographicSource;
use crate::game::{
    desire::{Desire, DesireTargetType},
    household::Household,
};

/// Satisfaction a level may fall short by and still count as met.
///
/// [`Pop::tier_is_met`] and [`Pop::is_level_met`] both use it, so the
/// morning reserve and the night's eating agree on when a tier is covered.
const LEVEL_TOLERANCE: f64 = 1e-9;

pub use crate::game::effects::PopEffect;
pub use crate::game::pop_property::{DemoRow, PopPRow, PopRecords};

/// A population slice: one household block, its goods, and its desires.
/// Special role a pop can hold. Ordinary pops have none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PopRole {
    #[default]
    None,
    /// Hired soldier. Paid, basics plus own purchases.
    Soldier,
    /// Drafted. No pay, basics covered.
    Conscript,
    /// Works for the government (clerk, agent). Follows policy, paid a wage.
    GovernmentAgent,
    /// Shapes policy and benefits from government action. Above an agent.
    Politico,
    /// Owns a firm.
    Owner,
}

#[derive(Debug, Clone)]
pub struct Pop {
    pub id: usize,
    /// Whether the player controls this pop. Planning is skipped when set.
    pub controlled: bool,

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
    /// Coin owed as tax, filled from the day's sales and collected by the
    /// nation. Unpaid remainder is the dodge hook.
    pub pending_tax: f64,
    /// The currency savings of the pop. Anything in here is removed from [`Self::property`].
    /// It should not be counted for trade or use, and should be returned to property 
    /// after market phase so it can still get used/decayed properly.
    savings: HashMap<usize, f64>,
    /// Abstract value of the stacks in [`Self::savings`].
    effective_savings: f64,
    /// Coin this pop has on deposit across all banks, cached from the bank
    /// books by the daily bank phase. Counts toward savings targets in
    /// shopping. The coin itself stays inside the bank firm, so this is
    /// bookkeeping only and never adds to the money supply.
    bank_deposits: f64,
    /// Primary checking bank firm id, cached from checking-bank books.
    checking_bank: Option<usize>,
    /// Cached primary checking account balance. Bookkeeping only; coin stays in the bank.
    checking_balance: f64,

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
    pub sol_samples: VecDeque<f64>,

    /// Consecutive days the recorded living was under full basic needs.
    ///
    /// [`Self::record_sol`] adds one while today is under that line and
    /// clears the count when it is not.
    pub days_below_basic: i32,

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
    pub auction_notes: crate::game::util::HashMap<usize, crate::game::auction_note::AuctionNote>,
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
    /// Religion whose attraction is tripled because its institution is
    /// joined to the government. Cleared after one draw.
    pub government_pull: Option<usize>,
    /// Special role. None for ordinary pops.
    pub role: PopRole,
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
            controlled: false,
            subsistence_rate: 0.0,
            subsistence_type: SubsistenceType::Basic,
            job: Job::none(),
            transport_spent: 0.0,
            transport_purchased: 0.0,
            shop_stop: ShopStop::Idle,
            time_consumed: 0.0,
            last_consumed: HashMap::default(),
            last_spent: HashMap::default(),
            last_subsisted: HashMap::default(),
            held_desire_time: 0.0,
            held_transport_time: 0.0,
            property: HashMap::default(),
            pending_tax: 0.0,
            savings: HashMap::default(),
            effective_savings: 0.0,
            bank_deposits: 0.0,
            checking_bank: None,
            checking_balance: 0.0,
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
            offer_records: HashMap::default(),
            day_sought: HashMap::default(),
            day_bought: HashMap::default(),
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
            auction_notes: crate::game::util::HashMap::default(),
            auction_intent: Vec::new(),
            time_preference: 1.0,
            personality: crate::game::personality::Personality::default(),
            goal: crate::game::personality::PopGoal::Idle,
            goal_elapsed: 0,
            goal_span: 0,
            deal: crate::game::deal::DealBook::default(),
            charity_pull: None,
            government_pull: None,
            role: PopRole::None,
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
        new.property = HashMap::default();
        new.savings = HashMap::default();
        new.effective_savings = 0.0;
        new.bank_deposits = 0.0;
        new.checking_bank = None;
        new.checking_balance = 0.0;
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
        new.offer_records = HashMap::default();
        new.day_sought = HashMap::default();
        new.day_bought = HashMap::default();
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
            let iterations = self.planned_iterations(process, *target, factuals);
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
                if !input.is_bucket() {
                    if let Some(per_unit) = process.self_supplies_labor(input.good, factuals) {
                        let from_stock = self.available(input.good).min(need);
                        if from_stock > 0.0 {
                            self.reserve_up_to(input.good, from_stock);
                        }
                        let short = (need - from_stock).max(0.0);
                        if short > 0.0 {
                            self.reserve_up_to(TIME, short * per_unit);
                        }
                        continue;
                    }
                }
                self.reserve_slot(input, need);
            }
        }
        // Listed optionals that do not lower the iteration's margin.
        for (process_id, target, listed) in &lines {
            let Some(process) = factuals.get_process(*process_id) else {
                continue;
            };
            let iterations = self.planned_iterations(process, *target, factuals);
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
    pub(crate) fn planned_iterations(&self, process: &Process, target: Option<f64>, factuals: &Factuals) -> f64 {
        match target {
            Some(n) => {
                debug_assert!(n.is_finite() && n >= 0.0);
                n
            }
            None => self.iterations_from_stock(process, factuals),
        }
    }

    /// # Iterations From Stock
    ///
    /// The most iterations `process` can run from unreserved property.
    ///
    /// Only required inputs that are not factors limit the run. A bucket
    /// slot counts every member. Required labor-good inputs may also draw
    /// on unreserved [`TIME`] at their conversion rate. Returns 0 when no
    /// such input exists.
    fn iterations_from_stock(&self, process: &Process, factuals: &Factuals) -> f64 {
        let mut cap = None;
        let mut time_pool_per_run = 0.0;
        let mut labor_stock_time = 0.0;
        for input in &process.inputs {
            if input.is_optional() || matches!(input.input_type, InputType::Factor) {
                continue;
            }
            debug_assert!(input.amount.is_finite() && input.amount > 0.0);
            if input.good == TIME {
                time_pool_per_run += input.amount;
                continue;
            }
            if !input.is_bucket() {
                if let Some(per_unit) = process.self_supplies_labor(input.good, factuals) {
                    time_pool_per_run += input.amount * per_unit;
                    labor_stock_time += self.available(input.good) * per_unit;
                    continue;
                }
            }
            let runs = input.units_by(|good| self.available(good)) / input.amount;
            cap = Some(cap.map(|held: f64| held.min(runs)).unwrap_or(runs));
        }
        if time_pool_per_run > 0.0 {
            let runs = (self.available(TIME) + labor_stock_time) / time_pool_per_run;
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
        let _config = &factuals.config.pop;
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

    /// # Bank Deposits
    ///
    /// Coin on deposit at banks, as cached by the bank phase.
    ///
    /// Returns that cache.
    pub fn bank_deposits(&self) -> f64 {
        self.bank_deposits
    }

    /// # Set Bank Deposits
    ///
    /// Stores `value` as the cached bank deposit balance. Negative or
    /// non-finite values store 0.
    pub fn set_bank_deposits(&mut self, value: f64) {
        self.bank_deposits = if value.is_finite() { value.max(0.0) } else { 0.0 };
    }

    /// # Get Id
    ///
    /// Returns this pop's id.
    pub fn get_id(&self) -> usize {
        self.id
    }

    /// # Checking Bank
    ///
    /// Firm id of this pop's cached primary checking bank, if any.
    pub fn checking_bank(&self) -> Option<usize> {
        self.checking_bank
    }

    /// # Checking Balance
    ///
    /// Cached balance in this pop's primary checking account.
    pub fn checking_balance(&self) -> f64 {
        self.checking_balance
    }

    /// # Set Checking Account
    ///
    /// Updates the cached primary checking bank id and balance for this pop.
    pub fn set_checking_account(&mut self, bank: Option<usize>, balance: f64) {
        let bal = if balance.is_finite() { balance.max(0.0) } else { 0.0 };
        if bal <= 0.0 {
            self.checking_bank = None;
            self.checking_balance = 0.0;
        } else {
            self.checking_bank = bank;
            self.checking_balance = bal;
        }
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

    /// # Auction Holdings
    ///
    /// Auctioned goods this pop holds at least one whole unit of, in property
    /// or savings. Returns good and quantity pairs in id order.
    pub(crate) fn auction_holdings(&self, factuals: &crate::game::factuals::Factuals) -> Vec<(usize, f64)> {
        let mut ids: Vec<usize> = self.property.keys().chain(self.savings.keys()).copied()
            .filter(|&g| g != crate::game::good::TIME && g != crate::game::good::SHARE_BASE && factuals.is_auctioned(g))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .map(|g| (g, self.holding(g)))
            .filter(|&(_, q)| q >= 1.0)
            .collect()
    }

    /// # Get Time Preference
    ///
    /// Returns this pop's time preference.
    pub fn get_time_preference(&self) -> f64 {
        self.time_preference
    }

    /// # Is Controlled
    ///
    /// Returns whether the player controls this pop.
    pub fn is_controlled(&self) -> bool {
        self.controlled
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
        self.bank_deposits += other.bank_deposits;
        other.bank_deposits = 0.0;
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
        if process.work_time(factuals) <= 0.0 {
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
            .filter_map(|line| factuals.get_process(line.process).map(|process| line_time(line.target, process.work_time(factuals))))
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
            let attempted = self.planned_iterations(process, target, factuals);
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
            let mut inputs = self.job_inputs(process, &optional);
            let synth = self.supply_labor_from_time(process, &mut inputs, factuals);
            let mut result = process.do_process(&inputs, run_target, factuals);
            settle_synthesized_labor(&mut result, &synth);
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
        let mut inputs = HashMap::default();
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

    /// # Supply Labor From Time
    ///
    /// Tops up required non-bucket labor-good inputs in `inputs` from this
    /// pop's [`TIME`], returning `(good, held_before, time_per_unit)` for each
    /// labor good that drew on time so [`settle_synthesized_labor`] can bill
    /// [`TIME`] for the portion actually spent.
    fn supply_labor_from_time(
        &self, process: &Process, inputs: &mut HashMap<usize, f64>, factuals: &Factuals,
    ) -> Vec<(usize, f64, f64)> {
        let mut labor_inputs: Vec<(usize, f64, f64)> = Vec::new();
        for input in &process.inputs {
            if input.is_optional() || input.is_bucket() || input.good == TIME {
                continue;
            }
            if let Some(per_unit) = process.self_supplies_labor(input.good, factuals) {
                if let Some(existing) = labor_inputs.iter_mut().find(|(g, _, _)| *g == input.good) {
                    existing.1 += input.amount;
                } else {
                    labor_inputs.push((input.good, input.amount, per_unit));
                }
            }
        }
        if labor_inputs.is_empty() {
            return Vec::new();
        }
        let avail_time = self.property.get(&TIME).map_or(0.0, |row| row.quantity.max(0.0));
        let total_time = process.work_time(factuals);
        if avail_time <= 0.0 || total_time <= 0.0 {
            return Vec::new();
        }
        let raw_time = process.required_time();
        if raw_time > 0.0 {
            inputs.insert(TIME, avail_time * (raw_time / total_time));
        }
        let mut synth = Vec::with_capacity(labor_inputs.len());
        for (good, amount, per_unit) in labor_inputs {
            let held = inputs.get(&good).copied().unwrap_or(0.0);
            let share_time = avail_time * (amount * per_unit / total_time);
            let extra = share_time / per_unit;
            if extra > 0.0 {
                inputs.insert(good, held + extra);
                synth.push((good, held, per_unit));
            }
        }
        synth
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
                let removed = (spent + used).min(row.quantity);
                row.spend_aged_first(removed);
                if spent > 0.0 {
                    row.quantity = (row.quantity - spent).max(0.0);
                    row.spent += spent;
                }
                if used > 0.0 {
                    row.quantity = (row.quantity - used).max(0.0);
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
        let mut gains: HashMap<usize, f64> = HashMap::default();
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
        let time_per = process.work_time(factuals);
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
                let mut intent = intent;
                if !self.is_controlled() && crate::game::auction::share_trading::is_share_trading_open(market, factuals, None, None, good) {
                    intent = crate::game::auction::share_trading::adjust_intent(
                        intent, factuals, price, daily, horizon, held, coin, self.day_savings(market).max(0.0) * factuals.config.market.share_cash_reserve_days, selling == Some(good),
                    );
                }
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
        let cost = spent_input_value(process, market, factuals, line.completed);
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
            if !(process.is_labor() || process.is_craft_in(factuals)) || full.contains(&id) || own.contains(&id) {
                continue;
            }
            // A pop holds no tech: only what its market has unlocked.
            if !factuals.tech_tree.is_process_open(process, &[&market.tech]) {
                continue;
            }
            let row = process.outputs.first().and_then(|output| market.goods.get(&output.good));
            let sold = row.map_or(1.0, |row| row.salability.clamp(0.0, 1.0));
            let time = process.work_time(factuals);
            if time == 0.0 || !materials_on_offer(process, market, factuals) {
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
                input.good != crate::game::good::TIME
                    && !input.is_optional()
                    && (input.is_bucket() || process.self_supplies_labor(input.good, factuals).is_none())
            });
            let clear_margin = process.is_craft_in(factuals) && uses_input && pay > rival * 1.5;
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
        let time = process.work_time(factuals);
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
        self.tier_cost(market, 0)
    }

    /// # Household Day Savings
    ///
    /// What one day of basic desires costs **per household**: [`Self::day_savings`]
    /// divided by this pop's household count. [`Self::day_savings`] is for the
    /// whole pop (desire amounts scale with the pop's people), so a 100
    /// household pop reads 100 times a household's cost. A pop with no
    /// households costs 0.
    pub fn household_day_savings(&self, market: &Market) -> f64 {
        self.household_tier_cost(market, 0)
    }

    /// # Household Tier Cost
    ///
    /// One day of desires in `tier` (0 basic, 1 common, 2 luxury), per
    /// household. See [`Self::tier_cost`] for the whole-pop figure.
    pub fn household_tier_cost(&self, market: &Market, tier: usize) -> f64 {
        let households = self.demographics.household.count;
        if households > 0.0 {
            self.tier_cost(market, tier) / households
        } else {
            0.0
        }
    }

    /// # Tier Cost
    ///
    /// One day of the desires in `tier` for the whole pop, priced as
    /// [`Self::day_savings`] prices tier 0. A tier the pop lacks costs 0.
    pub fn tier_cost(&self, market: &Market, tier: usize) -> f64 {
        let Some(desires) = self.desires.get(tier) else {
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

#[allow(unused_imports)]
pub(crate) use shop::{input_buffer_share, is_locked_bucket_current, shop_firm};
mod shop;
#[cfg(test)]
pub(crate) use shop::pick_seller_with_relations;
mod plan;
#[cfg(test)]
mod tests;
use plan::{
    line_time,
    materials_on_offer,
    rise_or_step_down,
    spent_input_value,
    time_steps,
    weighted_process,
};
use shop::{
    CraftVerdict,
    LinePlan,
    dear_targets,
    desire_walk_setup,
    is_currency,
    judge_craft,
    plan_votes,
    sized_steps,
    smooth_rate,
    step_units,
};
pub use plan::{LineValue, line_value, market_price};
pub use shop::{PlanVotes, ShopStop};
#[allow(unused_imports)]
/// # Settle Synthesized Labor
///
/// Rewrites any labor-good spending in `result` above the pop's pre-run stock
/// `held` into [`TIME`] spending at `time_per_unit`, so [`Pop::apply_job_result`]
/// deducts the pop's own time instead of a labor good it did not hold.
fn settle_synthesized_labor(result: &mut ProcessResult, synth: &[(usize, f64, f64)]) {
    let mut time_used = 0.0;
    for &(good, held, per_unit) in synth {
        let spent = result.spent.get(&good).copied().unwrap_or(0.0);
        let synth_used = (spent - held).max(0.0);
        if synth_used <= 0.0 {
            continue;
        }
        time_used += synth_used * per_unit;
        let new_spent = (spent - synth_used).max(0.0);
        if new_spent <= 1e-12 {
            result.spent.remove(&good);
        } else {
            result.spent.insert(good, new_spent);
        }
        let change = result.changes.get(&good).copied().unwrap_or(0.0) + synth_used;
        if change.abs() <= 1e-12 {
            result.changes.remove(&good);
        } else {
            result.changes.insert(good, change);
        }
    }
    if time_used > 0.0 {
        *result.spent.entry(TIME).or_insert(0.0) += time_used;
        *result.changes.entry(TIME).or_insert(0.0) -= time_used;
    }
}

#[cfg(test)]
pub(crate) use plan::optional_keeps_value;
pub(crate) use plan::{optional_gain, optional_keeps_value_by};
pub(crate) use shop::{
    OfferIndex,
    ShopBook,
    affordable_runs,
    buy_from_offers_with,
    buy_step,
    can_fund_one,
    firm_purse,
    grid_down,
    household_floor_steps,
    keeper_floor_steps,
    owner_floor_steps,
    purchase_cost,
    shop_firm_with,
};
