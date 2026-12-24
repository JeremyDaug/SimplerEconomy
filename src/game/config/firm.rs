//! Firm tunables.
//!
//! Split from config.rs.

use super::*;

/// Fraction of one run's output below which unmet demand is thin.
pub const FIRM_THIN_DEMAND_RATIO: f64 = 0.5;
/// Cash-target multiplier after a Shrink review.
pub const FIRM_CASH_TARGET_SHRINK_MULT: f64 = 1.25;
/// Cash-target multiplier after a Grow review.
pub const FIRM_CASH_TARGET_GROW_MULT: f64 = 0.9;
/// Absolute price trend below which an output counts as falling.
pub const FIRM_PRICE_TREND_FALL_THRESHOLD: f64 = 0.005;
/// Fraction of total shares that counts as controlling.
pub const FIRM_SHARE_CONTROL_FRACTION: f64 = 0.67;
/// Minimum fraction of total shares a buyback or reissue aims for.
pub const FIRM_SHARE_MIN_FRACTION: f64 = 0.1;
/// Fraction of the way personality drifts toward owners each day.
pub const FIRM_PERSONALITY_INHERIT_RATE: f64 = 0.1;
/// Base aim multiplier on an aggressive Grow-like plan.
pub const FIRM_AGGRESSIVE_AIM_BASE: f64 = 1.25;
/// Extra aim multiplier per unit of aggression.
pub const FIRM_AGGRESSIVE_AIM_SLOPE: f64 = 0.25;
/// Base aim multiplier on a passive Shrink-like plan.
pub const FIRM_PASSIVE_AIM_BASE: f64 = 0.75;
/// Aim reduction per unit of passivity.
pub const FIRM_PASSIVE_AIM_SLOPE: f64 = 0.15;
/// Days a non-settling firm saves for on the SaveFor goal.
pub const FIRM_GOAL_SAVE_DAYS: f64 = 15.0;
/// Starting target units for a Gather goal.
pub const FIRM_GOAL_GATHER_TARGET: f64 = 10.0;
/// Ask is held when it is at least this fraction of the plan aim.
pub const FIRM_ASK_HOLD_FRACTION: f64 = 0.95;
/// Input shortfall at or above this counts as short.
pub const FIRM_INPUT_SHORTFALL_THRESHOLD: f64 = 0.1;


/// Firm tunables.
///
/// `owner_wage_basic_days` and `owner_profit_share` set what a firm pays
/// its owner pops each morning, read by
/// [`crate::game::market::Market::pay_owners`]. `stock_offer_share` sets
/// how much held stock [`crate::game::firm::Firm::post_sale_offers`] lists.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FirmConfig {
    /// Owner wage, in days of the owner pop's basic desires. Must be `>= 0`.
    ///
    /// The default is [`OWNER_WAGE_BASIC_DAYS`].
    pub owner_wage_basic_days: f64,
    /// Days of margin the owner wage is capped by. Each day a firm records
    /// its sold value less its input cost, keeping this many days, and the
    /// wage it pays is at most their average, and not below 0. 0 sets no
    /// cap.
    ///
    /// The default is [`OWNER_WAGE_MARGIN_DAYS`].
    pub owner_wage_margin_days: u32,
    /// Share of the firm's profit paid as the dividend. Must be from 0 to 1.
    ///
    /// The default is [`OWNER_PROFIT_SHARE`].
    pub owner_profit_share: f64,
    /// Days of running cost a firm keeps back as a buffer before it pays
    /// out excess coin, see
    /// [`crate::game::market::Market::pay_owners`]. The running cost is the
    /// higher of the average of its last `dividend_cost_days` days of input
    /// cost and owner wage, and a day of its planned runs at its own paid
    /// prices plus its owner wage. Must be `>= 0`.
    ///
    /// The default is [`DIVIDEND_BUFFER_DAYS`].
    pub dividend_buffer_days: f64,
    /// Most of all the coin on the market the firms' buffers hold together.
    /// Each firm's buffer is at most this share of the coin over the live
    /// firms. Must be from 0 to 1.
    ///
    /// The default is [`FIRM_RESERVE_COIN_SHARE`].
    pub reserve_coin_share: f64,
    /// Days of its realized running cost, [`crate::game::firm::Firm::day_cost`],
    /// a firm's buffer never falls under, even where
    /// `reserve_coin_share` would hold it lower. Must be `>= 0`. 0 sets
    /// no floor.
    ///
    /// The default is [`FIRM_RESERVE_FLOOR_DAYS`].
    pub reserve_floor_days: f64,
    /// Input buffer share of the planned need a firm keeps of every good,
    /// short or not, see [`crate::game::pop::input_buffer_share`]. Must be
    /// `>= 0`.
    ///
    /// The default is [`FIRM_INPUT_BUFFER_BASE`].
    pub input_buffer_base: f64,
    /// Input buffer share added at a recent buy fill of 0, in a line from
    /// none at a full fill, before rot scales it. Must be `>= 0`.
    ///
    /// The default is [`FIRM_INPUT_BUFFER_SHORT`].
    pub input_buffer_short: f64,
    /// Days a buffered input is expected to wait. The share of a unit that
    /// survives that many days of rot scales the buffer for shortness. Must
    /// be `>= 0`.
    ///
    /// The default is [`FIRM_INPUT_BUFFER_HOLD_DAYS`].
    pub input_buffer_hold_days: f64,
    /// The most of its excess coin a firm pays its owners as a dividend each
    /// day, after the wage and the profit dividend, as a multiple of its
    /// recent positive margin a day, see
    /// [`crate::game::firm::Firm::average_margin`]. The excess is the purse
    /// less the held starting capital, the buffer and the kept funds. A
    /// margin of 0 or less pays only [`Self::excess_drain_share`]. Must be
    /// finite and `>= 0`. 0 pays only the drain share.
    ///
    /// The default is [`EXCESS_PROFIT_MULTIPLE`].
    pub excess_profit_multiple: f64,
    /// Share of its excess coin a firm pays out a day when its purse just
    /// reaches what it keeps. Must be from 0 to 1.
    ///
    /// With R the purse over what it keeps, the day's share is this plus
    /// `excess_share_ratio` times R less 1, plus `excess_share_day` for each
    /// day over, held from this to `excess_share_max`, see
    /// [`crate::game::market::excess_share`]. The day pays the largest of its
    /// recent positive margin times `excess_profit_multiple`, the share of its
    /// excess and its average dividend over `dividend_smooth_days`, never
    /// more than the excess. The default is [`EXCESS_SHARE_BASE`].
    pub excess_share_base: f64,
    /// Excess share added for each whole multiple of what a firm keeps that
    /// its purse holds past it. Must be `>= 0`.
    ///
    /// The default is [`EXCESS_SHARE_RATIO`].
    pub excess_share_ratio: f64,
    /// Excess share added for each day over, see `excess_over_ratio`. Must be
    /// `>= 0`.
    ///
    /// The default is [`EXCESS_SHARE_DAY`].
    pub excess_share_day: f64,
    /// Most days over that raise the excess share.
    ///
    /// The default is [`EXCESS_SHARE_DAYS_MAX`].
    pub excess_share_days_max: u32,
    /// Most of its excess coin a firm pays out in a day by the share rule.
    /// Must be from 0 to 1 and at least `excess_share_base`.
    ///
    /// The default is [`EXCESS_SHARE_MAX`].
    pub excess_share_max: f64,
    /// Purse over what a firm keeps, as a ratio, past which a day counts as a
    /// day over. A day at or under it sets the days over back to 0. Must be
    /// `>= 1`.
    ///
    /// The default is [`EXCESS_OVER_RATIO`].
    pub excess_over_ratio: f64,
    /// Days of dividends a firm averages, so a slow day can still pay that
    /// average out of excess coin. 0 keeps no record.
    ///
    /// The default is [`DIVIDEND_SMOOTH_DAYS`].
    pub dividend_smooth_days: u32,
    /// Share of its recent margin a firm's owner wage may take. Must be from
    /// 0 to 1.
    ///
    /// The margin is the lower of the firm's average margin over its last
    /// `wage_short_days` days and over its last `owner_wage_margin_days` days,
    /// at least 0. A firm with no finished run in `wage_idle_days` days, or
    /// one starving, pays no wage. See
    /// [`crate::game::firm::Firm::wage_cap`]. The default is
    /// [`OWNER_WAGE_CAP_SHARE`].
    pub wage_cap_share: f64,
    /// Short margin window of the owner wage cap, in days. Must be at least 1.
    ///
    /// The default is [`OWNER_WAGE_SHORT_DAYS`].
    pub wage_short_days: u32,
    /// Days in a row with no finished run after which a firm pays no owner
    /// wage. 0 never stops the wage.
    ///
    /// The default is [`OWNER_WAGE_IDLE_DAYS`].
    pub wage_idle_days: u32,
    /// Days of input cost and owner wage a firm averages for its running
    /// cost. 0 pays no excess.
    ///
    /// The default is [`DIVIDEND_COST_DAYS`].
    pub dividend_cost_days: u32,
    /// Share of held output stock offered each day. Must be from 0 to 1.
    ///
    /// The default is [`FIRM_STOCK_OFFER_SHARE`].
    pub stock_offer_share: f64,
    /// Share of a firm's output buffer that must survive decay while it
    /// waits to sell. The buffer holds the days of average sales over which
    /// the good keeps this share, at most `growth_window_days`. Must be
    /// above 0 and at most 1, and 1 keeps no buffer.
    ///
    /// [`crate::game::firm::Firm::planning`] reads this. The default is
    /// [`FIRM_STOCK_KEEP_SHARE`].
    pub stock_keep_share: f64,
    /// Days a firm's average sales look back over. Must be `>= 1`.
    ///
    /// The default is [`FIRM_DEMAND_WINDOW_DAYS`].
    pub demand_window_days: f64,
    /// Share a firm plans above its average sales. Must be `>= 0`.
    ///
    /// The default is [`FIRM_DEMAND_HEADROOM`].
    pub demand_headroom: f64,
    /// Smallest nonzero plan a firm keeps when demand would idle every
    /// line. Must be `>= 0`.
    ///
    /// A plan may be a fraction of a run. The default is [`FIRM_MIN_LINE_TARGET`].
    pub min_line_target: f64,
    /// Iterations a newly founded firm runs on its first line. Must be `>= 0`.
    ///
    /// A founder's capital and a firm's dividend reserve are sized to this
    /// many runs. A firm whose first good is short on the market keeps at
    /// least this many, see [`crate::game::firm::Firm::planning`]. The
    /// default is [`FIRM_FOUND_TARGET`].
    pub found_target: f64,
    /// Days of a firm's average sales it holds as stock that never counts as
    /// hard in [`crate::game::market::Market::hard_offers`]. Must be `>= 0`.
    ///
    /// The hold is also capped by [`crate::game::firm::buffer_days`] at
    /// `stock_keep_share`, so a good that rots fast holds less. The default
    /// is [`FIRM_STOCK_BUFFER_DAYS`].
    pub stock_buffer_days: f64,
    /// Days of its average sales a line planned under one run a day makes in
    /// each batch. Must be `>= 0`; 0 runs such a line as a fraction of a run
    /// every day.
    ///
    /// [`crate::game::firm::Firm::plan_batches`] reads this. A line holds
    /// its plan as a rate and runs it in whole runs: the rate adds to a tally
    /// each day, and on the day the tally covers a run the line runs it,
    /// buying its inputs in whole units. Other days it idles. A good that
    /// rots runs a batch no longer than [`crate::game::firm::buffer_days`]
    /// at `stock_keep_share` allows, and then makes a part of a run. The
    /// default is [`FIRM_BATCH_DAYS`].
    pub batch_days: f64,
    /// Most days of its planned runs a line that cannot batch keeps as a
    /// backlog of runs it missed. Must be `>= 0`; 0 keeps no backlog.
    ///
    /// Such a line, see [`crate::game::firm::needs_daily_input`], leaves a run
    /// undone on a day it cannot buy its input. The iterations ordered less
    /// those finished add to its backlog, which rolls over from day to day up
    /// to this many days of its target. A line whose backlog reaches this cap
    /// is chronically short of its inputs, see
    /// [`crate::game::firm::Firm::chronic`], until the backlog falls under
    /// half the cap. The default is [`FIRM_BACKLOG_DAYS`].
    pub backlog_days: f64,
    /// Most days of its planned runs a line adds to one day's order out of its
    /// backlog. Must be `>= 0`.
    ///
    /// A day the line idles on its stock cover adds nothing. The default is
    /// [`FIRM_CATCH_UP_DAYS`].
    pub catch_up_days: f64,
    /// Factor a chronic shortage multiplies a firm's bid raise by for that
    /// input. Its ceiling for the input stays as it is. Must be `>= 1`.
    ///
    /// The default is [`FIRM_CHRONIC_BID_BOOST`].
    pub chronic_bid_boost: f64,
    /// Pick weight a new line that makes one of the firm's chronically short
    /// inputs adds to its security factor. Must be `>= 0`.
    ///
    /// The default is [`FIRM_CHRONIC_SECURITY_WEIGHT`].
    pub chronic_security_weight: f64,
    /// Days a firm spreads the output stock it still holds over when it
    /// plans against its sales. Must be `>= 1`. At 1 the whole stock comes
    /// off today's runs.
    ///
    /// [`crate::game::firm::Firm::planning`] reads this. The default is
    /// [`FIRM_UNSOLD_STOCK_DAYS`].
    pub unsold_stock_days: f64,
    /// Days of its last owner wage a firm keeps back when it plans how
    /// many runs it can buy inputs for. Must be `>= 0`.
    ///
    /// The default is [`FIRM_WAGE_RESERVE_DAYS`].
    pub wage_reserve_days: f64,
    /// Days a firm's growth averages look back over: units sold, units
    /// made, and the units of its good that buyers sought past what was
    /// offered. Each day moves an average one part in this many. Must be
    /// `>= 1`.
    ///
    /// [`crate::game::firm::Firm::planning`] reads these averages. The
    /// default is [`FIRM_GROWTH_WINDOW_DAYS`].
    pub growth_window_days: f64,
    /// Share of its average units made a firm must average in units sold
    /// before it adds a run. Must be from 0 to 1.
    ///
    /// The default is [`FIRM_GROWTH_SELL_SHARE`].
    pub growth_sell_share: f64,
    /// Days of running costs at one more run that a firm's purse must cover
    /// before it adds that run. Running costs are the inputs, the wear on
    /// its capital and the owner wage. Must be `>= 0`. 0 skips the check.
    ///
    /// The default is [`FIRM_GROWTH_RUNWAY_DAYS`].
    pub growth_runway_days: f64,
    /// Days of the added runs' running cost that a firm's coin above its
    /// [`crate::game::firm::Firm::reserve_target`] must cover, beside the
    /// capital the new runs still lack, before any of its lines grows, by
    /// organic growth, a ramp or a goal. See
    /// [`crate::game::firm::Firm::expansion_funded`]. Must be `>= 0`. 0
    /// skips the coin check; the input check still holds.
    ///
    /// The default is [`FIRM_EXPAND_FUND_DAYS`].
    pub expand_fund_days: f64,
    /// Days of its running cost the opening save goal of a new firm sets
    /// aside, see [`crate::game::firm::Firm::settling`]. Every new firm,
    /// founded or split off, opens its plan with a save of this many days
    /// and draws only save, drop, price and reduce-cost goals until it has
    /// settled. Also the days of any save drawn while settling. Must be
    /// `>= 0`.
    ///
    /// The default is [`FIRM_SETTLE_SAVE_DAYS`].
    pub settle_save_days: f64,
    /// Days old a settling firm must be before it can leave that phase.
    /// It must also have a positive average margin, sell what it makes (each
    /// line's sold trend at `growth_sell_share` of its made trend), hold coin
    /// for its reserve and its savings fund, and have had no chronically short
    /// input for `settle_calm_days`. See [`crate::game::firm::Firm::settled`].
    ///
    /// The default is [`FIRM_SETTLE_MIN_DAYS`].
    pub settle_min_days: u32,
    /// Days in a row a settling firm must go with no chronically short
    /// input, see [`crate::game::firm::Firm::chronic_inputs`], before it can
    /// leave that phase. A day of starving does not count against it.
    ///
    /// The default is [`FIRM_SETTLE_CALM_DAYS`].
    pub settle_calm_days: u32,
    /// Age in days at which the settling phase ends whatever the firm's
    /// state, so a firm still losing then is under the normal rules, such
    /// as dropping weak lines, and no longer held from growth. Settling
    /// never shields a firm from starving to death or from dropping a line.
    /// 0 turns the settling phase off: no firm opens settling.
    ///
    /// The default is [`FIRM_SETTLE_MAX_DAYS`].
    pub settle_max_days: u32,
    /// Margin a firm's first line must clear for the margin push: one run's
    /// output at market prices over its input cost, less 1. Must be `>= 0`.
    ///
    /// 2 is a run worth three times its inputs. [`crate::game::firm::Firm::margin_push`]
    /// reads it. The default is [`FIRM_MARGIN_PUSH_MARGIN`].
    pub margin_push_margin: f64,
    /// Share of its target the margin push adds per run's output of lasting
    /// unmet demand, see [`crate::game::firm::Firm::margin_push`]. Must be
    /// `>= 0`. 0 turns the push off.
    ///
    /// The default is [`FIRM_MARGIN_PUSH_WEIGHT`].
    pub margin_push_weight: f64,
    /// Most the margin push adds to a first line's target in one review, as
    /// a share of that target. Must be `>= 0`. 0 turns the push off.
    ///
    /// The push lets a line with a big margin and lasting unmet demand grow
    /// even when its own sales trail its output. The default is
    /// [`FIRM_MARGIN_PUSH_MAX`], 0: the push is off. It was switched off by
    /// default after the fi_0 run, where 0.15 left 2 live firms at day 4500.
    pub margin_push_max: f64,
    /// Coin a pop puts into a firm it founds. Must be `>= 0`.
    ///
    /// [`crate::playstate::PlayState::advance_turn`] founds firms. The
    /// default is [`FIRM_FOUND_CAPITAL`].
    pub found_capital: f64,
    /// Days a firm counts as supplying a good after it last made or sold
    /// some.
    ///
    /// The default is [`FIRM_SUPPLY_WINDOW_DAYS`].
    pub supply_window_days: u32,
    /// Chance the day's first founding is tried. Must be from 0 to 1; 0
    /// never founds.
    ///
    /// Each later founding the same day is tried at `found_repeat_factor` of
    /// the one before, and at `found_good_repeat_factor` more for each firm
    /// already founded for the same good that day. The day stops at the first
    /// roll that fails or when no candidate is left. The default is
    /// [`FIRM_FOUND_CHANCE`].
    pub found_chance: f64,
    /// Factor each founding after the first on a day takes on its chance.
    /// Must be from 0 to 1.
    ///
    /// The default is [`FIRM_FOUND_REPEAT_FACTOR`].
    pub found_repeat_factor: f64,
    /// Factor a founding takes on its chance for each firm founded for the
    /// same good that day. Must be from 0 to 1.
    ///
    /// The default is [`FIRM_FOUND_GOOD_REPEAT_FACTOR`].
    pub found_good_repeat_factor: f64,
    /// Days after a founding before a pop founds another firm for the same
    /// good, at no shortage pressure. The wait is divided by the good's
    /// pressure factor, see [`crate::game::market::pressure_factor`]. 0 sets
    /// no wait.
    ///
    /// The default is [`FIRM_FOUND_GOOD_COOLDOWN_DAYS`].
    pub found_good_cooldown_days: u32,
    /// Days of its least output a new firm's capital must pay for, inputs
    /// and owner wage, before a pop founds it. Must be `>= 0`. 0 skips the
    /// check.
    ///
    /// The default is [`FIRM_FOUND_VIABLE_DAYS`].
    pub found_viable_days: f64,
    /// Coin a day a new firm's least output must earn above its inputs and
    /// owner wage, at today's prices, before a pop founds it. The firm is
    /// founded only when that margin is above this. Must be finite.
    ///
    /// The default is [`FIRM_FOUND_MIN_MARGIN`].
    pub found_min_margin: f64,
    /// Share of the demand buyers could not pay for, past what went unmet,
    /// that counts toward a good's gap in the selection score. Must be
    /// `>= 0`.
    ///
    /// See [`crate::game::market::Market::demand_gap`]. The default is
    /// [`FIRM_SELECT_WANT_WEIGHT`].
    pub select_want_weight: f64,
    /// Most a candidate's daily profit, or its return on cost, counts as a
    /// multiple of the median over the candidates in the selection score.
    /// Must be `>= 1`.
    ///
    /// The selection score ranks founding candidates, a firm's new lines and
    /// a pop's craft choice: the square root of capped profit times capped
    /// return on cost, times one plus salability, times one plus the good's
    /// gap in runs held to `select_gap_runs_max`, times the pressure factor.
    /// The draw weighs each positive score squared. See
    /// [`crate::game::market::selection_scores`]. The default is
    /// [`FIRM_SELECT_CAP_RATIO`].
    pub select_cap_ratio: f64,
    /// Most runs' worth of output a good's gap counts in the selection score.
    /// Must be `>= 0`.
    ///
    /// The default is [`FIRM_SELECT_GAP_RUNS_MAX`].
    pub select_gap_runs_max: f64,
    /// Largest share of an owner pop's spare coin it pays into its own firm
    /// at once to fund a new line. Must be from 0 to 1. 0 turns owner
    /// funding off.
    ///
    /// Spare coin is the owner's principal holding less
    /// `pop.starting_coin_days` of its day savings. The line's cost, see
    /// `found_viable_days`, must fit in this share. The default is
    /// [`OWNER_REINVEST_SHARE`].
    pub owner_reinvest_share: f64,
    /// Days after a pop founds a firm before it may found another. 0 sets
    /// no wait.
    ///
    /// The default is [`FIRM_FOUND_COOLDOWN_DAYS`].
    pub found_cooldown_days: u32,
    /// Share of a founding pop's households that split off to own the new
    /// firm, at least one household. Must be above 0 and at most 1.
    ///
    /// The default is [`FIRM_FOUND_SHARE`]. The actual number that leaves
    /// is capped by [`Self::found_owner_households`].
    pub found_share: f64,
    /// Households a new firm owner starts with. Must be at least 1.
    ///
    /// A founding pop still needs room to leave one household behind.
    /// The actual split is the smaller of this and what
    /// [`crate::playstate::split_households`] would take from
    /// [`Self::found_share`]. The default is [`FIRM_FOUND_OWNER_HOUSEHOLDS`].
    pub found_owner_households: f64,
    /// Whether a pop that holds a firm share may split in half so the new
    /// half founds a firm, on a day no other founder is found. See
    /// [`crate::playstate::PlayState::found_by_owner_split`].
    ///
    /// The default is [`FIRM_OWNER_SPLIT_FOUND`].
    pub owner_split_found: bool,
    /// Days of its basic needs the new half of an owner split keeps; the
    /// rest of the coin it took goes in as starting capital. At least 0.
    ///
    /// The default is [`FIRM_OWNER_SPLIT_CUSHION_DAYS`].
    pub owner_split_cushion_days: f64,
    /// Days over which a new firm releases its starting capital to the
    /// coin the excess dividend pays from. It holds all of it on its first
    /// day and an even share less each day after, so none is held once the
    /// days pass. 0 holds nothing.
    ///
    /// [`crate::game::market::Market::pay_owners`] reads the hold. The
    /// default is [`FIRM_FOUND_HOLD_DAYS`].
    pub found_hold_days: u32,
    /// Share of the day's excess share, see
    /// [`crate::game::market::excess_share`], a firm pays while any of its
    /// starting capital is still held, see `found_hold_days`. 0 pays no
    /// excess share then, and 1 pays it in full. The margin-based dividend,
    /// the profit dividend and the owner wage are not touched, and neither
    /// is the average dividend a firm keeps paying. Must be from 0 to 1.
    ///
    /// The default is [`FIRM_FOUND_HOLD_EXCESS_SHARE`].
    pub found_hold_excess_share: f64,
    /// Days after its last firm dies that a pop holds the shares and may
    /// found a new firm. When they pass with no live firm, the pop lets go of
    /// the dead firms' shares and can merge into a matching pop. 0 lets go
    /// at once.
    ///
    /// [`crate::playstate::PlayState`] reads this when it merges idle
    /// owners. The default is [`FIRM_OWNER_GRACE_DAYS`].
    pub owner_grace_days: u32,
    /// Most a line whose process needs only capital, such as land rented
    /// out, runs, as a share of what buyers sought of its good on the last
    /// market day. The firm holds back the rest of its capital, so a glut
    /// of rent doesn't drive the price to the floor. 0 sets no limit. Must
    /// not be below 0.
    ///
    /// [`crate::game::firm::Firm::planning`] reads this. The default is
    /// [`FIRM_RENT_OFFER_SHARE`].
    pub rent_offer_share: f64,
    /// Chance a day that a live firm in profit with coin past its reserve
    /// target adds its second production line, before
    /// [`Self::add_line_factor`]. Must be from 0 to 1. 0 never adds a
    /// line.
    ///
    /// [`crate::playstate::PlayState`] reads this when firms add lines. The
    /// default is [`FIRM_ADD_LINE_CHANCE`].
    pub add_line_chance: f64,
    /// Most a firm's add-line chance reaches with the gap boost. Must be from
    /// 0 to 1.
    ///
    /// The default is [`FIRM_ADD_LINE_CHANCE_MAX`].
    pub add_line_chance_max: f64,
    /// Factor on the gap ratio that raises a firm's add-line chance. Must be
    /// `>= 0`.
    ///
    /// The chance is the base, `add_line_chance` times `add_line_factor` per
    /// line past the first, times one plus this times the largest gap ratio
    /// among its candidates, the good's gap over one run's output held to 1,
    /// never over `add_line_chance_max`. The default is
    /// [`FIRM_LINE_GAP_BOOST`].
    pub line_gap_boost: f64,
    /// Gap ratio past which a line ramps fast. Must be `>= 0`.
    ///
    /// A line's gap ratio is its part of its good's gap, the gap split with
    /// the good's makers, over its planned output a day. Past this ratio the
    /// line closes `gap_step_fast` of the way to its aim in a planning step,
    /// and may chase `line_ramp_gap_share` of its part of the gap whatever it
    /// sold. The default is [`FIRM_LINE_RAMP_GAP_RATIO`].
    pub line_ramp_gap_ratio: f64,
    /// Share of its part of the gap a fast-ramping line may chase in a day.
    /// Must be from 0 to 1.
    ///
    /// The default is [`FIRM_LINE_RAMP_GAP_SHARE`].
    pub line_ramp_gap_share: f64,
    /// Fraction of the gap to its aim a fast-ramping line closes in one
    /// planning step. Must be from 0 to 1.
    ///
    /// The default is [`FIRM_GAP_STEP_FAST`].
    pub gap_step_fast: f64,
    /// Factor the add-line chance is multiplied by once for each line the
    /// firm already runs past its first. Must be from 0 to 1.
    ///
    /// This stands in for a managerial cost that will rise with each line.
    /// The default is [`FIRM_ADD_LINE_FACTOR`].
    pub add_line_factor: f64,
    /// Pick weight factor for a new line whose output is an input of one of
    /// the firm's lines. Must not be below 0.
    ///
    /// The default is [`FIRM_RELATED_INPUT_WEIGHT`].
    pub related_input_weight: f64,
    /// Pick weight factor for a new line that uses an output of one of the
    /// firm's lines. Must not be below 0.
    ///
    /// The default is [`FIRM_RELATED_OUTPUT_WEIGHT`].
    pub related_output_weight: f64,
    /// Pick weight factor for a new line that shares a process tag other
    /// than industrial, or an output good category, with one of the firm's
    /// lines. Must not be below 0.
    ///
    /// The default is [`FIRM_RELATED_TAG_WEIGHT`].
    pub related_tag_weight: f64,
    /// Pick weight factor for a new line that shares an input good with
    /// one of the firm's lines. Must not be below 0.
    ///
    /// The default is [`FIRM_RELATED_SHARED_WEIGHT`].
    pub related_shared_weight: f64,
    /// Coin a day a new line with no relation to the firm's lines costs to
    /// manage. It counts as an owner wage when the line is weighed and
    /// costed. Must not be below 0.
    ///
    /// The default is [`FIRM_UNRELATED_LINE_COST`].
    pub unrelated_line_cost: f64,
    /// Managerial complexity tunables, see [`ManagementConfig`].
    pub management: ManagementConfig,
    /// Subfirm and holding-company tunables, see [`SubfirmConfig`].
    pub subfirm: SubfirmConfig,
    /// Inverted and mutual firm structure tunables, see [`MutualConfig`].
    pub mutual: MutualConfig,
    /// Days in a row a line after the first may stay at the least target or
    /// fail to fund a run, and, counted apart, days in a row it may fail to
    /// pay for itself, before the firm drops it. 0 never drops a line.
    ///
    /// [`crate::game::firm::Firm::planning`] reads this. The default is
    /// [`FIRM_LINE_DROP_DAYS`].
    pub line_drop_days: u32,
    /// Share of one least run's output (`min_line_target` runs) that demand
    /// for a new line's good must reach before a firm adds the line. 0 asks
    /// only that demand be above 0. Must not be below 0.
    ///
    /// The default is [`FIRM_LINE_DEMAND_SHARE`].
    pub line_demand_share: f64,
    /// Strength of the security factor. A new line that makes a good the
    /// firm struggles to buy as an input has its pick weight multiplied by
    /// one plus this times the share of what the firm sought of that good
    /// that it did not get, see [`crate::game::firm::Firm::input_shortfall`].
    /// Must not be below 0. 0 turns the factor off.
    ///
    /// The default is [`FIRM_SECURITY_WEIGHT`].
    pub security_weight: f64,
    /// Share of the demand buyers showed for a later line's good, past what
    /// was offered or sold, that the line plans to supply. Must be from 0 to
    /// 1. The share is split evenly among the live firms that make the good,
    /// see [`crate::game::market::MarketGood::makers`].
    ///
    /// [`crate::game::firm::Firm::planning`] reads this. The default is
    /// [`FIRM_LINE_CHASE_SHARE`].
    pub line_chase_share: f64,
    /// Most of the unmet demand a later line chases, as a multiple of what
    /// it sells a day, or of one run's output when it has sold less. Must
    /// not be below 0. 0 chases none.
    ///
    /// A line that is not selling does not grow toward a large gap.
    /// [`crate::game::firm::Firm::planning`] reads this. The default is
    /// [`FIRM_LINE_CHASE_SALES`].
    pub line_chase_sales: f64,
    /// Days after it is added that a line counts as new. A new line's
    /// spend and its add cost come only out of the firm's profit surplus,
    /// see [`crate::game::firm::Firm::line_surplus`], and not out of the
    /// purse. 0 makes every line a normal one at once.
    ///
    /// [`crate::game::firm::Firm::planning`] and
    /// [`crate::playstate::PlayState::add_firm_lines`] read this. The
    /// default is [`FIRM_LINE_RAMP_DAYS`].
    pub line_ramp_days: u32,
    /// Most days in a row a later line that is the last supplier of its
    /// good is held at the least target instead of being dropped. 0 drops
    /// it as any other line.
    ///
    /// A line is the last supplier when no other live firm makes its first
    /// output, or no other firm produced any of it the day before.
    /// [`crate::game::firm::Firm::planning`] reads this. The default is
    /// [`FIRM_LAST_SUPPLIER_HOLD_DAYS`].
    pub last_supplier_hold_days: u32,
    /// Most coin a held last-supplier line may lose, as a share of its
    /// firm's purse at market prices. Must be from 0 to 1.
    ///
    /// [`crate::game::firm::Firm::planning`] reads this. The default is
    /// [`FIRM_LAST_SUPPLIER_BURN_SHARE`].
    pub last_supplier_burn_share: f64,
    /// Days of its average sales a firm offers of a good whose line does
    /// not clear its inputs at market prices. Must not be below 0. 0 offers
    /// as usual.
    ///
    /// The rest of the stock is held back, and at least one whole unit is
    /// offered. A good buyers are short of offers as usual.
    /// [`crate::game::firm::Firm::post_sale_offers`] reads this. The default
    /// is [`FIRM_BELOW_COST_OFFER_DAYS`].
    pub below_cost_offer_days: f64,
    /// Fraction of one run's output below which unmet demand counts as thin
    /// for strategy and planning. Must be from 0 to 1. Default 0.5.
    pub thin_demand_ratio: f64,
    /// Multiplier on cash-target days after a Shrink review. Must be >= 1. Default 1.25.
    pub cash_target_shrink_mult: f64,
    /// Multiplier on cash-target days after a Grow review. Must be from 0 to 1. Default 0.9.
    pub cash_target_grow_mult: f64,
    /// Absolute price trend below which an output counts as falling. Must be >= 0. Default 0.005.
    pub price_trend_fall_threshold: f64,
    /// Fraction of total shares that counts as a controlling stake. Must be from 0 to 1. Default 0.67.
    pub share_control_fraction: f64,
    /// Minimum fraction of total shares a buyback or reissue aims for. Must be from 0 to 1. Default 0.1.
    pub share_min_fraction: f64,
    /// Fraction of the way personality drifts toward owners each day. Must be from 0 to 1. Default 0.1.
    pub personality_inherit_rate: f64,
    /// Base aim multiplier on an aggressive Grow-like plan. Default 1.25.
    pub aggressive_aim_base: f64,
    /// Extra aim multiplier per unit of aggression. Default 0.25.
    pub aggressive_aim_slope: f64,
    /// Base aim multiplier on a passive Shrink-like plan. Default 0.75.
    pub passive_aim_base: f64,
    /// Aim reduction per unit of passivity. Default 0.15.
    pub passive_aim_slope: f64,
    /// Days a non-settling firm saves for when it picks SaveFor. Default 15.0.
    pub goal_save_days: f64,
    /// Starting target units for a Gather goal. Default 10.0.
    pub goal_gather_target: f64,
    /// Ask is held when it is at least this fraction of the plan aim. Default 0.95.
    pub ask_hold_fraction: f64,
    /// Input shortfall at or above this counts as short for planning. Default 0.1.
    pub input_shortfall_threshold: f64,
}

#[cfg(test)]
impl FirmConfig {
    /// # Fix Excess Share
    ///
    /// Sets the excess share rule to pay `share` of the excess every day,
    /// with no rise for the ratio or the days over and no smoothing, so a
    /// test can check the payout at a known share.
    pub(crate) fn fix_excess_share(&mut self, share: f64) {
        self.excess_share_base = share;
        self.excess_share_max = share;
        self.excess_share_ratio = 0.0;
        self.excess_share_day = 0.0;
        self.dividend_smooth_days = 0;
    }
}

impl Default for FirmConfig {
    /// # Default
    ///
    /// [`OWNER_WAGE_BASIC_DAYS`] is 3, [`OWNER_WAGE_MARGIN_DAYS`] is 30,
    /// [`OWNER_PROFIT_SHARE`] is 0.10, [`DIVIDEND_BUFFER_DAYS`] is 10,
    /// [`FIRM_RESERVE_COIN_SHARE`] is 0.5, [`FIRM_INPUT_BUFFER_BASE`] is 0.01,
    /// [`FIRM_INPUT_BUFFER_SHORT`] is 0.5, [`FIRM_INPUT_BUFFER_HOLD_DAYS`] is 20,
    /// [`EXCESS_PROFIT_MULTIPLE`] is 1, [`EXCESS_DRAIN_SHARE`] is 0.01, [`FIRM_RESERVE_FLOOR_DAYS`] is 10, [`DIVIDEND_COST_DAYS`] is 30,
    /// [`FIRM_STOCK_OFFER_SHARE`] is 0.10, [`FIRM_STOCK_KEEP_SHARE`] is 0.9, [`FIRM_DEMAND_WINDOW_DAYS`] is
    /// 3, [`FIRM_DEMAND_HEADROOM`] is 0.10, [`FIRM_MIN_LINE_TARGET`] is 0.05,
    /// [`FIRM_FOUND_TARGET`] is 1, [`FIRM_STOCK_BUFFER_DAYS`] is 4, [`FIRM_BATCH_DAYS`] is 4,
    /// [`FIRM_UNSOLD_STOCK_DAYS`] is 1,
    /// [`FIRM_WAGE_RESERVE_DAYS`] is 1, [`FIRM_GROWTH_WINDOW_DAYS`] is 7,
    /// [`FIRM_GROWTH_SELL_SHARE`] is 0.9, [`FIRM_GROWTH_RUNWAY_DAYS`] is 10,
    /// [`FIRM_MARGIN_PUSH_MARGIN`] is 2, [`FIRM_MARGIN_PUSH_WEIGHT`] is 0.05,
    /// [`FIRM_MARGIN_PUSH_MAX`] is 0 (off),
    /// [`FIRM_FOUND_CAPITAL`] is 500,
    /// [`FIRM_FOUND_SHORT_DAYS`] is 10, [`FIRM_FOUND_SERVED_SHORT_DAYS`] is
    /// 30, [`FIRM_FOUND_VIABLE_DAYS`] is 5, [`FIRM_FOUND_MIN_MARGIN`] is 0,
    /// [`FIRM_FOUND_COOLDOWN_DAYS`] is 30, [`FIRM_FOUND_SHARE`] is 0.1,
    /// [`FIRM_FOUND_OWNER_HOUSEHOLDS`] is 2, [`FIRM_OWNER_SPLIT_FOUND`] is on,
    /// [`FIRM_OWNER_SPLIT_CUSHION_DAYS`] is 3, [`FIRM_FOUND_HOLD_DAYS`] is 30, [`FIRM_OWNER_GRACE_DAYS`] is 30, [`FIRM_RENT_OFFER_SHARE`] is 1,
    /// [`FIRM_ADD_LINE_CHANCE`] is 0.10, [`FIRM_ADD_LINE_FACTOR`] is 0.5,
    /// [`FIRM_RELATED_INPUT_WEIGHT`] is 6, [`FIRM_RELATED_OUTPUT_WEIGHT`] is
    /// 6, [`FIRM_RELATED_TAG_WEIGHT`] is 2, [`FIRM_RELATED_SHARED_WEIGHT`] is
    /// 1.25, [`FIRM_UNRELATED_LINE_COST`] is 0, [`FIRM_LINE_DROP_DAYS`] is
    /// 30, and [`FIRM_LINE_DEMAND_SHARE`] is 1,
    /// [`FIRM_SECURITY_WEIGHT`] is 4, [`FIRM_LINE_CHASE_SHARE`] is 0.5, and
    /// [`FIRM_LINE_RAMP_DAYS`] is 30, [`FIRM_FOUND_ROC_WEIGHT`] is 1,
    /// [`OWNER_REINVEST_SHARE`] is 0.5, and [`OWNER_REINVEST_SHORT_DAYS`]
    /// is 10.
    fn default() -> Self {
        Self {
            owner_wage_basic_days: OWNER_WAGE_BASIC_DAYS,
            owner_wage_margin_days: OWNER_WAGE_MARGIN_DAYS,
            owner_profit_share: OWNER_PROFIT_SHARE,
            dividend_buffer_days: DIVIDEND_BUFFER_DAYS,
            reserve_coin_share: FIRM_RESERVE_COIN_SHARE,
            reserve_floor_days: FIRM_RESERVE_FLOOR_DAYS,
            input_buffer_base: FIRM_INPUT_BUFFER_BASE,
            input_buffer_short: FIRM_INPUT_BUFFER_SHORT,
            input_buffer_hold_days: FIRM_INPUT_BUFFER_HOLD_DAYS,
            excess_profit_multiple: EXCESS_PROFIT_MULTIPLE,
            excess_share_base: EXCESS_SHARE_BASE,
            excess_share_ratio: EXCESS_SHARE_RATIO,
            excess_share_day: EXCESS_SHARE_DAY,
            excess_share_days_max: EXCESS_SHARE_DAYS_MAX,
            excess_share_max: EXCESS_SHARE_MAX,
            excess_over_ratio: EXCESS_OVER_RATIO,
            dividend_smooth_days: DIVIDEND_SMOOTH_DAYS,
            wage_cap_share: OWNER_WAGE_CAP_SHARE,
            wage_short_days: OWNER_WAGE_SHORT_DAYS,
            wage_idle_days: OWNER_WAGE_IDLE_DAYS,
            dividend_cost_days: DIVIDEND_COST_DAYS,
            stock_offer_share: FIRM_STOCK_OFFER_SHARE,
            stock_keep_share: FIRM_STOCK_KEEP_SHARE,
            demand_window_days: FIRM_DEMAND_WINDOW_DAYS,
            demand_headroom: FIRM_DEMAND_HEADROOM,
            min_line_target: FIRM_MIN_LINE_TARGET,
            found_target: FIRM_FOUND_TARGET,
            stock_buffer_days: FIRM_STOCK_BUFFER_DAYS,
            batch_days: FIRM_BATCH_DAYS,
            backlog_days: FIRM_BACKLOG_DAYS,
            catch_up_days: FIRM_CATCH_UP_DAYS,
            chronic_bid_boost: FIRM_CHRONIC_BID_BOOST,
            chronic_security_weight: FIRM_CHRONIC_SECURITY_WEIGHT,
            unsold_stock_days: FIRM_UNSOLD_STOCK_DAYS,
            wage_reserve_days: FIRM_WAGE_RESERVE_DAYS,
            growth_window_days: FIRM_GROWTH_WINDOW_DAYS,
            growth_sell_share: FIRM_GROWTH_SELL_SHARE,
            margin_push_margin: FIRM_MARGIN_PUSH_MARGIN,
            margin_push_weight: FIRM_MARGIN_PUSH_WEIGHT,
            margin_push_max: FIRM_MARGIN_PUSH_MAX,
            growth_runway_days: FIRM_GROWTH_RUNWAY_DAYS,
            expand_fund_days: FIRM_EXPAND_FUND_DAYS,
            settle_save_days: FIRM_SETTLE_SAVE_DAYS,
            settle_min_days: FIRM_SETTLE_MIN_DAYS,
            settle_calm_days: FIRM_SETTLE_CALM_DAYS,
            settle_max_days: FIRM_SETTLE_MAX_DAYS,
            found_capital: FIRM_FOUND_CAPITAL,
            supply_window_days: FIRM_SUPPLY_WINDOW_DAYS,
            found_chance: FIRM_FOUND_CHANCE,
            found_repeat_factor: FIRM_FOUND_REPEAT_FACTOR,
            found_good_repeat_factor: FIRM_FOUND_GOOD_REPEAT_FACTOR,
            found_good_cooldown_days: FIRM_FOUND_GOOD_COOLDOWN_DAYS,
            found_viable_days: FIRM_FOUND_VIABLE_DAYS,
            found_min_margin: FIRM_FOUND_MIN_MARGIN,
            select_want_weight: FIRM_SELECT_WANT_WEIGHT,
            select_cap_ratio: FIRM_SELECT_CAP_RATIO,
            select_gap_runs_max: FIRM_SELECT_GAP_RUNS_MAX,
            owner_reinvest_share: OWNER_REINVEST_SHARE,
            found_cooldown_days: FIRM_FOUND_COOLDOWN_DAYS,
            found_share: FIRM_FOUND_SHARE,
            found_owner_households: FIRM_FOUND_OWNER_HOUSEHOLDS,
            owner_split_found: FIRM_OWNER_SPLIT_FOUND,
            owner_split_cushion_days: FIRM_OWNER_SPLIT_CUSHION_DAYS,
            found_hold_days: FIRM_FOUND_HOLD_DAYS,
            found_hold_excess_share: FIRM_FOUND_HOLD_EXCESS_SHARE,
            owner_grace_days: FIRM_OWNER_GRACE_DAYS,
            rent_offer_share: FIRM_RENT_OFFER_SHARE,
            add_line_chance: FIRM_ADD_LINE_CHANCE,
            add_line_factor: FIRM_ADD_LINE_FACTOR,
            add_line_chance_max: FIRM_ADD_LINE_CHANCE_MAX,
            line_gap_boost: FIRM_LINE_GAP_BOOST,
            line_ramp_gap_ratio: FIRM_LINE_RAMP_GAP_RATIO,
            line_ramp_gap_share: FIRM_LINE_RAMP_GAP_SHARE,
            gap_step_fast: FIRM_GAP_STEP_FAST,
            related_input_weight: FIRM_RELATED_INPUT_WEIGHT,
            related_output_weight: FIRM_RELATED_OUTPUT_WEIGHT,
            related_tag_weight: FIRM_RELATED_TAG_WEIGHT,
            related_shared_weight: FIRM_RELATED_SHARED_WEIGHT,
            unrelated_line_cost: FIRM_UNRELATED_LINE_COST,
            management: ManagementConfig::default(),
            subfirm: SubfirmConfig::default(),
            mutual: MutualConfig::default(),
            line_drop_days: FIRM_LINE_DROP_DAYS,
            line_demand_share: FIRM_LINE_DEMAND_SHARE,
            security_weight: FIRM_SECURITY_WEIGHT,
            line_chase_share: FIRM_LINE_CHASE_SHARE,
            line_chase_sales: FIRM_LINE_CHASE_SALES,
            line_ramp_days: FIRM_LINE_RAMP_DAYS,
            last_supplier_hold_days: FIRM_LAST_SUPPLIER_HOLD_DAYS,
            last_supplier_burn_share: FIRM_LAST_SUPPLIER_BURN_SHARE,
            below_cost_offer_days: FIRM_BELOW_COST_OFFER_DAYS,
            thin_demand_ratio: FIRM_THIN_DEMAND_RATIO,
            cash_target_shrink_mult: FIRM_CASH_TARGET_SHRINK_MULT,
            cash_target_grow_mult: FIRM_CASH_TARGET_GROW_MULT,
            price_trend_fall_threshold: FIRM_PRICE_TREND_FALL_THRESHOLD,
            share_control_fraction: FIRM_SHARE_CONTROL_FRACTION,
            share_min_fraction: FIRM_SHARE_MIN_FRACTION,
            personality_inherit_rate: FIRM_PERSONALITY_INHERIT_RATE,
            aggressive_aim_base: FIRM_AGGRESSIVE_AIM_BASE,
            aggressive_aim_slope: FIRM_AGGRESSIVE_AIM_SLOPE,
            passive_aim_base: FIRM_PASSIVE_AIM_BASE,
            passive_aim_slope: FIRM_PASSIVE_AIM_SLOPE,
            goal_save_days: FIRM_GOAL_SAVE_DAYS,
            goal_gather_target: FIRM_GOAL_GATHER_TARGET,
            ask_hold_fraction: FIRM_ASK_HOLD_FRACTION,
            input_shortfall_threshold: FIRM_INPUT_SHORTFALL_THRESHOLD,
        }
    }
}

impl FirmConfig {
    /// # Validate
    ///
    /// Appends a problem when `owner_wage_basic_days` or
    /// `dividend_buffer_days`, `reserve_floor_days`, `excess_profit_multiple`, `input_buffer_base`,
    /// `input_buffer_short` or
    /// `input_buffer_hold_days` is not finite or is below 0, when
    /// `owner_profit_share`, `excess_drain_share`, `reserve_coin_share` or `stock_offer_share`
    /// or `growth_sell_share` is outside 0 to 1, when `stock_keep_share`
    /// is not above 0 or is above 1,
    /// when `demand_window_days`, `unsold_stock_days` or
    /// `growth_window_days` is not finite or below 1, or when
    /// `demand_headroom`, `min_line_target`, `found_target`,
    /// `stock_buffer_days`, `batch_days`, `wage_reserve_days`,
    /// `growth_runway_days`,
    /// `found_capital`, `found_viable_days` or `rent_offer_share` is not
    /// finite or below 0,
    /// when `found_min_margin` is not finite, when `found_roc_weight` or
    /// `owner_reinvest_share` is outside 0 to 1, when
    /// `owner_reinvest_short_days` is 0, or when `found_share` is not
    /// above 0 and at most 1, or when `found_owner_households` is not
    /// finite or below 1, when `add_line_chance` or `add_line_factor` is
    /// outside 0 to 1, or when `related_input_weight`,
    /// `related_output_weight`, `related_tag_weight`,
    /// `related_shared_weight`, `unrelated_line_cost` or
    /// `line_demand_share`, `security_weight` or `line_chase_sales` is not
    /// finite or below 0, or when `line_chase_share` is outside 0 to 1,
    /// when `last_supplier_burn_share` is outside 0 to 1, or when
    /// `below_cost_offer_days` is not finite or below 0, or when
    /// `margin_push_margin`, `margin_push_weight` or `margin_push_max` is not
    /// finite or below 0.
    pub(crate) fn validate(&self, problems: &mut Vec<String>) {
        at_least(
            problems,
            "firm.owner_wage_basic_days",
            self.owner_wage_basic_days,
            0.0,
        );
        unit_share(problems, "firm.owner_profit_share", self.owner_profit_share);
        at_least(problems, "firm.dividend_buffer_days", self.dividend_buffer_days, 0.0);
        unit_share(problems, "firm.reserve_coin_share", self.reserve_coin_share);
        at_least(problems, "firm.reserve_floor_days", self.reserve_floor_days, 0.0);
        at_least(problems, "firm.input_buffer_base", self.input_buffer_base, 0.0);
        at_least(problems, "firm.input_buffer_short", self.input_buffer_short, 0.0);
        at_least(problems, "firm.input_buffer_hold_days", self.input_buffer_hold_days, 0.0);
        at_least(problems, "firm.excess_profit_multiple", self.excess_profit_multiple, 0.0);
        unit_share(problems, "firm.excess_share_base", self.excess_share_base);
        at_least(problems, "firm.excess_share_ratio", self.excess_share_ratio, 0.0);
        at_least(problems, "firm.excess_share_day", self.excess_share_day, 0.0);
        unit_share(problems, "firm.excess_share_max", self.excess_share_max);
        if self.excess_share_max.is_finite() && self.excess_share_base.is_finite() && self.excess_share_max < self.excess_share_base {
            problems.push(format!(
                "firm.excess_share_max must be >= firm.excess_share_base, got {} < {}",
                self.excess_share_max, self.excess_share_base
            ));
        }
        at_least(problems, "firm.excess_over_ratio", self.excess_over_ratio, 1.0);
        unit_share(problems, "firm.wage_cap_share", self.wage_cap_share);
        if self.wage_short_days < 1 {
            problems.push("firm.wage_short_days must be >= 1, got 0".to_string());
        }
        unit_share(problems, "firm.stock_offer_share", self.stock_offer_share);
        unit_share(problems, "firm.stock_keep_share", self.stock_keep_share);
        above(problems, "firm.stock_keep_share", self.stock_keep_share, 0.0);
        at_least(problems, "firm.demand_window_days", self.demand_window_days, 1.0);
        at_least(problems, "firm.demand_headroom", self.demand_headroom, 0.0);
        at_least(problems, "firm.min_line_target", self.min_line_target, 0.0);
        at_least(problems, "firm.found_target", self.found_target, 0.0);
        at_least(problems, "firm.stock_buffer_days", self.stock_buffer_days, 0.0);
        at_least(problems, "firm.batch_days", self.batch_days, 0.0);
        at_least(problems, "firm.backlog_days", self.backlog_days, 0.0);
        at_least(problems, "firm.catch_up_days", self.catch_up_days, 0.0);
        at_least(problems, "firm.chronic_bid_boost", self.chronic_bid_boost, 1.0);
        at_least(problems, "firm.chronic_security_weight", self.chronic_security_weight, 0.0);
        at_least(problems, "firm.unsold_stock_days", self.unsold_stock_days, 1.0);
        at_least(problems, "firm.wage_reserve_days", self.wage_reserve_days, 0.0);
        at_least(problems, "firm.growth_window_days", self.growth_window_days, 1.0);
        unit_share(problems, "firm.growth_sell_share", self.growth_sell_share);
        at_least(problems, "firm.margin_push_margin", self.margin_push_margin, 0.0);
        at_least(problems, "firm.margin_push_weight", self.margin_push_weight, 0.0);
        at_least(problems, "firm.margin_push_max", self.margin_push_max, 0.0);
        at_least(problems, "firm.growth_runway_days", self.growth_runway_days, 0.0);
        at_least(problems, "firm.expand_fund_days", self.expand_fund_days, 0.0);
        at_least(problems, "firm.settle_save_days", self.settle_save_days, 0.0);
        unit_share(problems, "firm.found_hold_excess_share", self.found_hold_excess_share);
        at_least(problems, "firm.found_capital", self.found_capital, 0.0);
        at_least(problems, "firm.found_viable_days", self.found_viable_days, 0.0);
        at_least(problems, "firm.rent_offer_share", self.rent_offer_share, 0.0);
        finite(problems, "firm.found_min_margin", self.found_min_margin);
        at_least(problems, "firm.select_want_weight", self.select_want_weight, 0.0);
        at_least(problems, "firm.select_cap_ratio", self.select_cap_ratio, 1.0);
        at_least(problems, "firm.select_gap_runs_max", self.select_gap_runs_max, 0.0);
        unit_share(problems, "firm.owner_reinvest_share", self.owner_reinvest_share);
        unit_share(problems, "firm.found_chance", self.found_chance);
        unit_share(problems, "firm.found_repeat_factor", self.found_repeat_factor);
        unit_share(problems, "firm.found_good_repeat_factor", self.found_good_repeat_factor);
        above(problems, "firm.found_share", self.found_share, 0.0);
        unit_share(problems, "firm.found_share", self.found_share);
        at_least(problems, "firm.found_owner_households", self.found_owner_households, 1.0);
        at_least(problems, "firm.owner_split_cushion_days", self.owner_split_cushion_days, 0.0);
        unit_share(problems, "firm.add_line_chance", self.add_line_chance);
        unit_share(problems, "firm.add_line_factor", self.add_line_factor);
        unit_share(problems, "firm.add_line_chance_max", self.add_line_chance_max);
        at_least(problems, "firm.line_gap_boost", self.line_gap_boost, 0.0);
        at_least(problems, "firm.line_ramp_gap_ratio", self.line_ramp_gap_ratio, 0.0);
        unit_share(problems, "firm.line_ramp_gap_share", self.line_ramp_gap_share);
        unit_share(problems, "firm.gap_step_fast", self.gap_step_fast);
        at_least(problems, "firm.related_input_weight", self.related_input_weight, 0.0);
        at_least(problems, "firm.related_output_weight", self.related_output_weight, 0.0);
        at_least(problems, "firm.related_tag_weight", self.related_tag_weight, 0.0);
        at_least(problems, "firm.related_shared_weight", self.related_shared_weight, 0.0);
        at_least(problems, "firm.unrelated_line_cost", self.unrelated_line_cost, 0.0);
        self.management.validate(problems);
        self.subfirm.validate(problems);
        at_least(problems, "firm.line_demand_share", self.line_demand_share, 0.0);
        at_least(problems, "firm.security_weight", self.security_weight, 0.0);
        at_least(problems, "firm.line_chase_sales", self.line_chase_sales, 0.0);
        unit_share(problems, "firm.line_chase_share", self.line_chase_share);
        unit_share(problems, "firm.last_supplier_burn_share", self.last_supplier_burn_share);
        at_least(problems, "firm.below_cost_offer_days", self.below_cost_offer_days, 0.0);
        unit_share(problems, "firm.thin_demand_ratio", self.thin_demand_ratio);
        at_least(problems, "firm.cash_target_shrink_mult", self.cash_target_shrink_mult, 1.0);
        unit_share(problems, "firm.cash_target_grow_mult", self.cash_target_grow_mult);
        at_least(problems, "firm.price_trend_fall_threshold", self.price_trend_fall_threshold, 0.0);
        unit_share(problems, "firm.share_control_fraction", self.share_control_fraction);
        unit_share(problems, "firm.share_min_fraction", self.share_min_fraction);
        unit_share(problems, "firm.personality_inherit_rate", self.personality_inherit_rate);
        at_least(problems, "firm.aggressive_aim_base", self.aggressive_aim_base, 0.0);
        at_least(problems, "firm.aggressive_aim_slope", self.aggressive_aim_slope, 0.0);
        at_least(problems, "firm.passive_aim_base", self.passive_aim_base, 0.0);
        at_least(problems, "firm.passive_aim_slope", self.passive_aim_slope, 0.0);
        at_least(problems, "firm.goal_save_days", self.goal_save_days, 0.0);
        at_least(problems, "firm.goal_gather_target", self.goal_gather_target, 0.0);
        unit_share(problems, "firm.ask_hold_fraction", self.ask_hold_fraction);
        at_least(problems, "firm.input_shortfall_threshold", self.input_shortfall_threshold, 0.0);
    }
}

/// Managerial complexity tunables.
///
/// A firm's complexity score and the managerial work it costs are worked out
/// in `crate::game::econ_module::management`. Every field has a default
/// constant named `MGMT_*` in the config module.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ManagementConfig {
    /// Bank managerial scale per account (depositors plus loans). Must be
    /// `>= 0`.
    pub bank_scale_per_account: f64,
    /// Bank managerial scale per coin of book (deposits plus loan
    /// principal). Must be `>= 0`.
    pub bank_scale_per_coin: f64,
    /// Exponent on each module's activity scale, `s_i = scale_i ^ exponent`.
    /// Must be above 0 and at most 1, so splitting one scale over more
    /// modules never lowers the summed scale.
    pub scale_exponent: f64,
    /// Coordination weight of a vertically integrated module. Must be `>= 0`.
    pub w_vertical: f64,
    /// Coordination weight of a related module. Must be `>= 0`.
    pub w_related: f64,
    /// Coordination weight of an unrelated module. Must be `>= 0`.
    pub w_unrelated: f64,
    /// Activity scale of an active merchant, border merchant or bank that has
    /// no trade, loans or deposits yet. Must be `>= 0`.
    pub module_scale_floor: f64,
    /// Daily managerial work per point of complexity (gross demand).
    /// Must be `>= 0`.
    pub managerial_work_per_complexity: f64,
    /// Lowest fulfillment. Must be from 0 to 1.
    pub min_fulfillment: f64,
    /// Multiple of the market price a firm bids for managerial work.
    /// Must be `>= 1`.
    pub price_mult: f64,
    /// Most of its coin a firm spends on overhead a day. Must be from 0 to 1.
    pub cash_share: f64,
    /// Fulfillment under which a firm adds no line. Must be from 0 to 1.
    pub expand_min_fulfillment: f64,
}

impl Default for ManagementConfig {
    /// The `MGMT_*` defaults.
    fn default() -> Self {
        Self {
            bank_scale_per_account: MGMT_BANK_SCALE_PER_ACCOUNT,
            bank_scale_per_coin: MGMT_BANK_SCALE_PER_COIN,
            scale_exponent: MGMT_SCALE_EXPONENT,
            w_vertical: MGMT_W_VERTICAL,
            w_related: MGMT_W_RELATED,
            w_unrelated: MGMT_W_UNRELATED,
            module_scale_floor: MGMT_MODULE_SCALE_FLOOR,
            managerial_work_per_complexity: MGMT_WORK_PER_COMPLEXITY,
            min_fulfillment: MGMT_MIN_FULFILLMENT,
            price_mult: MGMT_PRICE_MULT,
            cash_share: MGMT_CASH_SHARE,
            expand_min_fulfillment: MGMT_EXPAND_MIN_FULFILLMENT,
        }
    }
}

impl ManagementConfig {
    /// # Validate
    ///
    /// Appends a problem for each bound a field breaks, see the field docs.
    pub(super) fn validate(&self, problems: &mut Vec<String>) {
        at_least(problems, "firm.management.bank_scale_per_account", self.bank_scale_per_account, 0.0);
        at_least(problems, "firm.management.bank_scale_per_coin", self.bank_scale_per_coin, 0.0);
        if !finite(problems, "firm.management.scale_exponent", self.scale_exponent)
            || self.scale_exponent <= 0.0
            || self.scale_exponent > 1.0
        {
            if self.scale_exponent.is_finite() {
                problems.push(format!(
                    "firm.management.scale_exponent must be above 0 and at most 1, got {}",
                    self.scale_exponent
                ));
            }
        }
        at_least(problems, "firm.management.w_vertical", self.w_vertical, 0.0);
        at_least(problems, "firm.management.w_related", self.w_related, 0.0);
        at_least(problems, "firm.management.w_unrelated", self.w_unrelated, 0.0);
        at_least(problems, "firm.management.module_scale_floor", self.module_scale_floor, 0.0);
        at_least(problems, "firm.management.managerial_work_per_complexity", self.managerial_work_per_complexity, 0.0);
        unit_share(problems, "firm.management.min_fulfillment", self.min_fulfillment);
        at_least(problems, "firm.management.price_mult", self.price_mult, 1.0);
        unit_share(problems, "firm.management.cash_share", self.cash_share);
        unit_share(problems, "firm.management.expand_min_fulfillment", self.expand_min_fulfillment);
    }
}

/// Subfirm, holding-company, acquisition, liability, and off-market supply tunables.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SubfirmConfig {
    /// Minimum direct stake at which a held firm counts as an overseen subfirm
    /// (keeping tiny passive portfolio stakes from triggering `oversight_base_cost`).
    pub oversight_min_stake: f64,
    /// High base complexity cost once a firm oversees at least one subfirm.
    pub oversight_base_cost: f64,
    /// Flat oversight complexity added per overseen subfirm.
    pub oversight_per_child: f64,
    /// Multiplier on `child.own_complexity * effective_control^oversight_control_exp`.
    pub oversight_scale_k: f64,
    /// Exponent on `effective_control` in parent oversight complexity.
    pub oversight_control_exp: f64,
    /// Minimum parent complexity before a spin-off is considered.
    pub spinoff_min_complexity: f64,
    /// Required fractional complexity reduction (`new_parent + oversight < current * (1 - margin)`).
    pub spinoff_margin: f64,
    /// Consecutive days spin-off savings must hold before executing.
    pub spinoff_confirm_days: u32,
    /// Cooldown days after a spin-off before the parent can spin off again.
    pub spinoff_cooldown_days: u32,
    /// Quick stand-up startup capital multiplier for parent-founded subsidiaries.
    pub direct_found_standup_mult: f64,
    /// Initial production target multiplier for parent-founded subsidiaries.
    pub direct_found_target_mult: f64,
    /// Minimum parent complexity before directly founding a new subsidiary.
    pub direct_found_min_complexity: f64,
    /// Required fractional complexity advantage of subsidiary oversight over internal expansion.
    pub direct_found_margin: f64,
    /// Cooldown days after directly founding a subsidiary before the parent may found another.
    pub direct_found_cooldown_days: u32,
    /// Oversight-complexity credit per vertical supply link between a new subsidiary
    /// and its parent's (remaining) lines, scaled by the parent's desired integration
    /// \`(centralization + 1) / 2\`. Lets centralized parents form integrated vertical
    /// arms even though their oversight is heavier than a holding company's.
    pub vertical_integration_credit: f64,
    /// Weight on vertical supply fit (upstream supplier / downstream customer links)
    /// when a parent picks which process to found directly, scaled by desired integration.
    pub direct_found_vertical_weight: f64,
    /// Runway threshold (days of running cost) below which a firm is distressed for rescue buyouts.
    pub rescue_min_runway_days: f64,
    /// Maximum fraction of an investor's spare coin spent on a single rescue capital injection.
    pub rescue_max_cash_share: f64,
    /// Cooldown days after a rescue buyout before the buyer or target participates in another.
    pub rescue_cooldown_days: u32,
    /// Minimum `effective_control` at which a parent bails out a starving child.
    pub bailout_control_threshold: f64,
    /// Maximum fraction of a parent's spare coin transferred in a single bailout.
    pub bailout_max_cash_share: f64,
    /// Minimum `effective_control` at which children absorb a collapsing parent's uncovered losses.
    pub liability_control_threshold: f64,
    /// Minimum `effective_control` for moderate-tie first-dibs off-market trades.
    pub first_dibs_min_control: f64,
    /// Minimum `effective_control` for highly integrated direct internal transfers.
    pub internal_transfer_min_control: f64,
}

impl Default for SubfirmConfig {
    fn default() -> Self {
        Self {
            oversight_min_stake: 0.20,
            oversight_base_cost: 12.0,
            oversight_per_child: 1.5,
            oversight_scale_k: 0.20,
            oversight_control_exp: 1.5,
            spinoff_min_complexity: 30.0,
            spinoff_margin: 0.10,
            spinoff_confirm_days: 5,
            spinoff_cooldown_days: 30,
            direct_found_standup_mult: 2.5,
            direct_found_target_mult: 2.0,
            direct_found_min_complexity: 35.0,
            direct_found_margin: 0.15,
            direct_found_cooldown_days: 60,
            vertical_integration_credit: 6.0,
            direct_found_vertical_weight: 3.0,
            rescue_min_runway_days: 3.0,
            rescue_max_cash_share: 0.30,
            rescue_cooldown_days: 30,
            bailout_control_threshold: 0.55,
            bailout_max_cash_share: 0.25,
            liability_control_threshold: 0.55,
            first_dibs_min_control: 0.30,
            internal_transfer_min_control: 0.75,
        }
    }
}


/// Inverted & mutual firm structure tunables (Partnerships, Associations,
/// Trusts, Cooperatives, and Guilds).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MutualConfig {
    /// Minimum mutual ownership (direct + owner look-through) in BOTH directions
    /// for two firms to qualify as a Partnership.
    pub partnership_min_mutual_stake: f64,
    /// Minimum mutual ownership in both directions for two partners to merge voluntarily.
    pub partnership_merge_min_mutual_stake: f64,
    /// Minimum firm age (days) before a voluntary partnership merger is allowed.
    pub partnership_merge_min_days: u32,
    /// Minimum number of same-industry firms sharing small mutual ownership for an Association.
    pub association_min_members: usize,
    /// Minimum mutual ownership (including owner look-through) between an Association and its members.
    pub association_min_mutual_stake: f64,
    /// Minimum number of same-industry firms for a Trust.
    pub trust_min_members: usize,
    /// Minimum mutual ownership (including owner look-through) for a Trust (or Association -> Trust upgrade).
    pub trust_min_mutual_stake: f64,
    /// Minimum live `centralization` of a hub firm for it to want to form or lead an Association.
    pub association_hub_min_centralization: f64,
    /// Minimum live `centralization` of a candidate member firm to tolerate joining an
    /// Association. Moderately decentralizing firms down to this floor may join; strongly
    /// decentralizing firms refuse.
    pub association_min_centralization: f64,
    /// Fraction of each founding member firm's own coin purse contributed when 3+ mutually
    /// invested firms co-found a new Association (relative, so it scales with coin levels).
    pub cofound_purse_fraction: f64,
    /// Minimum days between Association co-foundings in the same industry.
    pub association_cofound_cooldown_days: u32,
    /// Minimum live `centralization` required of both the hub and each member for a Trust.
    /// Decentralizing firms (`centralization < 0`) never form or join a Trust.
    pub trust_min_centralization: f64,
    /// Minimum ownership fraction held collectively by worker pops producing a labor good used
    /// by the firm for the firm to qualify as a Cooperative (a supermajority, `>= 2/3`).
    pub cooperative_min_worker_stake: f64,
    /// Minimum number of distinct worker-pop owners producing a labor good used by the firm
    /// for the firm to qualify as a Cooperative.
    pub cooperative_min_worker_owners: usize,
    /// Minimum ownership fraction held by pops crafting in the same industry as the firm
    /// for the firm to qualify as a Guild.
    pub guild_min_craft_stake: f64,
    /// Minimum number of distinct same-industry craft-pop owners for the firm to qualify as a
    /// Guild (a solo craftsman's workshop never becomes a Guild).
    pub guild_min_craft_owners: usize,
    /// A Cooperative or Guild may not have any single pop holding more than this fraction of
    /// its shares (a single pop holding a majority keeps the firm from qualifying).
    pub mutual_max_single_pop_share: f64,
    /// Default per-member share cap when forming a membership-restricted firm.
    pub default_max_shares_per_member: f64,
    /// Fraction of a profitable member firm's daily profit paid as dues into its group firm.
    pub dues_rate: f64,
    /// Maximum fraction of a group firm's spare coin transferred to prop up a viable squeezed member.
    pub support_max_cash_share: f64,
    /// Cooldown days after a member receives group liquidity support.
    pub support_cooldown_days: u32,
    /// Cash runway threshold (days of running cost) below which a viable member may receive support.
    pub support_min_runway_days: f64,
    /// Daily price drift pressure rate toward an Association's own price (weaker).
    pub association_price_drift: f64,
    /// Daily price drift pressure rate toward a Guild's own price (weaker).
    pub guild_price_drift: f64,
    /// Daily price drift pressure rate toward a Trust's own price (stronger).
    pub trust_price_drift: f64,
    /// An owner (pop or firm) of firm A counts its own shares of firm B toward
    /// A's look-through stake in B only if it holds strictly more than this
    /// fraction of A. Default 0.20, matching OwnershipGraph's controlling stake.
    pub owner_lookthrough_min_stake: f64,
    /// Owner look-through threshold used only for Partnerships: an owner of firm A
    /// counts its shares of firm B toward a Partnership between A and B only if it
    /// holds strictly more than this fraction of A. Default 0.50 (majority owner).
    pub partnership_owner_lookthrough_min_stake: f64,
}

impl Default for MutualConfig {
    fn default() -> Self {
        Self {
            partnership_min_mutual_stake: 0.40,
            partnership_merge_min_mutual_stake: 0.40,
            partnership_merge_min_days: 30,
            association_min_members: 3,
            association_min_mutual_stake: 0.05,
            trust_min_members: 3,
            trust_min_mutual_stake: 0.20,
            association_hub_min_centralization: 0.0,
            association_min_centralization: -0.35,
            trust_min_centralization: 0.20,
            cofound_purse_fraction: 0.03,
            association_cofound_cooldown_days: 30,
            cooperative_min_worker_stake: 2.0 / 3.0,
            cooperative_min_worker_owners: 3,
            guild_min_craft_stake: 0.35,
            guild_min_craft_owners: 3,
            mutual_max_single_pop_share: 0.50,
            default_max_shares_per_member: 1.0,
            dues_rate: 0.05,
            support_max_cash_share: 0.25,
            support_cooldown_days: 10,
            support_min_runway_days: 2.0,
            association_price_drift: 0.03,
            guild_price_drift: 0.04,
            trust_price_drift: 0.12,
            owner_lookthrough_min_stake: 0.20,
            partnership_owner_lookthrough_min_stake: 0.50,
        }
    }
}

impl SubfirmConfig {
    pub(super) fn validate(&self, problems: &mut Vec<String>) {
        unit_share(problems, "firm.subfirm.oversight_min_stake", self.oversight_min_stake);
        at_least(problems, "firm.subfirm.oversight_base_cost", self.oversight_base_cost, 0.0);
        at_least(problems, "firm.subfirm.oversight_per_child", self.oversight_per_child, 0.0);
        at_least(problems, "firm.subfirm.oversight_scale_k", self.oversight_scale_k, 0.0);
        at_least(problems, "firm.subfirm.oversight_control_exp", self.oversight_control_exp, 0.0);
        at_least(problems, "firm.subfirm.spinoff_min_complexity", self.spinoff_min_complexity, 0.0);
        unit_share(problems, "firm.subfirm.spinoff_margin", self.spinoff_margin);
        at_least(problems, "firm.subfirm.direct_found_standup_mult", self.direct_found_standup_mult, 1.0);
        at_least(problems, "firm.subfirm.direct_found_target_mult", self.direct_found_target_mult, 1.0);
        at_least(problems, "firm.subfirm.direct_found_min_complexity", self.direct_found_min_complexity, 0.0);
        unit_share(problems, "firm.subfirm.direct_found_margin", self.direct_found_margin);
        at_least(problems, "firm.subfirm.vertical_integration_credit", self.vertical_integration_credit, 0.0);
        at_least(problems, "firm.subfirm.direct_found_vertical_weight", self.direct_found_vertical_weight, 0.0);
        at_least(problems, "firm.subfirm.rescue_min_runway_days", self.rescue_min_runway_days, 0.0);
        unit_share(problems, "firm.subfirm.rescue_max_cash_share", self.rescue_max_cash_share);
        unit_share(problems, "firm.subfirm.bailout_control_threshold", self.bailout_control_threshold);
        unit_share(problems, "firm.subfirm.bailout_max_cash_share", self.bailout_max_cash_share);
        unit_share(problems, "firm.subfirm.liability_control_threshold", self.liability_control_threshold);
        unit_share(problems, "firm.subfirm.first_dibs_min_control", self.first_dibs_min_control);
        unit_share(problems, "firm.subfirm.internal_transfer_min_control", self.internal_transfer_min_control);
    }
}

#[cfg(test)]
mod config_should {
    use super::*;

    fn message(cfg: GameConfig) -> String {
        cfg.validate().unwrap_err().to_string()
    }

    #[test]
    fn default_config_passes() {
        GameConfig::default().validate().expect("default");
    }

    #[test]
    fn start_the_add_line_chance_at_ten_percent_and_halve_it_per_extra_line_by_default() {
        let cfg = GameConfig::default();
        assert_eq!(cfg.firm.add_line_chance, 0.10);
        assert_eq!(cfg.firm.add_line_factor, 0.5);
        assert_eq!(cfg.firm.related_input_weight, 6.0);
        assert_eq!(cfg.firm.related_output_weight, 6.0);
        assert_eq!(cfg.firm.related_tag_weight, 2.0);
        assert_eq!(cfg.firm.related_shared_weight, 1.25);
        assert_eq!(cfg.firm.unrelated_line_cost, 0.0);
        assert_eq!(cfg.firm.line_drop_days, 30);
        assert_eq!(cfg.firm.line_demand_share, 1.0);
        assert_eq!(cfg.firm.security_weight, 4.0);
        assert_eq!(cfg.firm.line_chase_share, 0.5);
        assert_eq!(cfg.firm.line_ramp_days, 30);
    }

    #[test]
    fn default_pop_experience_to_a_small_share_and_reject_a_bad_one() {
        assert_eq!(GameConfig::default().tech.pop_experience_rate, 0.001);
        for rate in [-0.1, f64::NAN, f64::INFINITY] {
            let mut cfg = GameConfig::default();
            cfg.tech.pop_experience_rate = rate;
            let msg = message(cfg);
            assert!(msg.contains("tech.pop_experience_rate"), "{msg}");
        }
        let mut cfg = GameConfig::default();
        cfg.tech.pop_experience_rate = 0.0;
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn reject_a_bad_line_setting() {
        let cases: [(&str, fn(&mut FirmConfig)); 11] = [
            ("firm.add_line_chance", |firm| firm.add_line_chance = 1.5),
            ("firm.add_line_factor", |firm| firm.add_line_factor = -0.1),
            ("firm.related_input_weight", |firm| firm.related_input_weight = -1.0),
            ("firm.related_output_weight", |firm| firm.related_output_weight = f64::NAN),
            ("firm.related_tag_weight", |firm| firm.related_tag_weight = -1.0),
            ("firm.related_shared_weight", |firm| firm.related_shared_weight = -1.0),
            ("firm.unrelated_line_cost", |firm| firm.unrelated_line_cost = -1.0),
            ("firm.line_demand_share", |firm| firm.line_demand_share = -1.0),
            ("firm.security_weight", |firm| firm.security_weight = -1.0),
            ("firm.line_chase_share", |firm| firm.line_chase_share = 1.5),
            ("firm.line_chase_sales", |firm| firm.line_chase_sales = -1.0),
        ];
        for (key, set) in cases {
            let mut cfg = GameConfig::default();
            set(&mut cfg.firm);
            let msg = message(cfg);
            assert!(msg.contains(key), "{msg}");
        }
    }

    #[test]
    fn split_after_ten_days_and_only_from_twenty_five_households_by_default() {
        let cfg = GameConfig::default();
        assert_eq!(cfg.pop.labor_split_wait_days, 10);
        assert_eq!(cfg.pop.split_min_households, 25.0);
        assert_eq!(cfg.pop.labor_split_share, 0.1);
        assert_eq!(cfg.firm.found_share, 0.1);
    }

    #[test]
    fn above_rejects_zero_and_a_non_finite() {
        let mut cfg = GameConfig::default();
        cfg.pop.childhood_years = 0.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.childhood_years"), "{msg}");
        assert!(msg.contains("must be > 0"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.labor.time_per_labor = f64::NAN;
        let msg = message(cfg);
        assert!(msg.contains("labor.time_per_labor"), "{msg}");
        assert!(msg.contains("must be finite"), "{msg}");
        assert!(!msg.contains("must be > 0"), "{msg}");
    }

    #[test]
    fn unit_share_rejects_outside_zero_to_one_and_accepts_the_ends() {
        let mut cfg = GameConfig::default();
        cfg.pop.child_sex_ratio = -0.1;
        let msg = message(cfg);
        assert!(msg.contains("pop.child_sex_ratio"), "{msg}");
        assert!(msg.contains("must be from 0 to 1"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.salability_default = 1.1;
        let msg = message(cfg);
        assert!(msg.contains("market.salability_default"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.child_sex_ratio = 0.0;
        cfg.pop.partnership_trend = 1.0;
        cfg.validate().expect("share ends");
    }

    #[test]
    fn desire_share_minimum_divisor_is_zero_or_at_least_one() {
        let mut cfg = GameConfig::default();
        cfg.pop.desire_share_minimum_divisor = 0.5;
        let msg = message(cfg);
        assert!(msg.contains("pop.desire_share_minimum_divisor"), "{msg}");
        assert!(msg.contains("must be 0 or >= 1"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.desire_share_minimum_divisor = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.desire_share_minimum_divisor"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.desire_share_minimum_divisor = f64::NAN;
        let msg = message(cfg);
        assert!(msg.contains("must be finite"), "{msg}");
        assert!(!msg.contains("must be 0 or >= 1"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.desire_share_minimum_divisor = 0.0;
        cfg.validate().expect("off");

        let mut cfg = GameConfig::default();
        cfg.pop.desire_share_minimum_divisor = 1.0;
        cfg.validate().expect("one");
    }

    #[test]
    fn turn_length_must_be_at_least_one() {
        let mut cfg = GameConfig::default();
        cfg.pop.turn_length = 0.5;
        let msg = message(cfg);
        assert!(msg.contains("pop.turn_length"), "{msg}");
        assert!(msg.contains("must be >= 1"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.turn_length = 1.0;
        cfg.validate().expect("one turn a year");
    }

    #[test]
    fn price_gain_must_be_above_zero_and_price_cap_at_most_one() {
        let mut cfg = GameConfig::default();
        cfg.market.price_gain = 0.0;
        let msg = message(cfg);
        assert!(msg.contains("market.price_gain"), "{msg}");
        assert!(msg.contains("must be > 0"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.price_cap = 1.1;
        let msg = message(cfg);
        assert!(msg.contains("market.price_cap"), "{msg}");
        assert!(msg.contains("must be <= 1"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.price_cap = 0.0;
        let msg = message(cfg);
        assert!(msg.contains("must be > 0"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.price_gain = 0.05;
        cfg.market.price_cap = 1.0;
        cfg.validate().expect("band ends");
    }

    #[test]
    fn cost_margin_must_be_at_least_zero() {
        let mut cfg = GameConfig::default();
        cfg.market.cost_margin = -0.1;
        let msg = message(cfg);
        assert!(msg.contains("market.cost_margin"), "{msg}");
        assert!(msg.contains("must be >= 0"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.cost_margin = 0.0;
        cfg.validate().expect("no margin");
    }

    #[test]
    fn unsold_fall_must_be_a_unit_share() {
        let mut cfg = GameConfig::default();
        cfg.market.unsold_fall = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("market.unsold_fall"), "{msg}");
        assert!(msg.contains("must be from 0 to 1"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.unsold_fall = 0.0;
        cfg.validate().expect("no fall");
    }

    #[test]
    fn the_soft_age_keys_must_be_in_range() {
        let mut cfg = GameConfig::default();
        cfg.market.soft_age_ref_days = 0.0;
        assert!(message(cfg).contains("market.soft_age_ref_days"));

        let mut cfg = GameConfig::default();
        cfg.market.soft_age_min_scale = 0.0;
        assert!(message(cfg).contains("market.soft_age_min_scale"));

        let mut cfg = GameConfig::default();
        cfg.market.soft_age_max_scale = 0.1;
        assert!(message(cfg).contains("market.soft_age_max_scale"));

        let mut cfg = GameConfig::default();
        cfg.market.soft_age_sale_weight = 1.5;
        assert!(message(cfg).contains("market.soft_age_sale_weight"));

        let mut cfg = GameConfig::default();
        cfg.firm.stock_buffer_days = -1.0;
        assert!(message(cfg).contains("firm.stock_buffer_days"));

        let mut cfg = GameConfig::default();
        cfg.firm.found_target = -1.0;
        assert!(message(cfg).contains("firm.found_target"));

        let mut cfg = GameConfig::default();
        cfg.firm.batch_days = -1.0;
        assert!(message(cfg).contains("firm.batch_days"));
    }

    #[test]
    fn soft_fall_share_must_be_a_unit_share() {
        let mut cfg = GameConfig::default();
        cfg.market.soft_fall_share = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("market.soft_fall_share"), "{msg}");
        assert!(msg.contains("must be from 0 to 1"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.soft_fall_share = 0.0;
        cfg.validate().expect("no share");
    }

    #[test]
    fn price_stab_weight_and_tick_must_not_be_negative() {
        let mut cfg = GameConfig::default();
        cfg.market.price_stab_weight = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("market.price_stab_weight"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.price_tick = -0.001;
        let msg = message(cfg);
        assert!(msg.contains("market.price_tick"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.market.price_stab_weight = 0.0;
        cfg.market.price_tick = 0.0;
        cfg.validate().expect("no slowing");
    }

    #[test]
    fn owner_wage_must_be_at_least_zero_and_profit_share_a_unit_share() {
        let mut cfg = GameConfig::default();
        cfg.firm.owner_wage_basic_days = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("firm.owner_wage_basic_days"), "{msg}");
        assert!(msg.contains("must be >= 0"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.dividend_buffer_days = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("firm.dividend_buffer_days"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.excess_share_base = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("firm.excess_share_base"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.owner_profit_share = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("firm.owner_profit_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.stock_offer_share = -0.1;
        let msg = message(cfg);
        assert!(msg.contains("firm.stock_offer_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.stock_keep_share = 0.0;
        let msg = message(cfg);
        assert!(msg.contains("firm.stock_keep_share"), "{msg}");

        for (name, change) in [
            ("firm.demand_window_days", (|cfg: &mut GameConfig| cfg.firm.demand_window_days = 0.5) as fn(&mut GameConfig)),
            ("firm.demand_headroom", |cfg| cfg.firm.demand_headroom = -0.1),
            ("firm.min_line_target", |cfg| cfg.firm.min_line_target = -1.0),
            ("firm.unsold_stock_days", |cfg| cfg.firm.unsold_stock_days = 0.5),
            ("firm.wage_reserve_days", |cfg| cfg.firm.wage_reserve_days = -1.0),
            ("firm.growth_window_days", |cfg| cfg.firm.growth_window_days = 0.5),
            ("firm.growth_sell_share", |cfg| cfg.firm.growth_sell_share = 1.5),
            ("firm.growth_runway_days", |cfg| cfg.firm.growth_runway_days = -1.0),
            ("firm.margin_push_margin", |cfg| cfg.firm.margin_push_margin = -1.0),
            ("firm.margin_push_weight", |cfg| cfg.firm.margin_push_weight = -0.1),
            ("firm.margin_push_max", |cfg| cfg.firm.margin_push_max = -0.1),
        ] {
            let mut cfg = GameConfig::default();
            change(&mut cfg);
            let msg = message(cfg);
            assert!(msg.contains(name), "{msg}");
        }

        let mut cfg = GameConfig::default();
        cfg.firm.owner_wage_basic_days = 0.0;
        cfg.firm.owner_profit_share = 1.0;
        cfg.firm.stock_offer_share = 1.0;
        cfg.validate().expect("no wage, all profit, and all stock");
    }

    #[test]
    fn offer_keys_must_keep_a_window_and_a_share_above_zero() {
        let mut cfg = GameConfig::default();
        cfg.pop.offer_window_days = 0;
        let msg = message(cfg);
        assert!(msg.contains("pop.offer_window_days"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.offer_cut = 0.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.offer_cut"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.offer_scale_min = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("pop.offer_scale_min"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.offer_sold_share = -0.1;
        let msg = message(cfg);
        assert!(msg.contains("pop.offer_sold_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.craft_unsold_cut = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("pop.craft_unsold_cut"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.craft_window_days = 0;
        let msg = message(cfg);
        assert!(msg.contains("pop.craft_window_days"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.plan_max_steps = 0;
        let msg = message(cfg);
        assert!(msg.contains("pop.plan_max_steps"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.plan_step_share = 0.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.plan_step_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.craft_cut = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("pop.craft_cut"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.swap_price_share = 1.2;
        let msg = message(cfg);
        assert!(msg.contains("pop.swap_price_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.switch_share = 1.2;
        let msg = message(cfg);
        assert!(msg.contains("pop.switch_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.owner_luxury_save_step_days = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.owner_luxury_save_step_days"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.found_capital = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("firm.found_capital"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.found_viable_days = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("firm.found_viable_days"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.select_cap_ratio = 0.5;
        assert!(message(cfg).contains("firm.select_cap_ratio"));
        let mut cfg = GameConfig::default();
        cfg.firm.owner_reinvest_share = -0.5;
        assert!(message(cfg).contains("firm.owner_reinvest_share"));
        let mut cfg = GameConfig::default();
        cfg.firm.found_chance = 1.5;
        assert!(message(cfg).contains("firm.found_chance"));

        let mut cfg = GameConfig::default();
        cfg.firm.found_min_margin = f64::NAN;
        let msg = message(cfg);
        assert!(msg.contains("firm.found_min_margin"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.found_share = 0.0;
        let msg = message(cfg);
        assert!(msg.contains("firm.found_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.found_share = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("firm.found_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.split_min_households = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.split_min_households"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.subsistence_stock_days = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.subsistence_stock_days"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.offer_window_days = 1;
        cfg.pop.offer_cut = 1.0;
        cfg.pop.offer_scale_min = 1.0;
        cfg.validate().expect("a one-day window that never cuts");
    }

    #[test]
    fn starting_coin_days_must_be_at_least_zero() {
        let mut cfg = GameConfig::default();
        cfg.pop.starting_coin_days = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.starting_coin_days"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.pop.starting_coin_days = 0.0;
        cfg.validate().expect("no starting coin");
    }

    #[test]
    fn last_supplier_burn_share_is_a_unit_share_and_offer_days_not_negative() {
        let mut cfg = GameConfig::default();
        cfg.firm.last_supplier_burn_share = 1.5;
        let msg = message(cfg);
        assert!(msg.contains("firm.last_supplier_burn_share"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.below_cost_offer_days = -1.0;
        let msg = message(cfg);
        assert!(msg.contains("firm.below_cost_offer_days"), "{msg}");

        let mut cfg = GameConfig::default();
        cfg.firm.last_supplier_hold_days = 0;
        cfg.firm.last_supplier_burn_share = 0.0;
        cfg.firm.below_cost_offer_days = 0.0;
        cfg.validate().expect("holds off");
    }

    #[test]
    fn deal_keys_reject_negatives_and_a_floor_outside_its_range() {
        let mut cfg = GameConfig::default();
        cfg.deal.step = -0.01;
        cfg.deal.pick_price_floor = 0.0;
        cfg.deal.band = 0.0;
        cfg.deal.pull_cap = f64::NAN;
        cfg.deal.bid_start_max = 0.9;
        cfg.deal.recenter_rate = 1.5;
        cfg.market.core_weight = -1.0;
        cfg.deal.step_max = -0.1;
        cfg.deal.overbid_margin = -0.05;
        cfg.deal.overbid_step = f64::NAN;
        let msg = message(cfg);
        for key in [
            "deal.step",
            "deal.pick_price_floor",
            "deal.band",
            "deal.pull_cap",
            "deal.bid_start_max",
            "deal.recenter_rate",
            "market.core_weight",
            "deal.step_max",
            "deal.overbid_margin",
            "deal.overbid_step",
        ] {
            assert!(msg.contains(key), "{msg}");
        }
        let mut cfg = GameConfig::default();
        cfg.deal.pick_price_floor = 1.5;
        assert!(message(cfg).contains("deal.pick_price_floor"));
        let mut cfg = GameConfig::default();
        cfg.deal.enabled = true;
        cfg.deal.random_tries = 0;
        cfg.deal.pick_price_floor = 1.0;
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn load_the_deal_section_from_toml() {
        let cfg = GameConfig::load_from_toml("[deal]\nenabled = true\nstep = 0.02\n").unwrap();
        assert!(cfg.deal.enabled);
        assert_eq!(cfg.deal.step, 0.02);
        assert_eq!(cfg.deal.pull_rate, DEAL_PULL_RATE);
        // A failed meeting moves a bid more than a step.
        assert!(DEAL_STEP_MAX > DEAL_STEP);
        assert_eq!(DEAL_OVERBID_STEP, DEAL_STEP);
        let cfg = GameConfig::load_from_toml(
            "[deal]\nstep_max = 0.1\noverbid_margin = 0.08\noverbid_step = 0.02\n",
        )
        .unwrap();
        assert_eq!(cfg.deal.step_max, 0.1);
        assert_eq!(cfg.deal.overbid_margin, 0.08);
        assert_eq!(cfg.deal.overbid_step, 0.02);
        let cfg = GameConfig::load_from_toml("[deal]\nrecenter_rate = 0.5\n[market]\ncore_weight = 0.25\n").unwrap();
        assert_eq!(cfg.deal.recenter_rate, 0.5);
        assert_eq!(cfg.market.core_weight, 0.25);
        assert_eq!(GameConfig::default().deal.recenter_rate, DEAL_RECENTER_RATE);
        assert_eq!(GameConfig::default().market.core_weight, CORE_WEIGHT);
        let mut cfg = GameConfig::default();
        cfg.deal.recenter_rate = 0.0;
        cfg.market.core_weight = 0.0;
        assert!(cfg.validate().is_ok());
        let cfg = GameConfig::load_from_toml("[market]\nno_trade_damp = 0.5\n").unwrap();
        assert_eq!(cfg.market.no_trade_damp, 0.5);
        assert_eq!(GameConfig::default().market.no_trade_damp, NO_TRADE_DAMP);
        let mut cfg = GameConfig::default();
        cfg.market.no_trade_damp = 1.5;
        assert!(message(cfg).contains("market.no_trade_damp"));
        let mut cfg = GameConfig::default();
        cfg.market.no_trade_damp = 0.0;
        assert!(cfg.validate().is_ok());
        let mut cfg = GameConfig::default();
        cfg.deal.step = 0.02;
        cfg.deal.step_max = 0.02;
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn load_and_check_the_producer_quote_keys() {
        let cfg = GameConfig::default();
        assert_eq!(cfg.deal.quote_margin, DEAL_QUOTE_MARGIN);
        assert!(cfg.deal.min_wear > 0.0);
        let cfg = GameConfig::load_from_toml("[deal]\nquote_margin = 0.05\nmin_wear = 0.005\nmargin_window_days = 20\n").unwrap();
        assert_eq!(cfg.deal.quote_margin, 0.05);
        assert_eq!(cfg.deal.min_wear, 0.005);
        assert_eq!(cfg.deal.margin_window_days, 20);
        let mut cfg = GameConfig::default();
        cfg.deal.min_wear = 0.0;
        cfg.deal.taper_floor = 1.5;
        cfg.deal.margin_window_days = 0;
        cfg.deal.producer_pull = -0.1;
        let msg = message(cfg);
        for key in ["deal.min_wear", "deal.taper_floor", "deal.margin_window_days", "deal.producer_pull"] {
            assert!(msg.contains(key), "{msg}");
        }
    }

    #[test]
    fn load_and_check_the_quote_pull_and_fill_keys() {
        let cfg = GameConfig::default();
        assert_eq!(cfg.deal.fill_balance, DEAL_FILL_BALANCE);
        assert_eq!(cfg.deal.fill_pull_max, DEAL_FILL_PULL_MAX);
        assert!(cfg.deal.fill_pull_max < cfg.deal.step_max);
        let cfg = GameConfig::load_from_toml("[deal]\nfill_balance = 0.8\nquote_pull_strength = 0.25\n").unwrap();
        assert_eq!(cfg.deal.fill_balance, 0.8);
        assert_eq!(cfg.deal.quote_pull_strength, 0.25);
        let mut cfg = GameConfig::default();
        cfg.deal.fill_balance = 1.0;
        cfg.deal.fill_rate = 0.0;
        cfg.deal.quote_pull_strength = 1.5;
        cfg.deal.quote_pull_scale = 0.0;
        cfg.deal.fill_pull_max = -0.1;
        let msg = message(cfg);
        for key in ["deal.fill_balance", "deal.fill_rate", "deal.quote_pull_strength", "deal.quote_pull_scale", "deal.fill_pull_max"] {
            assert!(msg.contains(key), "{msg}");
        }
        let mut cfg = GameConfig::default();
        cfg.deal.quote_pull_strength = 0.0;
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn load_and_check_the_reserve_bid_keys() {
        let cfg = GameConfig::default();
        assert_eq!(cfg.deal.reserve_bid_rate, DEAL_RESERVE_BID_RATE);
        assert_eq!(cfg.deal.reserve_bid_max, DEAL_RESERVE_BID_MAX);
        let cfg = GameConfig::load_from_toml("[deal]\nreserve_bid_rate = 0.25\nreserve_bid_max = 0.5\n").unwrap();
        assert_eq!(cfg.deal.reserve_bid_rate, 0.25);
        assert_eq!(cfg.deal.reserve_bid_max, 0.5);
        let mut cfg = GameConfig::default();
        cfg.deal.reserve_bid_rate = -0.1;
        cfg.deal.reserve_bid_max = f64::NAN;
        let msg = message(cfg);
        for key in ["deal.reserve_bid_rate", "deal.reserve_bid_max"] {
            assert!(msg.contains(key), "{msg}");
        }
        let mut cfg = GameConfig::default();
        cfg.deal.reserve_bid_max = 0.0;
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn load_and_check_the_excess_payout_and_reserve_floor_keys() {
        let cfg = GameConfig::default();
        assert_eq!(cfg.firm.excess_profit_multiple, EXCESS_PROFIT_MULTIPLE);
        assert_eq!(cfg.firm.excess_share_base, EXCESS_SHARE_BASE);
        assert_eq!(cfg.firm.reserve_coin_share, 0.25);
        assert_eq!(cfg.firm.reserve_floor_days, FIRM_RESERVE_FLOOR_DAYS);
        let cfg = GameConfig::load_from_toml(
            "[firm]\nexcess_profit_multiple = 2.0\nexcess_share_base = 0.2\nreserve_floor_days = 4.0\n",
        )
        .unwrap();
        assert_eq!(cfg.firm.excess_profit_multiple, 2.0);
        assert_eq!(cfg.firm.excess_share_base, 0.2);
        assert_eq!(cfg.firm.reserve_floor_days, 4.0);
        let mut cfg = GameConfig::default();
        cfg.firm.excess_profit_multiple = -1.0;
        cfg.firm.excess_share_ratio = -0.1;
        cfg.firm.reserve_floor_days = f64::NAN;
        let msg = cfg.validate().unwrap_err().to_string();
        for key in ["firm.excess_profit_multiple", "firm.excess_share_ratio", "firm.reserve_floor_days"] {
            assert!(msg.contains(key), "{key}: {msg}");
        }
        let mut cfg = GameConfig::default();
        cfg.firm.reserve_floor_days = -1.0;
        assert!(cfg.validate().unwrap_err().to_string().contains("firm.reserve_floor_days"));
    }

    #[test]
    fn load_and_check_the_zero_sale_and_catch_up_keys() {
        let cfg = GameConfig::default();
        assert_eq!(cfg.deal.zero_sale_days, DEAL_ZERO_SALE_DAYS);
        assert_eq!(cfg.firm.catch_up_days, FIRM_CATCH_UP_DAYS);
        assert_eq!(cfg.firm.backlog_days, FIRM_BACKLOG_DAYS);
        let cfg = GameConfig::load_from_toml(
            "[deal]\nzero_sale_days = 3\n[firm]\ncatch_up_days = 0.5\nbacklog_days = 4.0\n",
        )
        .unwrap();
        assert_eq!(cfg.deal.zero_sale_days, 3);
        assert_eq!(cfg.firm.catch_up_days, 0.5);
        assert_eq!(cfg.firm.backlog_days, 4.0);
        let mut cfg = GameConfig::default();
        cfg.firm.catch_up_days = -1.0;
        assert!(cfg.validate().unwrap_err().to_string().contains("firm.catch_up_days"));
        let mut cfg = GameConfig::default();
        cfg.firm.backlog_days = 0.0;
        cfg.firm.catch_up_days = 0.0;
        cfg.deal.zero_sale_days = 0;
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn load_and_check_the_input_buffer_and_reserve_keys() {
        let cfg = GameConfig::default();
        assert_eq!(cfg.firm.input_buffer_base, FIRM_BUY_PAD);
        assert_eq!(cfg.firm.input_buffer_short, FIRM_INPUT_BUFFER_SHORT);
        assert_eq!(cfg.firm.input_buffer_hold_days, FIRM_INPUT_BUFFER_HOLD_DAYS);
        assert_eq!(cfg.firm.reserve_coin_share, FIRM_RESERVE_COIN_SHARE);
        assert_eq!(cfg.firm.dividend_buffer_days, 10.0);
        let cfg = GameConfig::load_from_toml("[firm]\ninput_buffer_short = 0.25\nreserve_coin_share = 0.3\n").unwrap();
        assert_eq!(cfg.firm.input_buffer_short, 0.25);
        assert_eq!(cfg.firm.reserve_coin_share, 0.3);
        let mut cfg = GameConfig::default();
        cfg.firm.input_buffer_base = -0.1;
        cfg.firm.input_buffer_short = f64::INFINITY;
        cfg.firm.input_buffer_hold_days = -1.0;
        cfg.firm.reserve_coin_share = 1.5;
        let msg = message(cfg);
        for key in ["firm.input_buffer_base", "firm.input_buffer_short", "firm.input_buffer_hold_days", "firm.reserve_coin_share"] {
            assert!(msg.contains(key), "{msg}");
        }
    }

    #[test]
    fn validate_reports_every_failure() {
        let mut cfg = GameConfig::default();
        cfg.pop.adulthood_years = 0.0;
        cfg.market.price_gain = 0.0;
        let msg = message(cfg);
        assert!(msg.contains("pop.adulthood_years"), "{msg}");
        assert!(msg.contains("market.price_gain"), "{msg}");
    }
}
