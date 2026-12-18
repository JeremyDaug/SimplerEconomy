//! Pop tunables.
//!
//! Split from config.rs.

use super::*;

pub struct PopConfig {
    /// Years in childhood before aging into adulthood. Must be `> 0`.
    pub childhood_years: f64,
    /// Years in adulthood before aging into elderhood. Must be `> 0`.
    pub adulthood_years: f64,
    /// Female fraction of live births. `0` is all male and `1` is all female.
    ///
    /// Must be from 0 to 1.
    pub child_sex_ratio: f64,
    /// Share of the partnership gap closed in one year. Must be from 0 to 1.
    pub partnership_trend: f64,
    /// Turns in one year. Must be `>= 1`.
    ///
    /// [`crate::game::household::Household::update`] divides the annual
    /// stock rates by this. The default is [`TURNS_PER_YEAR`].
    pub turn_length: f64,
    /// Divisor for a desire's implicit minimum and cap. Must be `0` or at least `1`.
    ///
    /// [`crate::game::desire::Desire::implicit_minimum`] reads this value.
    /// The default is [`DESIRE_SHARE_MINIMUM_DIVISOR`].
    pub desire_share_minimum_divisor: f64,
    /// Lowest desire tier whose desires take the implicit minimum and cap.
    ///
    /// Desires in a lower tier split among their goods by price alone, as
    /// if the divisor were `0`. The default is [`DESIRE_SHARE_MINIMUM_TIER`],
    /// so basic desires take any mix of their goods.
    pub desire_share_minimum_tier: usize,
    /// Whether a desire with several goods splits each level among them by
    /// price.
    ///
    /// When true, each good aims at a share in inverse proportion to its
    /// cost per satisfaction, held between its minimum and cap. When false,
    /// the cheapest good aims at its cap and the others at their minimums.
    /// The default is [`DESIRE_SHARE_BY_PRICE`].
    pub desire_share_by_price: bool,
    /// Whether a used desire good, such as a hut or a tool, is costed by
    /// the share of it a day wears away instead of its full price.
    ///
    /// When true, a used target's cost per satisfaction is its price times
    /// [`crate::game::deal::wear_rate`] of its working decay, at least
    /// `deal.min_wear`, over its efficiency, the way a capital member of a
    /// process bucket is costed, see
    /// [`crate::game::process::ProcessInput::unit_cost`]. A longer lasting
    /// good then ranks ahead. When false, every target costs its price over
    /// its efficiency. The default is [`DESIRE_USE_WEAR`].
    pub desire_use_wear: bool,
    /// Days of basic desires each pop holds in the principal currency on
    /// the first day. Must be `>= 0`.
    ///
    /// [`crate::playstate::PlayState::advance_turn`] tops each pop up to
    /// this. The default is [`STARTING_COIN_DAYS`].
    pub starting_coin_days: f64,
    /// Days of offers a pop looks back over before it changes how much it
    /// offers. Must be `>= 1`.
    ///
    /// [`crate::game::pop::Pop::review_offers`] reads this and the other
    /// offer keys. The default is [`OFFER_WINDOW_DAYS`].
    pub offer_window_days: u32,
    /// Share of what it offered over the window a pop must sell to keep
    /// offering all of it. Must be from 0 to 1.
    ///
    /// The default is [`OFFER_SOLD_SHARE`].
    pub offer_sold_share: f64,
    /// Factor the offer share is multiplied by after a window that sold too
    /// little. Must be above 0 and at most 1.
    ///
    /// The default is [`OFFER_CUT`].
    pub offer_cut: f64,
    /// Lowest offer share. Must be above 0 and at most 1.
    ///
    /// The default is [`OFFER_SCALE_MIN`].
    pub offer_scale_min: f64,
    /// Days of a job line's output and sales a pop looks back over before
    /// it judges the line. Must be `>= 1`.
    ///
    /// [`crate::game::pop::Pop::planning`] reads this and the other craft
    /// keys. The default is [`CRAFT_WINDOW_DAYS`].
    pub craft_window_days: u32,
    /// Share of a line's output the pop must sell over the window, or the
    /// line is cut. Must be from 0 to 1.
    ///
    /// The default is [`CRAFT_SOLD_SHARE`].
    pub craft_sold_share: f64,
    /// Share of its time steps a line loses after a window that sold too
    /// little. Must be from 0 to 1.
    ///
    /// The default is [`CRAFT_CUT`].
    pub craft_cut: f64,
    /// Weight on the unsold share of a line's output over the window when
    /// it is cut. The cut is the larger of `craft_cut` and this times the
    /// share that did not sell, so at 1 the line keeps the share that
    /// sold. Must be from 0 to 1, and 0 cuts by `craft_cut` alone.
    ///
    /// The default is [`CRAFT_UNSOLD_CUT`].
    pub craft_unsold_cut: f64,
    /// Share of a line's output sold over the window that lets it grow a
    /// step. Must be from 0 to 1.
    ///
    /// The default is [`CRAFT_RECOVER_SHARE`].
    pub craft_recover_share: f64,
    /// Fewest time steps a sales cut leaves on a line of a pop that holds
    /// a firm share. Other pops move cut time to subsistence, so a cut can
    /// take their line to 0.
    ///
    /// The default is [`CRAFT_MIN_STEPS`].
    pub craft_min_steps: u32,
    /// How much of a labor good's recent demand its keeper's floor covers.
    /// Must be `>= 0`.
    ///
    /// A pop marked to keep a labor line never steps it under the steps that
    /// make this many times the units a day buyers recently sought of that
    /// labor, at least one step, and never under that floor past its
    /// household floor. The default is [`POP_KEEPER_SOUGHT_SHARE`].
    pub keeper_sought_share: f64,
    /// Share of the morning grant one planning step moves. Desire and haul
    /// holds keep one step beyond yesterday's use, and job lines run whole
    /// steps. Must be above 0 and at most 1.
    ///
    /// The default is [`PLAN_STEP_SHARE`].
    pub plan_step_share: f64,
    /// Most steps a job line moves in one day. A line voting to grow or
    /// shrink moves as many steps as bring its output to what it sold,
    /// plus its share of the unmet bids when it grows, from 1 up to this.
    /// Must be at least 1.
    ///
    /// The default is [`PLAN_MAX_STEPS`].
    pub plan_max_steps: u32,
    /// Most another good of a desire may cost per satisfaction, as a share
    /// of a held good's cost, for the pop to sell the held good and buy the
    /// other. Must be from 0 to 1. 0 never swaps.
    ///
    /// [`crate::game::pop::Pop::split_priced_goods`] reads this. The
    /// default is [`SWAP_PRICE_SHARE`].
    pub swap_price_share: f64,
    /// Days of a desire's need held in stock at which subsistence stops
    /// making goods for that desire. Must be `>= 0`. 0 never idles.
    ///
    /// [`crate::game::pop::Pop::run_subsistence`] reads this. The default
    /// is [`SUBSISTENCE_STOCK_DAYS`].
    pub subsistence_stock_days: f64,
    /// How far a pop short of its savings turns from making goods above the
    /// basic tier for itself toward earning coin. Must be from 0 to 1. 0
    /// turns nothing.
    ///
    /// [`crate::game::pop::Pop::coin_hunger`] gives a pop's hunger, from 0
    /// to 1. The own-use value of a good above the basic tier, when a pop
    /// weighs subsistence and crafts against work, is scaled by
    /// `1 - coin_hunger * hunger`. The default is [`COIN_HUNGER`].
    pub coin_hunger: f64,
    /// Days in a row a good must trade for subsistence to value it at its
    /// market price. Before that it is valued at the lower of its price and
    /// its cost to make by subsistence.
    ///
    /// [`crate::game::pop::good_value`] reads this. The default is
    /// [`SUBSISTENCE_TRADE_DAYS`].
    pub subsistence_trade_days: u32,
    /// Share of a line's profit per time that another line must stay under
    /// for the pop to move a step of time from it to the other line. Must be
    /// from 0 to 1. 0 never switches.
    ///
    /// [`crate::game::pop::Pop::planning`] reads this. The default is
    /// [`SWITCH_SHARE`].
    pub switch_share: f64,
    /// Days of basic savings a pop adds after each luxury level past the
    /// first. Must be `>= 0`.
    ///
    /// The shop in [`crate::game::pop`] reads this. The default is
    /// [`LUXURY_SAVE_STEP_DAYS`].
    pub luxury_save_step_days: f64,
    /// Days of basic savings a pop that holds a firm share adds after each
    /// luxury level past the first, so owners spend more of what their
    /// firms pay them. Must be `>= 0`.
    ///
    /// The default is [`OWNER_LUXURY_SAVE_STEP_DAYS`].
    pub owner_luxury_save_step_days: f64,
    /// Share of a pop's households that split off at once to work a labor
    /// line, at least one. Must be from 0 to 1. 0 never splits.
    ///
    /// [`crate::playstate::PlayState::advance_turn`] splits pops. The
    /// default is [`LABOR_SPLIT_SHARE`].
    pub labor_split_share: f64,
    /// Days a pop waits after a labor split before it may split again.
    ///
    /// The default is [`LABOR_SPLIT_WAIT_DAYS`].
    pub labor_split_wait_days: u32,
    /// Fewest households a pop holds to split any off, for labor or to
    /// found a firm. A pop under it never splits, and a refounding owner
    /// that splits nothing off is not held to it. Must be `>= 0`.
    ///
    /// [`crate::playstate::PlayState::advance_turn`] reads this for both
    /// splits. The default is [`POP_SPLIT_MIN_HOUSEHOLDS`].
    pub split_min_households: f64,
    /// Days in a row a labor good must trade before a pop splits off to
    /// work it, so the split follows a real price, when the labor pays just
    /// what the pop's best other use of time pays. A labor that pays more
    /// needs these days times the square of that other pay over the
    /// labor's, so a large gain splits sooner.
    ///
    /// [`crate::game::pop::Pop::labor_to_split_for`] reads this. The
    /// default is [`LABOR_TRADE_DAYS`].
    pub labor_trade_days: u32,
    /// Fewest days in a row a labor good must trade before a pop splits
    /// off to work it, however much it pays.
    ///
    /// [`crate::game::pop::Pop::labor_to_split_for`] reads this. The
    /// default is [`LABOR_TRADE_MIN_DAYS`].
    pub labor_trade_min_days: u32,
    /// Weight of the newest day in each craft line's sell-through, the
    /// share of what it made that sold. Must be above 0 and at most 1.
    ///
    /// [`crate::game::pop::Pop::planning`] keeps it. The default is
    /// [`CRAFT_SALES_WEIGHT`].
    pub craft_sales_weight: f64,
    /// Pops that may split off to one labor process in a day. Once a labor
    /// has that many, later pops that day take their next best labor, so
    /// pops that see the same prices do not all pour into one labor. 0
    /// sets no limit.
    ///
    /// The default is [`LABOR_SPLITS_PER_DAY`].
    pub labor_splits_per_day: u32,
    /// Days in a row the craft of a pop that also works labor may finish
    /// no runs before it counts as dying. A pop with a dying craft gives it
    /// up for a more successful craft beside the same labor, or for that
    /// labor alone. 0 never counts a craft as dying.
    ///
    /// The default is [`CRAFT_DYING_DAYS`].
    pub craft_dying_days: u32,
    /// Days of revenue and input cost the craft of a pop that also works
    /// labor is judged over. Once it has run that many days beside the
    /// labor and its revenue over them is below its input cost, it is
    /// dying. 0 never judges a craft by its losses.
    ///
    /// The default is [`CRAFT_LOSS_DAYS`].
    pub craft_loss_days: u32,
}

impl Default for PopConfig {
    /// # Default
    ///
    /// Childhood is 20 years, adulthood is 40, births are half female, and
    /// the partnership step closes 0.13 of the gap in one year. One turn is
    /// one day, so a year is [`TURNS_PER_YEAR`] turns. The desire share minimum divisor is
    /// [`DESIRE_SHARE_MINIMUM_DIVISOR`] from tier
    /// [`DESIRE_SHARE_MINIMUM_TIER`]. Pops start with
    /// [`STARTING_COIN_DAYS`] of basic desires in coin. The offer keys are
    /// [`OFFER_WINDOW_DAYS`], [`OFFER_SOLD_SHARE`], [`OFFER_CUT`], and
    /// [`OFFER_SCALE_MIN`]. The craft keys are [`CRAFT_WINDOW_DAYS`],
    /// [`CRAFT_SOLD_SHARE`], [`CRAFT_CUT`], [`CRAFT_UNSOLD_CUT`],
    /// [`CRAFT_RECOVER_SHARE`], and
    /// [`CRAFT_MIN_STEPS`]. The plan keys are [`PLAN_STEP_SHARE`] and
    /// [`PLAN_MAX_STEPS`]. Subsistence idles at [`SUBSISTENCE_STOCK_DAYS`]
    /// of stock and takes market prices after [`SUBSISTENCE_TRADE_DAYS`]
    /// days of trade. The swap share is [`SWAP_PRICE_SHARE`] and the switch share is
    /// [`SWITCH_SHARE`]. The luxury save steps are
    /// [`LUXURY_SAVE_STEP_DAYS`] and [`OWNER_LUXURY_SAVE_STEP_DAYS`]. The
    /// labor split keys are [`LABOR_SPLIT_SHARE`],
    /// [`LABOR_SPLIT_WAIT_DAYS`], [`LABOR_TRADE_DAYS`],
    /// [`LABOR_TRADE_MIN_DAYS`], and [`LABOR_SPLITS_PER_DAY`]. A pop splits
    /// only at [`POP_SPLIT_MIN_HOUSEHOLDS`] households. A craft's
    /// sell-through weighs the newest day at [`CRAFT_SALES_WEIGHT`]. A
    /// craft is dying after [`CRAFT_DYING_DAYS`] idle days, or at a loss
    /// over [`CRAFT_LOSS_DAYS`].
    fn default() -> Self {
        Self {
            childhood_years: 20.0,
            adulthood_years: 40.0,
            child_sex_ratio: 0.5,
            partnership_trend: 0.13,
            turn_length: TURNS_PER_YEAR,
            desire_share_minimum_divisor: DESIRE_SHARE_MINIMUM_DIVISOR,
            desire_share_minimum_tier: DESIRE_SHARE_MINIMUM_TIER,
            desire_share_by_price: DESIRE_SHARE_BY_PRICE,
            desire_use_wear: DESIRE_USE_WEAR,
            starting_coin_days: STARTING_COIN_DAYS,
            offer_window_days: OFFER_WINDOW_DAYS,
            offer_sold_share: OFFER_SOLD_SHARE,
            offer_cut: OFFER_CUT,
            offer_scale_min: OFFER_SCALE_MIN,
            craft_window_days: CRAFT_WINDOW_DAYS,
            craft_sold_share: CRAFT_SOLD_SHARE,
            craft_cut: CRAFT_CUT,
            craft_unsold_cut: CRAFT_UNSOLD_CUT,
            craft_recover_share: CRAFT_RECOVER_SHARE,
            craft_min_steps: CRAFT_MIN_STEPS,
            keeper_sought_share: POP_KEEPER_SOUGHT_SHARE,
            plan_step_share: PLAN_STEP_SHARE,
            plan_max_steps: PLAN_MAX_STEPS,
            swap_price_share: SWAP_PRICE_SHARE,
            subsistence_stock_days: SUBSISTENCE_STOCK_DAYS,
            coin_hunger: COIN_HUNGER,
            subsistence_trade_days: SUBSISTENCE_TRADE_DAYS,
            switch_share: SWITCH_SHARE,
            luxury_save_step_days: LUXURY_SAVE_STEP_DAYS,
            owner_luxury_save_step_days: OWNER_LUXURY_SAVE_STEP_DAYS,
            labor_split_share: LABOR_SPLIT_SHARE,
            labor_split_wait_days: LABOR_SPLIT_WAIT_DAYS,
            split_min_households: POP_SPLIT_MIN_HOUSEHOLDS,
            labor_trade_days: LABOR_TRADE_DAYS,
            labor_trade_min_days: LABOR_TRADE_MIN_DAYS,
            craft_sales_weight: CRAFT_SALES_WEIGHT,
            labor_splits_per_day: LABOR_SPLITS_PER_DAY,
            craft_dying_days: CRAFT_DYING_DAYS,
            craft_loss_days: CRAFT_LOSS_DAYS,
        }
    }
}

impl PopConfig {
    /// # Validate
    ///
    /// Appends a problem when an age length is not finite or not above 0, when a share is outside 0 to 1, when
    /// `turn_length` is not finite or below 1, when the desire share
    /// minimum divisor is not 0 and not at least 1, when
    /// `starting_coin_days`, `subsistence_stock_days` or a luxury save step is not finite or below 0, when
    /// `offer_window_days` or `craft_window_days` is 0, when `offer_cut`
    /// or `offer_scale_min` is not above 0 and at most 1, when
    /// `plan_step_share` is not above 0 and at most 1, when
    /// `plan_max_steps` is 0, when a craft share, `swap_price_share`, `coin_hunger`,
    /// `switch_share` or `labor_split_share` is outside 0 to 1, when
    /// `split_min_households` is not finite or below 0, or when
    /// `craft_sales_weight` is not above 0 and at most 1.
    fn validate(&self, problems: &mut Vec<String>) {
        above(problems, "pop.childhood_years", self.childhood_years, 0.0);
        at_least(problems, "pop.keeper_sought_share", self.keeper_sought_share, 0.0);
        above(problems, "pop.adulthood_years", self.adulthood_years, 0.0);
        unit_share(problems, "pop.child_sex_ratio", self.child_sex_ratio);
        unit_share(problems, "pop.partnership_trend", self.partnership_trend);
        at_least(problems, "pop.turn_length", self.turn_length, 1.0);
        zero_or_at_least(
            problems,
            "pop.desire_share_minimum_divisor",
            self.desire_share_minimum_divisor,
            1.0,
        );
        at_least(problems, "pop.starting_coin_days", self.starting_coin_days, 0.0);
        at_least(problems, "pop.subsistence_stock_days", self.subsistence_stock_days, 0.0);
        unit_share(problems, "pop.coin_hunger", self.coin_hunger);
        at_least(problems, "pop.luxury_save_step_days", self.luxury_save_step_days, 0.0);
        at_least(
            problems,
            "pop.owner_luxury_save_step_days",
            self.owner_luxury_save_step_days,
            0.0,
        );
        if self.offer_window_days == 0 {
            problems.push("pop.offer_window_days must be at least 1".to_string());
        }
        unit_share(problems, "pop.offer_sold_share", self.offer_sold_share);
        if self.craft_window_days == 0 {
            problems.push("pop.craft_window_days must be at least 1".to_string());
        }
        if self.plan_max_steps == 0 {
            problems.push("pop.plan_max_steps must be at least 1".to_string());
        }
        unit_share(problems, "pop.craft_sold_share", self.craft_sold_share);
        unit_share(problems, "pop.craft_cut", self.craft_cut);
        unit_share(problems, "pop.craft_unsold_cut", self.craft_unsold_cut);
        unit_share(problems, "pop.craft_recover_share", self.craft_recover_share);
        unit_share(problems, "pop.swap_price_share", self.swap_price_share);
        unit_share(problems, "pop.switch_share", self.switch_share);
        unit_share(problems, "pop.labor_split_share", self.labor_split_share);
        at_least(problems, "pop.split_min_households", self.split_min_households, 0.0);
        for (name, value) in [
            ("pop.offer_cut", self.offer_cut),
            ("pop.offer_scale_min", self.offer_scale_min),
            ("pop.plan_step_share", self.plan_step_share),
            ("pop.craft_sales_weight", self.craft_sales_weight),
        ] {
            above(problems, name, value, 0.0);
            unit_share(problems, name, value);
        }
    }
}

/// Market tunables.
///
/// `salability_default` is the salability of a good with no record.
/// `amv_epsilon` is the half-width of the stored-AMV dead zone.
/// `price_gain` and `price_cap` scale the daily surplus and shortage step.
/// `cost_margin` is the share above a good's cost where a price opens and a
/// rise stops. `cap_lift_step`, `cap_lift_fall` and `cap_lift_max` lift
/// that stop while a good stays short. `unsold_fall` is the largest daily
/// fall of a good that was offered and did not trade.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
