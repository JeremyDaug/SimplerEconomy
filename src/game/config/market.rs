//! Market, deal, and related tunables.
//!
//! Split from config.rs.

use super::*;


/// Market tunables.
///
/// `salability_default` is the salability of a good with no record.
/// `amv_epsilon` is the half-width of the stored-AMV dead zone.
/// `price_gain` and `price_cap` scale the daily surplus and shortage step.
/// `cost_margin` is the share above a good's cost where a price opens and a
/// rise stops. `cap_lift_step`, `cap_lift_fall` and `cap_lift_max` lift
/// that stop while a good stays short. `unsold_fall` is the largest daily
/// fall of a good that was offered and did not trade.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MarketConfig {
    /// Half-width of the AMV dead zone around zero. Must be `> 0`.
    ///
    /// A stored AMV inside this band is not kept. It lands on this value
    /// with the opposite sign from the previous AMV. This is not a price floor.
    pub amv_epsilon: f64,
    /// Salability of a good with no recorded value yet. Must be from 0 to 1.
    pub salability_default: f64,
    /// Fractional gain on a surplus or shortage. Must be `> 0`.
    ///
    /// The design band is 0.05 to 0.15. The default is [`PRICE_GAIN`].
    pub price_gain: f64,
    /// Largest surplus or shortage ratio a day's step counts. Must be `> 0`
    /// and `<= 1`.
    ///
    /// The largest daily move is `price_gain` times this. The default is
    /// [`PRICE_CAP`], so 5%. The day's ratio is already within 1.
    pub price_cap: f64,
    /// Share above a good's dearest unit cost where its opening price sits and
    /// a rising price stops. Must be `>= 0`.
    ///
    /// The default is 0.10. At 0 a price opens at cost and rises no higher.
    pub cost_margin: f64,
    /// Share of a good's dearest unit cost its rise stop lifts on a short
    /// day, times the share of what was sought that went unmet. Must be `>= 0`.
    ///
    /// The default is [`CAP_LIFT_STEP`]. At 0 the stop stays at
    /// `cost_margin`.
    pub cap_lift_step: f64,
    /// Share of a good's dearest unit cost its lift falls on a day that is
    /// not short, down to 0. Must be `>= 0`.
    ///
    /// The default is [`CAP_LIFT_FALL`].
    pub cap_lift_fall: f64,
    /// Most the lift reaches, as a share of the dearest unit cost. Must be `>= 0`.
    ///
    /// The default is [`CAP_LIFT_MAX`].
    pub cap_lift_max: f64,
    /// Days of rent or dividend an auction good must pay back to be worth buying.
    ///
    /// Long on purpose so ownership is a commitment. Default 75. Time
    /// preference scales it later; 1.0 is neutral.
    pub auction_horizon: f64,
    /// Days between AI listing and large-split checks. Must be `>= 1`.
    pub listing_eval_days: u64,
    /// Minimum firm age in days before an AI firm may list. Must be `>= 0`.
    pub listing_min_age_days: u32,
    /// Days a firm must wait after listing or delisting before it may list
    /// or delist again. About one year. Must be `>= 0`.
    pub listing_cooldown_days: u64,
    /// Premium over the blended share value paid to buy out the holders who
    /// do not support a delisting. A ratio, must be `>= 0`.
    pub delist_premium: f64,
    /// A firm splits its shares tenfold when its wealth is at least this
    /// many times the median live firm's wealth. Must be `> 0`.
    pub large_split_ratio: f64,
    /// Default fraction of shares the owner keeps when an AI firm lists.
    /// Must be from 0 to 1.
    pub listing_retained_percent: f64,
    /// Days a firm must wait between Share Registry stage moves.
    pub registry_stage_cooldown_days: u64,
    /// Wealth-to-median ratio at which firm size gives its full weight toward listing. Smaller firms give a smaller, squared share.
    pub listing_size_pressure_ratio: f64,
    /// Share of daily profit at which registry upkeep gives its full weight toward pulling back.
    pub registry_upkeep_profit_ratio: f64,
    /// Non-owner outside holding fraction that gives a takeover threat its full weight.
    pub registry_takeover_threat_share: f64,
    /// Base chance at each evaluation that an AI firm lists or steps down a stage when its weighted listing score is 1. The chance is this base times the score, capped by listing_max_chance.
    pub listing_base_chance: f64,
    /// Weight of unmet capital need in the listing score.
    pub listing_capital_weight: f64,
    /// Weight of owner openness, (cooperation - centralization) / 2, in the listing score.
    pub listing_openness_weight: f64,
    /// Weight of firm size relative to the median live firm in the listing score.
    pub listing_size_weight: f64,
    /// Highest chance at one evaluation that an AI firm lists or steps down.
    pub listing_max_chance: f64,
    /// Factor on the chance of each further step toward a fully public firm.
    pub listing_step_factor: f64,
    /// Base chance at each evaluation that an AI firm steps up or drops its registry when its weighted retreat score is 1.
    pub registry_retreat_base_chance: f64,
    /// Weight of registry upkeep relative to profit in the retreat score.
    pub registry_upkeep_weight: f64,
    /// Weight of the owner wanting control in the retreat score.
    pub registry_control_weight: f64,
    /// Weight of takeover threats in the retreat score.
    pub registry_takeover_weight: f64,
    /// Highest chance at one evaluation that an AI firm steps up or drops its registry.
    pub registry_retreat_max_chance: f64,
    /// Fraction of a holding an AI seller offers in one day, and fraction of
    /// a company's shares an AI buyer bids for in one day. Must be > 0 and <= 1.
    pub share_daily_trade_ratio: f64,
    /// Fraction of its coin an AI buyer spends on one share good in a day
    /// when buying more than one unit. Must be > 0 and <= 1.
    pub share_buy_cash_ratio: f64,
    /// Days of basic living costs a pop wants in coin. A pop with less is
    /// cash-short. Must be >= 0.
    pub share_cash_reserve_days: f64,
    /// Cash a holder wants, as a fraction of its value of one share, when it
    /// has no living costs or firm reserve. Must be >= 0.
    pub share_cash_reserve_ratio: f64,
    /// Largest discount below its valuation a cash-short holder asks.
    /// The discount grows with the cash shortage. Must be from 0 to 1.
    pub share_cash_discount_ratio: f64,
    /// How far above a holder's own valuation the market price must be for
    /// the holder to take profit. A ratio, must be >= 0.
    pub share_take_profit_ratio: f64,
    /// Central time preference. 1.0 is neutral. Below 1 shortens the
    /// horizon (impatient), above 1 lengthens it. Placeholder for later.
    pub time_preference: f64,
    /// Largest daily fall of a good that was offered and did not trade. Must be from 0 to 1.
    ///
    /// The default is 0.005, a quarter of the largest daily rise. A larger
    /// share lets a glut collapse a price faster. At 0 an unsold price holds.
    pub unsold_fall: f64,
    /// Share of the core price move kept on a day a good had buyable supply
    /// posted and traded nothing. Must be from 0 to 1.
    ///
    /// Buyable supply is a posted offer, which holds a whole buy step. The move is
    /// the day's whole core step, a rise or a fall, and it is scaled before
    /// the cost cap. At 1 nothing is damped and at 0 the price holds. A day
    /// with nothing buyable posted keeps the whole move. It applies to every
    /// good the same way, labor included, and only when `deal.enabled` is
    /// on, so with the deal layer off the price moves as before. The default
    /// is [`NO_TRADE_DAMP`].
    pub no_trade_damp: f64,
    /// Weight of the core sought-and-offered move in the daily price move.
    /// Must be `>= 0`.
    ///
    /// The core step, the move [`crate::game::market::Market::move_prices`]
    /// makes from `sought`, `offered` and `volume`, is multiplied by it before
    /// damping and the cost cap. At 1, the default, the step is whole. At 0 the
    /// core move is off, and the price only moves by recentering
    /// (`deal.recenter_rate`) and the pull (`deal.pull_rate`). A good's opening
    /// price is not weighted. Applies to every good the same way, labor
    /// included. The default is [`CORE_WEIGHT`].
    pub core_weight: f64,
    /// Days a good's average unmet demand spreads over. Must be `>= 1`.
    ///
    /// Each day moves [`crate::game::market::MarketGood::unmet`] one part
    /// in this many toward the day's unmet demand. At 1 it is today's
    /// alone. The default is [`UNMET_WINDOW_DAYS`].
    pub unmet_window_days: f64,
    /// Factor a good's shortage pressure takes on a day it is not short.
    /// Must be from 0 to 1.
    ///
    /// A short day, more sought than offered, adds the share of what was
    /// sought that was not offered, so pressure builds on a run of short days,
    /// walks down on good days, and never resets on one. The default is
    /// [`MARKET_PRESSURE_DECAY`].
    pub pressure_decay: f64,
    /// Shortage pressure each firm chronically short of a good adds to it a
    /// day, see [`crate::game::firm::Firm::chronic`]. Must be `>= 0`.
    ///
    /// The default is [`MARKET_CHRONIC_PRESSURE_PER_FIRM`].
    pub chronic_pressure_per_firm: f64,
    /// Shortage pressure that adds one whole to the selection multiplier.
    /// Must be above 0.
    ///
    /// The default is [`MARKET_PRESSURE_SCORE_SCALE`].
    pub pressure_score_scale: f64,
    /// Largest selection multiplier shortage pressure gives. Must be
    /// `>= 1`.
    ///
    /// The default is [`MARKET_PRESSURE_SCORE_MAX`].
    pub pressure_score_max: f64,
    /// Shortage pressure at which a good counts as short for an owner's
    /// reinvestment and for an unprofitable firm adding a line nobody
    /// supplies. Must be `>= 0`.
    ///
    /// The default is [`MARKET_PRESSURE_SELECT_MIN`].
    pub pressure_select_min: f64,
    /// Shortage pressure that stands for one short day when a pop checks
    /// whether a good's price is a real one before it splits off to work it.
    /// Must be above 0.
    ///
    /// The default is [`MARKET_PRESSURE_DAY_SHARE`].
    pub pressure_day_share: f64,
    /// Days a good's recent price spreads over. Must be `>= 1`.
    ///
    /// Each day moves [`crate::game::market::MarketGood::recent_price`] one
    /// part in this many toward the value just written. At 1 it is that
    /// value. The default is [`PRICE_MEMORY_DAYS`].
    pub price_memory_days: f64,
    /// Days unsold soft stock takes to count fully as hard, for a good held
    /// for `soft_age_ref_days`. Must be `>= 1`.
    ///
    /// See [`crate::game::market::Market::hard_offers`]. The default is
    /// [`SOFT_AGE_DAYS`].
    pub soft_age_days: f64,
    /// Days a seller expects to hold a good at which `soft_age_days` applies
    /// unscaled. Must be above 0.
    ///
    /// The default is [`SOFT_AGE_REF_DAYS`].
    pub soft_age_ref_days: f64,
    /// Smallest scale on `soft_age_days`. Must be above 0 and at most
    /// `soft_age_max_scale`.
    ///
    /// The default is [`SOFT_AGE_MIN_SCALE`].
    pub soft_age_min_scale: f64,
    /// Largest scale on `soft_age_days`. Must be at least `soft_age_min_scale`.
    ///
    /// The default is [`SOFT_AGE_MAX_SCALE`].
    pub soft_age_max_scale: f64,
    /// How strongly a partial sale slows the aging clock. Must be from 0 to 1.
    ///
    /// A day with units left adds one day less this share of the units
    /// sold. At 0 the clock adds a whole day whenever anything is left.
    /// The default is [`SOFT_AGE_SALE_WEIGHT`].
    pub soft_age_sale_weight: f64,
    /// Share of the soft offers that counts toward the fall threshold.
    /// Must be from 0 to 1.
    ///
    /// A price falls when sought is below the hard offers plus this share
    /// of the soft offers, see [`crate::game::market::Market::move_prices`]. At 0
    /// it falls only below the hard offers. At 1 it falls whenever sought
    /// is below all offered. The default is [`SOFT_FALL_SHARE`].
    pub soft_fall_share: f64,
    /// Weight of the units traded against the left-over units in the price
    /// move. Must be `>= 0`.
    ///
    /// The step of a price that moves on its ledger is scaled by the
    /// left-over units, unmet plus unsold, over this weight times the
    /// units traded, at most 1. A good that cleared leaves little over, so
    /// its price barely moves. A larger weight slows a price more for the
    /// same left-over units. At 0, and when nothing traded, the step is
    /// whole. The default is [`PRICE_STAB_WEIGHT`].
    pub price_stab_weight: f64,
    /// Grid prices sit on. Must be `>= 0`.
    ///
    /// A price that moves is rounded to a multiple of this in the direction
    /// of the move, so any move changes it by at least one tick, and a
    /// price that opens or has not moved is set to the nearest multiple,
    /// never 0. At 0 prices are not rounded. The default is [`PRICE_TICK`].
    pub price_tick: f64,
}

impl Default for MarketConfig {
    /// # Default
    ///
    /// The AMV dead zone is `1e-9`. Salability starts at one. Price
    /// gain is [`PRICE_GAIN`], the price cap is [`PRICE_CAP`], the cost margin is
    /// [`COST_MARGIN`], the cap lift keys are [`CAP_LIFT_STEP`],
    /// [`CAP_LIFT_FALL`] and [`CAP_LIFT_MAX`], the unsold fall is
    /// [`UNSOLD_FALL`], the no-trade damp is [`NO_TRADE_DAMP`], the unmet window is [`UNMET_WINDOW_DAYS`], the
    /// price memory is [`PRICE_MEMORY_DAYS`], soft stock ages over
    /// [`SOFT_AGE_DAYS`] at [`SOFT_AGE_REF_DAYS`] held, scaled from
    /// [`SOFT_AGE_MIN_SCALE`] to [`SOFT_AGE_MAX_SCALE`], a partial sale
    /// slows it by [`SOFT_AGE_SALE_WEIGHT`], and the soft fall share is
    /// [`SOFT_FALL_SHARE`], the price move weighs the units traded by
    /// [`PRICE_STAB_WEIGHT`], and prices sit on a grid of [`PRICE_TICK`].
    fn default() -> Self {
        Self {
            amv_epsilon: 1e-9,
            salability_default: 1.0,
            price_gain: PRICE_GAIN,
            price_cap: PRICE_CAP,
            cost_margin: COST_MARGIN,
            cap_lift_step: CAP_LIFT_STEP,
            cap_lift_fall: CAP_LIFT_FALL,
            cap_lift_max: CAP_LIFT_MAX,
            unsold_fall: UNSOLD_FALL,
            no_trade_damp: NO_TRADE_DAMP,
            core_weight: CORE_WEIGHT,
            unmet_window_days: UNMET_WINDOW_DAYS,
            pressure_decay: MARKET_PRESSURE_DECAY,
            chronic_pressure_per_firm: MARKET_CHRONIC_PRESSURE_PER_FIRM,
            pressure_score_scale: MARKET_PRESSURE_SCORE_SCALE,
            pressure_score_max: MARKET_PRESSURE_SCORE_MAX,
            pressure_select_min: MARKET_PRESSURE_SELECT_MIN,
            pressure_day_share: MARKET_PRESSURE_DAY_SHARE,
            price_memory_days: PRICE_MEMORY_DAYS,
            soft_age_days: SOFT_AGE_DAYS,
            soft_age_ref_days: SOFT_AGE_REF_DAYS,
            soft_age_min_scale: SOFT_AGE_MIN_SCALE,
            soft_age_max_scale: SOFT_AGE_MAX_SCALE,
            soft_age_sale_weight: SOFT_AGE_SALE_WEIGHT,
            soft_fall_share: SOFT_FALL_SHARE,
            price_stab_weight: PRICE_STAB_WEIGHT,
            price_tick: PRICE_TICK,
            auction_horizon: 75.0,
            listing_eval_days: 10,
            listing_min_age_days: 30,
            listing_cooldown_days: 365,
            delist_premium: 0.20,
            large_split_ratio: 2.0,
            listing_retained_percent: 0.60,
            registry_stage_cooldown_days: 90,
            listing_size_pressure_ratio: 2.5,
            registry_upkeep_profit_ratio: 0.25,
            registry_takeover_threat_share: 0.20,
            listing_base_chance: 0.10,
            listing_capital_weight: 1.0,
            listing_openness_weight: 1.2,
            listing_size_weight: 1.0,
            listing_max_chance: 0.40,
            listing_step_factor: 0.75,
            registry_retreat_base_chance: 0.08,
            registry_upkeep_weight: 1.0,
            registry_control_weight: 0.6,
            registry_takeover_weight: 1.2,
            registry_retreat_max_chance: 0.35,
            share_daily_trade_ratio: 0.10,
            share_buy_cash_ratio: 0.10,
            share_cash_reserve_days: 5.0,
            share_cash_reserve_ratio: 0.50,
            share_cash_discount_ratio: 0.20,
            share_take_profit_ratio: 0.05,
            time_preference: 1.0,
        }
    }
}

impl MarketConfig {
    /// # Validate
    ///
    /// Appends a problem when `amv_epsilon` is not finite or not above 0,
    /// when `salability_default` is outside 0 to 1, when `price_gain` is not
    /// above 0, when `price_cap` is not above 0 and at most 1, or when
    /// `cost_margin`, `cap_lift_step`, `cap_lift_fall` or `cap_lift_max` is
    /// not finite or is below 0, when `unsold_fall` or `no_trade_damp` is
    /// outside 0 to 1, or
    /// when `unmet_window_days`, `price_memory_days` or `soft_age_days` is not
    /// finite or is below 1, when `soft_age_ref_days` or `soft_age_min_scale`
    /// is not above 0, when `soft_age_max_scale` is below `soft_age_min_scale`,
    /// when `soft_age_sale_weight` or `soft_fall_share` is outside 0 to 1,
    /// or when `price_stab_weight` or `price_tick` is not finite or is
    /// below 0.
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        above(problems, "market.amv_epsilon", self.amv_epsilon, 0.0);
        unit_share(problems, "market.pressure_decay", self.pressure_decay);
        at_least(problems, "market.chronic_pressure_per_firm", self.chronic_pressure_per_firm, 0.0);
        above(problems, "market.pressure_score_scale", self.pressure_score_scale, 0.0);
        at_least(problems, "market.pressure_score_max", self.pressure_score_max, 1.0);
        at_least(problems, "market.pressure_select_min", self.pressure_select_min, 0.0);
        above(problems, "market.pressure_day_share", self.pressure_day_share, 0.0);
        unit_share(
            problems,
            "market.salability_default",
            self.salability_default,
        );
        above(problems, "market.price_gain", self.price_gain, 0.0);
        above(problems, "market.price_cap", self.price_cap, 0.0);
        at_least(problems, "market.cost_margin", self.cost_margin, 0.0);
        at_least(problems, "market.cap_lift_step", self.cap_lift_step, 0.0);
        at_least(problems, "market.cap_lift_fall", self.cap_lift_fall, 0.0);
        at_least(problems, "market.cap_lift_max", self.cap_lift_max, 0.0);
        unit_share(problems, "market.unsold_fall", self.unsold_fall);
        above(problems, "market.listing_size_pressure_ratio", self.listing_size_pressure_ratio, 0.0);
        above(problems, "market.registry_upkeep_profit_ratio", self.registry_upkeep_profit_ratio, 0.0);
        above(problems, "market.registry_takeover_threat_share", self.registry_takeover_threat_share, 0.0);
        unit_share(problems, "market.listing_base_chance", self.listing_base_chance);
        at_least(problems, "market.listing_capital_weight", self.listing_capital_weight, 0.0);
        at_least(problems, "market.listing_openness_weight", self.listing_openness_weight, 0.0);
        at_least(problems, "market.listing_size_weight", self.listing_size_weight, 0.0);
        unit_share(problems, "market.listing_max_chance", self.listing_max_chance);
        unit_share(problems, "market.listing_step_factor", self.listing_step_factor);
        unit_share(problems, "market.registry_retreat_base_chance", self.registry_retreat_base_chance);
        at_least(problems, "market.registry_upkeep_weight", self.registry_upkeep_weight, 0.0);
        at_least(problems, "market.registry_control_weight", self.registry_control_weight, 0.0);
        at_least(problems, "market.registry_takeover_weight", self.registry_takeover_weight, 0.0);
        unit_share(problems, "market.registry_retreat_max_chance", self.registry_retreat_max_chance);
        above(problems, "market.share_daily_trade_ratio", self.share_daily_trade_ratio, 0.0);
        unit_share(problems, "market.share_daily_trade_ratio", self.share_daily_trade_ratio);
        above(problems, "market.share_buy_cash_ratio", self.share_buy_cash_ratio, 0.0);
        unit_share(problems, "market.share_buy_cash_ratio", self.share_buy_cash_ratio);
        at_least(problems, "market.share_cash_reserve_days", self.share_cash_reserve_days, 0.0);
        at_least(problems, "market.share_cash_reserve_ratio", self.share_cash_reserve_ratio, 0.0);
        unit_share(problems, "market.share_cash_discount_ratio", self.share_cash_discount_ratio);
        at_least(problems, "market.share_take_profit_ratio", self.share_take_profit_ratio, 0.0);
        unit_share(problems, "market.no_trade_damp", self.no_trade_damp);
        at_least(problems, "market.core_weight", self.core_weight, 0.0);
        at_least(problems, "market.unmet_window_days", self.unmet_window_days, 1.0);
        at_least(problems, "market.price_memory_days", self.price_memory_days, 1.0);
        at_least(problems, "market.soft_age_days", self.soft_age_days, 1.0);
        above(problems, "market.soft_age_ref_days", self.soft_age_ref_days, 0.0);
        above(problems, "market.soft_age_min_scale", self.soft_age_min_scale, 0.0);
        at_least(problems, "market.soft_age_max_scale", self.soft_age_max_scale, self.soft_age_min_scale);
        unit_share(problems, "market.soft_age_sale_weight", self.soft_age_sale_weight);
        unit_share(problems, "market.soft_fall_share", self.soft_fall_share);
        at_least(problems, "market.price_stab_weight", self.price_stab_weight, 0.0);
        at_least(problems, "market.price_tick", self.price_tick, 0.0);
        if self.price_cap.is_finite() && self.price_cap > 1.0 {
            problems.push(format!(
                "market.price_cap must be <= 1, got {}",
                self.price_cap
            ));
        }
    }
}

/// Default for `deal.enabled`: whether trades meet on each agent's own bid
/// and ask instead of all at the market price.
pub const DEAL_ENABLED: bool = false;

/// Default for `deal.bid_start_max`: the highest a buyer's starting bid
/// differential is drawn, as a share of the market price.
pub const DEAL_BID_START_MAX: f64 = 0.10;

/// Default for `deal.ask_start_max`: the farthest below the market price a
/// seller's starting ask differential is drawn, as a share of it.
pub const DEAL_ASK_START_MAX: f64 = 0.10;

/// Default for `deal.wealth_bonus_rate`: bid share a pop adds per multiple of
/// the day's mean pop coin it holds past that mean.
pub const DEAL_WEALTH_BONUS_RATE: f64 = 0.01;

/// Default for `deal.wealth_bonus_max`: the most bid share the wealth bonus adds.
pub const DEAL_WEALTH_BONUS_MAX: f64 = 0.25;

/// Default for `deal.random_tries`: meetings a buyer draws at random before it
/// goes to the lowest ask.
pub const DEAL_RANDOM_TRIES: u32 = 2;

/// Default for `deal.pick_price_slope`: how fast a seller's draw weight falls
/// as its ask rises over the market price.
pub const DEAL_PICK_PRICE_SLOPE: f64 = 1.0;

/// Default for `deal.pick_price_floor`: the least price factor in a seller's
/// draw weight.
pub const DEAL_PICK_PRICE_FLOOR: f64 = 0.05;

/// Default for `deal.zero_sale_days`: days in a row a seller's offer of a good
/// sells nothing before its ask takes whole cuts. 5 is a firm's
/// `STARVE_DAYS`, the days it may fail to fund a run before it counts as
/// failing, so a seller that has sold nothing for a working week is treated as
/// being in a fire sale. 0 turns the rule off.
pub const DEAL_ZERO_SALE_DAYS: u32 = 5;

/// Default for `deal.labor_ask_floor`: the share of its break-even, its time at
/// its time price, a pop's ask for labor never goes under, through every cut.
pub const DEAL_LABOR_ASK_FLOOR: f64 = 0.9;

/// Default for `deal.step`: the share of the market price a differential
/// moves on one day's outcome.
pub const DEAL_STEP: f64 = 0.01;

/// Default for `deal.step_max`: the most a differential moves on one failed
/// meeting, as a share of the market price.
///
/// It is 7.5%, a step and a half past the 5% a price can rise in a day, so
/// a bid or ask can outrun the market price it hangs on.
pub const DEAL_STEP_MAX: f64 = 0.075;

/// Default for `deal.overbid_margin`: how far under its bid, as a share of
/// the market price, the ask of a meeting a buyer struck must be for the
/// buyer to count it overbid.
pub const DEAL_OVERBID_MARGIN: f64 = 0.05;

/// Default for `deal.overbid_step`: the share of the market price an overbid
/// buyer's bid differential falls by. It equals [`DEAL_STEP`], a small step
/// against the [`DEAL_STEP_MAX`] a failed meeting raises it by.
pub const DEAL_OVERBID_STEP: f64 = 0.01;

/// Default for `market.core_weight`: the whole sought-and-offered move.
pub const CORE_WEIGHT: f64 = 1.0;

/// Default for `deal.recenter_rate`: a quarter of each day's average trade
/// premium is moved into the core price each day, the value of the fh_0 run.
pub const DEAL_RECENTER_RATE: f64 = 0.25;

/// Default for `deal.band`: the hard cap on every bid and ask differential,
/// either side of 0.
pub const DEAL_BAND: f64 = 0.50;

/// Default for `deal.pull_rate`: share of the gap to the day's effective
/// trade price added to a price move.
pub const DEAL_PULL_RATE: f64 = 0.4;

/// Default for `deal.pull_cap`: the most the pull moves a price in a day, as a
/// share of it.
pub const DEAL_PULL_CAP: f64 = 0.10;

/// Default for `deal.realized_rate`: the weight a day's realized deal price
/// takes in a producer's recent paid and sale prices. A fifth makes it a
/// moving average over about ten days of deals.
pub const DEAL_REALIZED_RATE: f64 = 0.2;

/// Default for `deal.quote_margin`: the margin over break-even a producer
/// aims its ask at, before its personality leans it. 7.5% sits in the
/// middle of the 5-10% a producer wants to clear.
pub const DEAL_QUOTE_MARGIN: f64 = 0.075;

/// Default for `deal.taper_span`: how far over break-even, as a share of
/// it, an ask is still cut a whole step on an unsold day. Closer, the cut
/// tapers down to `deal.taper_floor` of a step.
pub const DEAL_TAPER_SPAN: f64 = 0.25;

/// Default for `deal.taper_floor`: the least share of a normal cut an ask
/// at or under break-even still takes, so a sale under cost stays possible.
pub const DEAL_TAPER_FLOOR: f64 = 0.2;

/// Default for `deal.min_wear`: the least share of a capital input's value
/// a run wears away, 1% a run. A good that does not rot still wears, so
/// lasting capital is never costed as free.
pub const DEAL_MIN_WEAR: f64 = 0.01;

/// Default for `deal.margin_window_days`: days in a row a line's realized
/// sale price sits under its break-even before the firm steps the line
/// down one run.
pub const DEAL_MARGIN_WINDOW_DAYS: u32 = 10;

/// Default for `deal.probe_step`: the share a producer's input bid falls on
/// a day it bought all it wanted, the mirror of a sold-out seller's
/// `deal.step` rise.
pub const DEAL_PROBE_STEP: f64 = 0.01;

/// Default for `deal.producer_pull`: the share of the gap to a producer's
/// own price aim a day's pressure moves a quote, held from `deal.step` to
/// `deal.step_max`.
pub const DEAL_PRODUCER_PULL: f64 = 0.25;

/// Default for `deal.fill_balance`: the recent fill share where a quote
/// neither pushes out nor pulls in. Under 85% filled it pushes toward a
/// trade; over it, it pulls back.
pub const DEAL_FILL_BALANCE: f64 = 0.85;

/// Default for `deal.fill_rate`: the weight a day's fill takes in the recent
/// fill share. 0.3 counts about the last three to five days, so a trader of
/// whole lots that fills now and then reads as part filled.
pub const DEAL_FILL_RATE: f64 = 0.3;

/// Default for `deal.fill_pull_max`: the most a fully filled quote moves away
/// from a trade in a day, an ask up and a bid down, to test the market. A
/// third of [`DEAL_STEP_MAX`].
pub const DEAL_FILL_PULL_MAX: f64 = 0.025;

/// Default for `deal.reserve_bid_rate`: the share a short input bid's raise
/// grows by per multiple of its firm's coin reserve the firm holds over it.
pub const DEAL_RESERVE_BID_RATE: f64 = 0.5;

/// Default for `deal.reserve_bid_max`: the most a short input bid's raise
/// grows by from coin over the reserve, as a share. 1 at most doubles it.
pub const DEAL_RESERVE_BID_MAX: f64 = 1.0;

/// Default for `deal.quote_pull_strength`: the most of its log distance a
/// quote far from the market price moves back toward it in a day.
pub const DEAL_QUOTE_PULL_STRENGTH: f64 = 0.5;

/// Default for `deal.quote_pull_scale`: the log distance at which the quote
/// pull reaches half its strength, `ln 2`, a quote twice or half the market
/// price.
pub const DEAL_QUOTE_PULL_SCALE: f64 = std::f64::consts::LN_2;

/// Deal acceptance: each agent's own bid and ask, and how they meet.
///
/// With `enabled` off every trade is at the market price, see
/// [`crate::game::market::Market::market_day`]. With it on a buyer meets a
/// seller only when its bid is at least the seller's ask, and they trade at
/// the midpoint, see [`crate::game::deal`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DealConfig {
    /// Whether trades meet on bids and asks. The default is [`DEAL_ENABLED`].
    pub enabled: bool,
    /// Highest starting bid differential. Must be `>= 0`.
    ///
    /// A buyer's first bid differential for a good is drawn from 0 to this.
    /// The default is [`DEAL_BID_START_MAX`].
    pub bid_start_max: f64,
    /// Farthest starting ask differential below 0. Must be `>= 0`.
    ///
    /// A seller's first ask differential for a good is drawn from minus this
    /// to 0. The default is [`DEAL_ASK_START_MAX`].
    pub ask_start_max: f64,
    /// Bid share a pop adds per multiple of the day's mean pop coin past
    /// that mean. Must be `>= 0`.
    ///
    /// A pop holding twice the mean adds this once. A pop at or under the
    /// mean adds nothing. Firms add nothing. The default is
    /// [`DEAL_WEALTH_BONUS_RATE`].
    pub wealth_bonus_rate: f64,
    /// Most bid share the wealth bonus adds. Must be `>= 0`. The default is
    /// [`DEAL_WEALTH_BONUS_MAX`].
    pub wealth_bonus_max: f64,
    /// Meetings a buyer draws at random before it goes to the lowest ask.
    ///
    /// A buyer whose bid is under the drawn seller's ask moves on to the
    /// next meeting. After this many misses it meets the lowest ask left,
    /// and a miss there leaves it priced out. 0 goes to the lowest ask at
    /// once. The default is [`DEAL_RANDOM_TRIES`].
    pub random_tries: u32,
    /// How fast a seller's draw weight falls as its ask rises over the
    /// market price. Must be `>= 0`.
    ///
    /// The price factor is `1 - pick_price_slope * (ask / price - 1)`, at
    /// least `pick_price_floor`. At 1 an ask at the market price weighs 1
    /// and one twice the market price weighs the floor. The default is
    /// [`DEAL_PICK_PRICE_SLOPE`].
    pub pick_price_slope: f64,
    /// Least price factor in a seller's draw weight. Must be above 0 and at
    /// most 1. The default is [`DEAL_PICK_PRICE_FLOOR`].
    pub pick_price_floor: f64,
    /// Share of the market price a differential moves on one day's
    /// outcome. Must be `>= 0`. The default is [`DEAL_STEP`].
    pub step: f64,
    /// Most a differential moves on one failed meeting, as a share of the
    /// market price. Must be `>= step`.
    ///
    /// A buyer refused by a seller raises its bid, and the seller lowers its
    /// ask, by `min(step_max, gap + step)`, `gap` being the ask less the bid as
    /// a share of the market price, so one raise is enough to clear a
    /// small gap with a step to spare. A buyer that found no seller raises its
    /// bid by `step_max` while its purse can pay the bid. A seller that lost a sale without a refusal, a
    /// sold-out seller and a buyer with no purse move one `step`. The default
    /// is [`DEAL_STEP_MAX`].
    pub step_max: f64,
    /// How far under its bid, as a share of the market price, the ask of a
    /// meeting a buyer struck must be for the buyer to lower its bid. Must
    /// be `>= 0`.
    ///
    /// The bid less the ask, over the market price. The buyer pays the
    /// midpoint, so a bid far over the ask overpays by half of the excess.
    /// This is the only thing that lowers a bid without a seller's refusal.
    /// The default is [`DEAL_OVERBID_MARGIN`].
    pub overbid_margin: f64,
    /// Share of the market price an overbid buyer's bid differential falls
    /// by, once on the day, whatever the excess. Must be `>= 0`. A buyer
    /// that also raised its bid the same day raises it and does not lower
    /// it. The default is [`DEAL_OVERBID_STEP`].
    pub overbid_step: f64,
    /// Share of each day's average trade premium moved into the core price.
    /// Must be from 0 to 1.
    ///
    /// Each day, per good with trades, the premium is the value the trades
    /// cleared at over the units times the day's core price, less 1. The core
    /// price is multiplied by `1 + recenter_rate * premium`, and every
    /// agent's bid and ask differential for the good is divided the same way,
    /// `d_new = (1 + d) / (1 + shift) - 1`, so no effective price
    /// `core * (1 + d)` jumps from the recentering. A day with no trade has no
    /// premium and does not recenter. 0 turns it off. See
    /// `Market::recenter` for the order within the day. Applies to every good
    /// the same way, labor included. The default is [`DEAL_RECENTER_RATE`].
    pub recenter_rate: f64,
    /// Hard cap on every bid and ask differential: each is held within
    /// `-band` to `+band` after every update, see
    /// [`crate::game::deal::clamp_diff`]. Must be above 0, and at least
    /// `bid_start_max` and `ask_start_max`. Universal: every good and every
    /// agent, labor included. The default is [`DEAL_BAND`].
    pub band: f64,
    /// Share of the gap from the price to the day's effective trade price
    /// added to the price move. Must be `>= 0`. The default is
    /// [`DEAL_PULL_RATE`].
    pub pull_rate: f64,
    /// Most the pull moves a price in a day, as a share of it. Must be
    /// `>= 0`. The default is [`DEAL_PULL_CAP`].
    pub pull_cap: f64,
    /// Weight a day's realized deal price takes in a producer's recent paid
    /// and sale prices, see [`crate::game::deal::fold_price`]. Must be above
    /// 0 and at most 1. The default is [`DEAL_REALIZED_RATE`].
    pub realized_rate: f64,
    /// Margin over break-even a producer aims its ask at, before its
    /// aggression leans it, see [`crate::game::deal::quote_margin`]. Must be
    /// `>= 0`. The default is [`DEAL_QUOTE_MARGIN`].
    pub quote_margin: f64,
    /// How far over break-even, as a share of it, an unsold ask still takes
    /// a whole cut, see [`crate::game::deal::ask_taper`]. Must be above 0. The
    /// default is [`DEAL_TAPER_SPAN`].
    pub taper_span: f64,
    /// Least share of a whole cut an ask at or under break-even takes. Must
    /// be above 0 and at most 1. The default is [`DEAL_TAPER_FLOOR`].
    pub taper_floor: f64,
    /// Least share of a capital input's value one run wears away, see
    /// [`crate::game::deal::wear_rate`]. Must be above 0 and at most 1. The
    /// default is [`DEAL_MIN_WEAR`].
    pub min_wear: f64,
    /// Days in a row a line's realized sale price sits under break-even
    /// before its firm steps it down one run. Must be above 0. The default
    /// is [`DEAL_MARGIN_WINDOW_DAYS`].
    pub margin_window_days: u32,
    /// Share a producer's input bid falls on a day it bought all it wanted.
    /// Must be `>= 0`. The default is [`DEAL_PROBE_STEP`].
    pub probe_step: f64,
    /// Share of the gap to a producer's own price aim a day's pressure moves
    /// a quote, see [`crate::game::deal::pressure_step`]. Must be `>= 0`. The
    /// default is [`DEAL_PRODUCER_PULL`].
    pub producer_pull: f64,
    /// Recent fill share where a quote neither pushes out nor pulls in, see
    /// [`crate::game::deal::fill_push`]. Must be above 0 and under 1. The
    /// default is [`DEAL_FILL_BALANCE`].
    pub fill_balance: f64,
    /// Weight a day's fill takes in the recent fill share, see
    /// [`crate::game::deal::fold_share`]. Must be above 0 and at most 1. The
    /// default is [`DEAL_FILL_RATE`].
    pub fill_rate: f64,
    /// Most a fully filled quote moves away from a trade in a day, see
    /// [`crate::game::deal::fill_pull`]. Must be `>= 0`. The default is
    /// [`DEAL_FILL_PULL_MAX`].
    pub fill_pull_max: f64,
    /// Share a firm's short input bid raise grows by per multiple of its coin
    /// reserve it holds over it, see [`crate::game::deal::reserve_boost`].
    /// Must be `>= 0`. The default is [`DEAL_RESERVE_BID_RATE`].
    pub reserve_bid_rate: f64,
    /// Most that raise grows by, as a share. Must be `>= 0`. 0 turns it off.
    /// The default is [`DEAL_RESERVE_BID_MAX`].
    pub reserve_bid_max: f64,
    /// Days in a row a seller's posted offer of a good sells nothing before
    /// its ask is treated as a fire sale: the day's cut is the whole cut, with
    /// no `deal.taper_floor` share and no producer bounce. Any sale ends the
    /// run. A day with no offer of the good neither adds to it nor ends it.
    /// Applies to every seller, pops and firms alike. 0 turns the rule off.
    /// The default is [`DEAL_ZERO_SALE_DAYS`].
    pub zero_sale_days: u32,
    /// Share of its break-even a pop's ask for labor never goes under. Must
    /// be `>= 0`; 0 sets no floor.
    ///
    /// A pop's break-even for labor is its time at its time price, see
    /// [`crate::game::market::break_even`]. The floor holds through every cut
    /// of the ask: the fill push, a fire sale, a run of days with no sale, and
    /// the pull toward the market price. A pop whose labor does not sell at
    /// the floor works fewer steps of it instead, see
    /// [`crate::game::pop::Pop::planning`]. The default is
    /// [`DEAL_LABOR_ASK_FLOOR`].
    pub labor_ask_floor: f64,
    /// Most of its log distance a quote far from the market price moves
    /// back in a day, see [`crate::game::deal::market_pull`]. Must be from 0
    /// to 1. 0 turns the pull off. The default is
    /// [`DEAL_QUOTE_PULL_STRENGTH`].
    pub quote_pull_strength: f64,
    /// Log distance at which the quote pull reaches half its strength. Must
    /// be above 0. The default is [`DEAL_QUOTE_PULL_SCALE`].
    pub quote_pull_scale: f64,
}

impl Default for DealConfig {
    /// # Default
    ///
    /// Each key is its `DEAL_` constant.
    fn default() -> Self {
        Self {
            enabled: DEAL_ENABLED,
            bid_start_max: DEAL_BID_START_MAX,
            ask_start_max: DEAL_ASK_START_MAX,
            wealth_bonus_rate: DEAL_WEALTH_BONUS_RATE,
            wealth_bonus_max: DEAL_WEALTH_BONUS_MAX,
            random_tries: DEAL_RANDOM_TRIES,
            zero_sale_days: DEAL_ZERO_SALE_DAYS,
            labor_ask_floor: DEAL_LABOR_ASK_FLOOR,
            pick_price_slope: DEAL_PICK_PRICE_SLOPE,
            pick_price_floor: DEAL_PICK_PRICE_FLOOR,
            step: DEAL_STEP,
            step_max: DEAL_STEP_MAX,
            overbid_margin: DEAL_OVERBID_MARGIN,
            overbid_step: DEAL_OVERBID_STEP,
            recenter_rate: DEAL_RECENTER_RATE,
            band: DEAL_BAND,
            pull_rate: DEAL_PULL_RATE,
            pull_cap: DEAL_PULL_CAP,
            realized_rate: DEAL_REALIZED_RATE,
            quote_margin: DEAL_QUOTE_MARGIN,
            taper_span: DEAL_TAPER_SPAN,
            taper_floor: DEAL_TAPER_FLOOR,
            min_wear: DEAL_MIN_WEAR,
            margin_window_days: DEAL_MARGIN_WINDOW_DAYS,
            probe_step: DEAL_PROBE_STEP,
            producer_pull: DEAL_PRODUCER_PULL,
            fill_balance: DEAL_FILL_BALANCE,
            fill_rate: DEAL_FILL_RATE,
            fill_pull_max: DEAL_FILL_PULL_MAX,
            reserve_bid_rate: DEAL_RESERVE_BID_RATE,
            reserve_bid_max: DEAL_RESERVE_BID_MAX,
            quote_pull_strength: DEAL_QUOTE_PULL_STRENGTH,
            quote_pull_scale: DEAL_QUOTE_PULL_SCALE,
        }
    }
}

impl DealConfig {
    /// # Validate
    ///
    /// Appends a problem when `bid_start_max`, `ask_start_max`,
    /// `wealth_bonus_rate`, `wealth_bonus_max`, `pick_price_slope`, `step`,
    /// `overbid_margin`, `overbid_step`, `pull_rate` or
    /// `pull_cap` is not finite or is below 0, when `pick_price_floor` is
    /// not above 0 or is over 1, when `step_max` is not finite or is under
    /// `step`, when `recenter_rate` is not from 0 to 1,
    /// when `band` is not above 0, or when `bid_start_max` or
    /// `ask_start_max` is over `band`. The producer keys fail when
    /// `quote_margin`, `probe_step` or `producer_pull` is below 0, when
    /// `taper_span` is not above 0, when `realized_rate`, `taper_floor` or
    /// `min_wear` is not above 0 or is over 1, or when `margin_window_days`
    /// is 0. The pull and fill keys fail when `fill_balance` is not above 0
    /// and under 1, when `fill_rate` is not above 0 or is over 1, when
    /// `fill_pull_max`, `reserve_bid_rate` or `reserve_bid_max` is below 0,
    /// when `quote_pull_strength` is not from 0 to 1, or when
    /// `quote_pull_scale` is not above 0.
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        at_least(problems, "deal.bid_start_max", self.bid_start_max, 0.0);
        at_least(problems, "deal.labor_ask_floor", self.labor_ask_floor, 0.0);
        at_least(problems, "deal.ask_start_max", self.ask_start_max, 0.0);
        at_least(problems, "deal.wealth_bonus_rate", self.wealth_bonus_rate, 0.0);
        at_least(problems, "deal.wealth_bonus_max", self.wealth_bonus_max, 0.0);
        at_least(problems, "deal.pick_price_slope", self.pick_price_slope, 0.0);
        above(problems, "deal.pick_price_floor", self.pick_price_floor, 0.0);
        if self.pick_price_floor.is_finite() && self.pick_price_floor > 1.0 {
            problems.push(format!("deal.pick_price_floor must be <= 1, got {}", self.pick_price_floor));
        }
        at_least(problems, "deal.step", self.step, 0.0);
        at_least(problems, "deal.step_max", self.step_max, self.step.max(0.0));
        at_least(problems, "deal.overbid_margin", self.overbid_margin, 0.0);
        at_least(problems, "deal.overbid_step", self.overbid_step, 0.0);
        unit_share(problems, "deal.recenter_rate", self.recenter_rate);
        above(problems, "deal.band", self.band, 0.0);
        for (name, start) in [("deal.bid_start_max", self.bid_start_max), ("deal.ask_start_max", self.ask_start_max)] {
            if start.is_finite() && self.band.is_finite() && start > self.band {
                problems.push(format!("{name} must be <= deal.band, got {start}"));
            }
        }
        at_least(problems, "deal.pull_rate", self.pull_rate, 0.0);
        at_least(problems, "deal.pull_cap", self.pull_cap, 0.0);
        for (name, share) in
            [("deal.realized_rate", self.realized_rate), ("deal.taper_floor", self.taper_floor), ("deal.min_wear", self.min_wear)]
        {
            above(problems, name, share, 0.0);
            if share.is_finite() && share > 1.0 {
                problems.push(format!("{name} must be <= 1, got {share}"));
            }
        }
        at_least(problems, "deal.quote_margin", self.quote_margin, 0.0);
        above(problems, "deal.taper_span", self.taper_span, 0.0);
        if self.margin_window_days == 0 {
            problems.push("deal.margin_window_days must be > 0, got 0".to_string());
        }
        at_least(problems, "deal.probe_step", self.probe_step, 0.0);
        at_least(problems, "deal.producer_pull", self.producer_pull, 0.0);
        above(problems, "deal.fill_balance", self.fill_balance, 0.0);
        if self.fill_balance.is_finite() && self.fill_balance >= 1.0 {
            problems.push(format!("deal.fill_balance must be < 1, got {}", self.fill_balance));
        }
        above(problems, "deal.fill_rate", self.fill_rate, 0.0);
        if self.fill_rate.is_finite() && self.fill_rate > 1.0 {
            problems.push(format!("deal.fill_rate must be <= 1, got {}", self.fill_rate));
        }
        at_least(problems, "deal.fill_pull_max", self.fill_pull_max, 0.0);
        at_least(problems, "deal.reserve_bid_rate", self.reserve_bid_rate, 0.0);
        at_least(problems, "deal.reserve_bid_max", self.reserve_bid_max, 0.0);
        unit_share(problems, "deal.quote_pull_strength", self.quote_pull_strength);
        above(problems, "deal.quote_pull_scale", self.quote_pull_scale, 0.0);
    }
}

/// Share under the current good's cost a bucket member must reach before a
/// slot switches to it, see [`ProcessConfig::bucket_switch_margin`].
pub const BUCKET_SWITCH_MARGIN: f64 = 0.1;

/// Units past its supply a cheaper bucket member is asked for a day, see
/// [`ProcessConfig::bucket_probe_units`].
pub const BUCKET_PROBE_UNITS: f64 = 3.0;

/// Share of its supply a cheaper bucket member is asked for on top, see
/// [`ProcessConfig::bucket_probe_share`].
pub const BUCKET_PROBE_SHARE: f64 = 0.1;

/// Process input tunables.
///
/// Which [`InputType`] slots may be buckets of goods is a world rule set
/// here, not a hard rule in code, see
/// [`crate::game::process::ProcessInput::bucket`]. By default capital and
/// factor slots may be buckets, since they are used and not spent.
/// Destroyed and consumed slots may not, so a recipe's mass stays what its
/// data says. [`crate::game::factuals::Factuals::check_buckets`] holds
/// loaded processes to it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProcessConfig {
    /// A capital slot may list a bucket. Default true.
    pub bucket_capital: bool,
    /// A factor slot may list a bucket. Default true.
    pub bucket_factor: bool,
    /// A consumed slot may list a bucket. Default false. Not supported yet:
    /// firm line sharing, own supply and the margin check read only a slot's
    /// current good, so leave it off.
    pub bucket_consumed: bool,
    /// A destroyed slot may list a bucket. Default false. Not supported yet,
    /// see [`Self::bucket_consumed`].
    pub bucket_destroyed: bool,
    /// Share under the current good's cost per unit a member must reach
    /// before a bucket slot seeks it instead, see
    /// [`crate::game::process::ProcessInput::pick_member`]. Must be in
    /// `[0, 1)`.
    pub bucket_switch_margin: f64,
    /// Units past its supply a member cheaper than a slot's current good is
    /// asked for a day, a few households' worth, so a member no one sells
    /// yet is still sought, see
    /// [`crate::game::factuals::Factuals::pick_bucket_goods`]. Must be
    /// `>= 0`.
    pub bucket_probe_units: f64,
    /// Share of its supply a cheaper member is asked for on top of that
    /// supply, so its ask can grow as makers follow. Must be `>= 0`.
    pub bucket_probe_share: f64,
}

impl Default for ProcessConfig {
    /// # Default
    ///
    /// Buckets on capital and factor slots only, a switch margin of
    /// [`BUCKET_SWITCH_MARGIN`], and probes of [`BUCKET_PROBE_UNITS`] and
    /// [`BUCKET_PROBE_SHARE`].
    fn default() -> Self {
        Self {
            bucket_capital: true,
            bucket_factor: true,
            bucket_consumed: false,
            bucket_destroyed: false,
            bucket_switch_margin: BUCKET_SWITCH_MARGIN,
            bucket_probe_units: BUCKET_PROBE_UNITS,
            bucket_probe_share: BUCKET_PROBE_SHARE,
        }
    }
}

impl ProcessConfig {
    /// # Allows Bucket
    ///
    /// Whether a slot of `kind` may list a bucket of goods. Returns the
    /// flag for that kind.
    pub fn allows_bucket(&self, kind: &InputType) -> bool {
        match kind {
            InputType::Capital => self.bucket_capital,
            InputType::Factor => self.bucket_factor,
            InputType::Consumed => self.bucket_consumed,
            InputType::Destroyed => self.bucket_destroyed,
        }
    }

    /// # Validate
    ///
    /// Appends a problem when `bucket_switch_margin` is not finite or
    /// not in `[0, 1)`, or a probe is not finite or under 0.
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        let margin = self.bucket_switch_margin;
        if !(margin.is_finite() && (0.0..1.0).contains(&margin)) {
            problems.push(format!("process.bucket_switch_margin must be in [0, 1), got {margin}"));
        }
        for (name, value) in [("process.bucket_probe_units", self.bucket_probe_units), ("process.bucket_probe_share", self.bucket_probe_share)] {
            if !(value.is_finite() && value >= 0.0) {
                problems.push(format!("{name} must be finite and >= 0, got {value}"));
            }
        }
    }
}

/// Days a tech one firm knows takes to spread to its market.
pub const TECH_SPREAD_DAYS: f64 = 1000.0;

/// Experience one pop craft run gives its market, against 1 for a firm run.
pub const POP_EXPERIENCE_RATE: f64 = 0.001;

/// Technology tunables, see [`crate::game::techtree::TechTree`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TechConfig {
    /// Days a tech one firm knows takes to reach its market. Each firm
    /// that knows it adds `1 / spread_days` of progress a day, see
    /// [`crate::game::techtree::TechTree::spread_day`]. Must be finite and
    /// `> 0`.
    pub spread_days: f64,
    /// Experience one completed pop craft run gives the market's tech,
    /// where a firm's run gives its firm 1. Pops' runs pool over the whole
    /// market, so this keeps them a slow background to firm learning, see
    /// [`crate::playstate::PlayState::learn_by_experience`]. Must be finite
    /// and `>= 0`. 0 stops pops teaching.
    pub pop_experience_rate: f64,
}

impl Default for TechConfig {
    /// # Default
    ///
    /// [`TECH_SPREAD_DAYS`] is 1000, and [`POP_EXPERIENCE_RATE`] is 0.001.
    fn default() -> Self {
        Self { spread_days: TECH_SPREAD_DAYS, pop_experience_rate: POP_EXPERIENCE_RATE }
    }
}

impl TechConfig {
    /// # Validate
    ///
    /// Appends a problem when `spread_days` is not finite or not above 0,
    /// or `pop_experience_rate` is not finite or under 0.
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        let days = self.spread_days;
        if !(days.is_finite() && days > 0.0) {
            problems.push(format!("tech.spread_days must be finite and > 0, got {days}"));
        }
        let rate = self.pop_experience_rate;
        if !(rate.is_finite() && rate >= 0.0) {
            problems.push(format!("tech.pop_experience_rate must be finite and >= 0, got {rate}"));
        }
    }
}

/// Default [`ReligionConfig::reconsider_chance`].
pub const RELIGION_RECONSIDER_CHANCE: f64 = 0.01;

/// Religion tunables, see [`crate::game::religion`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReligionConfig {
    /// Chance each day that a listed pop reconsiders its religion, before
    /// its culture's [`crate::game::culture::Culture::assimilation`] scales
    /// it. A pop that reconsiders draws a religion by attraction, see
    /// [`crate::playstate::PlayState::drift_religions`]. `0..=1`. `0`
    /// stops every conversion.
    pub reconsider_chance: f64,
}

impl Default for ReligionConfig {
    /// # Default
    ///
    /// [`RELIGION_RECONSIDER_CHANCE`] is 0.01.
    fn default() -> Self {
        Self { reconsider_chance: RELIGION_RECONSIDER_CHANCE }
    }
}

impl ReligionConfig {
    /// # Validate
    ///
    /// Appends a problem when `reconsider_chance` is not finite or not in
    /// `0..=1`.
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        let chance = self.reconsider_chance;
        if !(chance.is_finite() && (0.0..=1.0).contains(&chance)) {
            problems.push(format!("religion.reconsider_chance must be in 0..=1, got {chance}"));
        }
    }
}

/// Who goes first in a market day. Empty until that order is redesigned.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct MarketPriorityConfig {}

/// Time created for one unit of household labor at day start.
pub const TIME_PER_LABOR: f64 = 16.0;

/// Labor tunables.
///
/// `time_per_labor` is the morning time grant. The share of time a pop may
/// sell lives on species, culture, stratum, and religion, not here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LaborConfig {
    /// Time created per unit of household labor at day start. Must be `> 0`.
    pub time_per_labor: f64,
}

impl Default for LaborConfig {
    /// # Default
    ///
    /// [`TIME_PER_LABOR`] is 16.
    fn default() -> Self {
        Self {
            time_per_labor: TIME_PER_LABOR,
        }
    }
}

impl LaborConfig {
    /// # Validate
    ///
    /// Appends a problem when `time_per_labor` is not finite or not above 0.
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        above(problems, "labor.time_per_labor", self.time_per_labor, 0.0);
    }
}
