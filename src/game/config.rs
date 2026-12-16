//! Gameplay tunables. Defaults live here. `data/world/config.toml` may override them.
//!
//! Missing keys keep [`Default`]. Call sites with [`crate::game::factuals::Factuals`]
//! should read `factuals.config`.
//!
//! Section structs stay so later pop, firm, and market work has a place to put knobs.

use std::fmt;
use std::path::Path;

use serde::Deserialize;

use crate::game::process::InputType;

/// Failed to load gameplay config from a world-data file.
#[derive(Debug)]
pub enum ConfigLoadError {
    Io(std::io::Error),
    Toml(toml::de::Error),
    /// Every bound failure from one load, one line each.
    Invalid(Vec<String>),
}

impl fmt::Display for ConfigLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "read world config: {err}"),
            Self::Toml(err) => write!(f, "parse world config: {err}"),
            Self::Invalid(msgs) => {
                write!(f, "invalid world config:")?;
                for msg in msgs {
                    write!(f, "\n- {msg}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ConfigLoadError {}

/// Loaded gameplay tunables.
#[derive(Debug, Clone, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct GameConfig {
    pub pop: PopConfig,
    pub market: MarketConfig,
    pub deal: DealConfig,
    pub market_priority: MarketPriorityConfig,
    pub labor: LaborConfig,
    pub firm: FirmConfig,
    pub process: ProcessConfig,
    pub tech: TechConfig,
    pub religion: ReligionConfig,
}

impl GameConfig {
    /// # Load From Path
    ///
    /// Loads tunables from a TOML file. Missing keys keep [`Default`].
    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, ConfigLoadError> {
        let text = std::fs::read_to_string(path.as_ref()).map_err(ConfigLoadError::Io)?;
        Self::load_from_toml(&text)
    }

    /// # Load From Toml
    ///
    /// Loads tunables from TOML text. Missing keys keep [`Default`].
    ///
    /// [`Self::validate`] checks the loaded values. A value outside its bound
    /// is [`ConfigLoadError::Invalid`].
    pub fn load_from_toml(text: &str) -> Result<Self, ConfigLoadError> {
        let cfg: Self = toml::from_str(text).map_err(ConfigLoadError::Toml)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// # Validate
    ///
    /// Checks loaded tunables against the bounds on each field.
    ///
    /// Returns every failure together. An empty list is `Ok`.
    pub fn validate(&self) -> Result<(), ConfigLoadError> {
        let mut problems = Vec::new();
        self.pop.validate(&mut problems);
        self.market.validate(&mut problems);
        self.deal.validate(&mut problems);
        self.labor.validate(&mut problems);
        self.firm.validate(&mut problems);
        self.process.validate(&mut problems);
        self.tech.validate(&mut problems);
        self.religion.validate(&mut problems);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(ConfigLoadError::Invalid(problems))
        }
    }
}

/// Days of a desire's need held in stock at which subsistence stops making goods for it.
pub const SUBSISTENCE_STOCK_DAYS: f64 = 5.0;

/// Share of the own-use value of goods above the basic tier a pop with no
/// coin toward its savings gives up when it weighs subsistence against work.
pub const COIN_HUNGER: f64 = 0.5;

/// Days in a row a good must trade for subsistence to value it at its
/// market price instead of the lower of that price and its cost to make.
pub const SUBSISTENCE_TRADE_DAYS: u32 = 5;

/// Divisor for a desire's implicit minimum and cap.
pub const DESIRE_SHARE_MINIMUM_DIVISOR: f64 = 2.0;

/// Lowest desire tier whose desires take the implicit minimum and cap.
pub const DESIRE_SHARE_MINIMUM_TIER: usize = 1;

/// Whether a desire with several goods splits its level by price, see
/// [`PopConfig::desire_share_by_price`].
pub const DESIRE_SHARE_BY_PRICE: bool = true;

/// Whether a used desire good ranks by its wear, see
/// [`PopConfig::desire_use_wear`].
pub const DESIRE_USE_WEAR: bool = true;

/// Days of basic desires every pop holds in the principal currency when the game starts.
pub const STARTING_COIN_DAYS: f64 = 10.0;

/// Days of offers a pop looks back over before it changes how much it offers.
pub const OFFER_WINDOW_DAYS: u32 = 3;

/// Share of what a pop offered over the window it must sell to keep offering all of it.
pub const OFFER_SOLD_SHARE: f64 = 0.5;

/// Factor a pop's offer share is multiplied by after a window that sold too little.
pub const OFFER_CUT: f64 = 0.5;

/// Lowest share of its unreserved stock a pop offers.
pub const OFFER_SCALE_MIN: f64 = 0.01;

/// Days of a job line's output and sales a pop looks back over before it judges the line.
pub const CRAFT_WINDOW_DAYS: u32 = 3;

/// Share of a job line's output a pop must sell over the window, or it cuts the line.
pub const CRAFT_SOLD_SHARE: f64 = 0.5;

/// Share of its time steps a job line loses after a window that sold too little.
pub const CRAFT_CUT: f64 = 0.5;

/// Weight on the unsold share of a job line's output in a cut. At 1 a line cuts to the share that sold.
pub const CRAFT_UNSOLD_CUT: f64 = 1.0;

/// Share of a job line's output sold over the window that lets the line grow a step.
pub const CRAFT_RECOVER_SHARE: f64 = 0.9;

/// Fewest time steps a sales cut leaves on a job line of a pop that runs no subsistence.
pub const CRAFT_MIN_STEPS: u32 = 1;

/// Default for `pop.keeper_sought_share`: how much of a labor good's recent
/// demand its keeper's floor covers. A keeper line never drops under the steps
/// that make this many times the units a day buyers sought of its labor, see
/// [`crate::game::market::MarketGood::sought_avg`], at least one step, and
/// never needs more than one household's worth of the grant.
pub const POP_KEEPER_SOUGHT_SHARE: f64 = 1.25;

/// Most a desire good on offer may cost per satisfaction, as a share of a held good's cost, for a pop to sell the held good and buy it instead.
pub const SWAP_PRICE_SHARE: f64 = 0.8;

/// Share of a better job line's profit per time under which another line gives it a step.
pub const SWITCH_SHARE: f64 = 0.5;

/// Days of basic savings a pop adds after each luxury level past the first.
pub const LUXURY_SAVE_STEP_DAYS: f64 = 2.0;

/// Days of basic savings an owner pop adds after each luxury level past the first.
pub const OWNER_LUXURY_SAVE_STEP_DAYS: f64 = 1.0;
/// Share of a pop's households that split off at once to work labor. 0 never splits.
pub const LABOR_SPLIT_SHARE: f64 = 0.1;

/// Days a pop waits after a labor split before it may split again.
pub const LABOR_SPLIT_WAIT_DAYS: u32 = 10;

/// Fewest households a pop holds to split households off, for labor or to
/// found a firm. A smaller pop is too small to lose a share and keep a
/// working pop.
pub const POP_SPLIT_MIN_HOUSEHOLDS: f64 = 25.0;

/// Days in a row a labor good must trade before a pop splits off to work it,
/// when it pays just what the pop's best other use of time pays.
pub const LABOR_TRADE_DAYS: u32 = 30;

/// Fewest days in a row a labor good must trade before a pop splits off to
/// work it.
pub const LABOR_TRADE_MIN_DAYS: u32 = 3;

/// Weight of the newest day in a craft line's sell-through.
pub const CRAFT_SALES_WEIGHT: f64 = 0.2;

/// Pops that may split off to one labor in a day. 0 sets no limit.
pub const LABOR_SPLITS_PER_DAY: u32 = 1;

/// Days in a row a craft beside a labor line runs nothing before it counts as dying.
pub const CRAFT_DYING_DAYS: u32 = 30;

/// Days a craft beside a labor line is judged over for running at a loss.
pub const CRAFT_LOSS_DAYS: u32 = 30;

/// A good on a market's tender list is bought, and every bill is paid, in thousandths.
pub const CURRENCY_STEP: f64 = 0.001;

/// Satisfaction buys round the unfilled gap up by this share.
pub const BUY_OVERSHOOT: f64 = 0.02;

/// Flat transport cover for one meeting with one seller.
///
/// One tenth of a time unit. Bulk is added on top, and the bill is not
/// below this fee.
pub const TRANSACTION_COST: f64 = 0.1;

/// Share of bulk charged on a transaction.
///
/// The good keeps its full bulk. The haul adds this share of it, times
/// the market's friction. An immobile good still adds none.
pub const BULK_HAUL_SHARE: f64 = 0.25;

/// Salability above this votes to expand a job line.
///
/// A share from 0 to 1. Below [`PLAN_SALABILITY_NAY`] votes to contract.
/// The band between them casts no vote.
pub const PLAN_SALABILITY_YAY: f64 = 0.8;

/// Salability below this votes to contract a job line.
pub const PLAN_SALABILITY_NAY: f64 = 0.4;

/// Posted offer at least this many times the day's sale.
///
/// Demand votes to contract when the offer is above this times the units
/// exchanged. An unfilled bid does not vote to expand past that. No
/// exchange with a posted offer is the same vote.
pub const PLAN_OFFER_DWARF: f64 = 4.0;

/// Share of a finished run that luck counts as a strong sale.
///
/// At or above this share, luck votes to expand when the stock is within
/// [`PLAN_STOCK_COVER`] of those sales.
pub const PLAN_SELL_YAY: f64 = 0.8;

/// Share of a finished run below which luck votes to contract.
///
/// The band from here up to [`PLAN_SELL_YAY`] casts no vote, unless the
/// stock is past [`PLAN_STOCK_COVER`].
pub const PLAN_SELL_NAY: f64 = 0.4;

/// Stock larger than this many times the day's sales.
///
/// Luck votes to contract when the pile is above this, including when the
/// sell rate is high. No sales uses the finished run in place of the
/// sales: a pile bigger than that run votes to contract.
pub const PLAN_STOCK_COVER: f64 = 4.0;

/// Share of the asked iterations that still counts as meeting the plan.
///
/// Luck votes to contract when a line was asked to run and finished under
/// this share. At this share the sales check stands.
pub const PLAN_RUN_NEAR: f64 = 0.8;

/// One point of living against the mean of the earlier samples.
///
/// A rise of this size is one expand vote. A drop of this size is one
/// contract vote.
pub const PLAN_SOL_VOTE: f64 = 1.0;

/// Most contract votes a living drop can cast.
///
/// Each full [`PLAN_SOL_VOTE`] point under the earlier mean is one vote.
/// A deeper drop stops here.
pub const PLAN_SOL_NAY_CAP: i32 = 2;

/// Share of the morning grant that one planning step moves.
///
/// A desire or haul hold keeps this much beyond yesterday's use.
/// A craft or labor line moves in steps of this much of the grant.
pub const PLAN_STEP_SHARE: f64 = 0.01;

/// Most planning steps a job line moves in one day when it sizes its output to demand.
pub const PLAN_MAX_STEPS: u32 = 5;

/// Fraction of the gap to its aim that a pop job line closes in one day.
///
/// A growing line aims at its own sales plus its share of unmet. It walks
/// only this fraction of the way, so a bid pile does not become a full
/// step-up the same day. The default is 0.25.
pub const PLAN_GAP_STEP: f64 = 0.25;

/// Minimum gain on one iteration's input cost that a firm plan expands toward.
///
/// The gain is this share of the required destroyed or consumed inputs,
/// whatever that spend is. The organization that will set this is not written.
pub const FIRM_MIN_MARGIN: f64 = 0.05;

/// Lowest nonzero target a firm plan writes.
///
/// A day with no marks steps down and stops here. A run may be a fraction:
/// a process scales its inputs and outputs by the iterations it is given,
/// so a line can plan well under one run. Above one run a step is one
/// iteration, and under one it is the line's own size, see
/// [`crate::game::firm::run_step`].
pub const FIRM_MIN_TARGET: f64 = 0.05;

/// Share of the asked iterations a finished run may miss.
pub const FIRM_FINISH_GRACE: f64 = 0.10;

/// Share of output value a sale must reach when that bar is the higher one.
///
/// The selling mark takes the higher of the input cost and this share of
/// the output value.
pub const FIRM_SELL_SHARE: f64 = 0.80;

/// Share added to a firm's uncovered input need before that buy rounds up.
pub const FIRM_BUY_PAD: f64 = 0.01;

/// Default for `firm.input_buffer_base`: the input buffer, as a share of the
/// planned need, that a firm keeps of every good, a pad for the buy step
/// whether or not the good runs short or rots. It equals [`FIRM_BUY_PAD`].
pub const FIRM_INPUT_BUFFER_BASE: f64 = FIRM_BUY_PAD;

/// Default for `firm.input_buffer_short`: the input buffer share a firm adds
/// for a lasting good it never gets any of. Half the planned need.
pub const FIRM_INPUT_BUFFER_SHORT: f64 = 0.5;

/// Default for `firm.input_buffer_hold_days`: the days a buffered input is
/// expected to wait. The share of a unit that survives this many days of rot
/// scales the buffer for shortness, so a good that rots in a day keeps none
/// of it.
pub const FIRM_INPUT_BUFFER_HOLD_DAYS: f64 = 20.0;

/// Default for `firm.reserve_coin_share`: the most of all the coin on the
/// market that the firms' coin reserves may hold together. Each firm's
/// reserve is held to this share of the coin over the live firms.
pub const FIRM_RESERVE_COIN_SHARE: f64 = 0.25;

/// Days of the owner pop's basic desires that one firm pays its owners as a wage, before the cap.
pub const OWNER_WAGE_BASIC_DAYS: f64 = 3.0;

/// Days of a firm's margin, sold value less input cost, its owner wage is capped by. 0 sets no cap.
pub const OWNER_WAGE_MARGIN_DAYS: u32 = 30;

/// Share of a firm's daily profit paid to its owners as a dividend.
pub const OWNER_PROFIT_SHARE: f64 = 0.10;

/// Days of a firm's running cost, the higher of its recent cost and its planned runs at its own paid prices with its owner wage, it keeps back before paying out its excess coin.
pub const DIVIDEND_BUFFER_DAYS: f64 = 10.0;

/// Default for `firm.excess_profit_multiple`: the most a firm pays its owners
/// out of its excess coin each day, as a multiple of its recent daily
/// margin. 1 pays at most one day's margin a day.
pub const EXCESS_PROFIT_MULTIPLE: f64 = 1.0;

/// Default for `firm.excess_share_base`: the share of its excess coin a firm
/// pays out a day when its purse just reaches what it keeps, see
/// [`crate::game::market::excess_share`].
pub const EXCESS_SHARE_BASE: f64 = 0.02;

/// Default for `firm.excess_share_ratio`: the excess share added a day for
/// each whole multiple of what a firm keeps that its purse holds past it.
pub const EXCESS_SHARE_RATIO: f64 = 0.05;

/// Default for `firm.excess_share_day`: the excess share added for each day
/// in a row a firm's purse has been over [`EXCESS_OVER_RATIO`] times what it
/// keeps, up to [`EXCESS_SHARE_DAYS_MAX`] days.
pub const EXCESS_SHARE_DAY: f64 = 0.01;

/// Default for `firm.excess_share_days_max`: the most days over that raise the
/// excess share.
pub const EXCESS_SHARE_DAYS_MAX: u32 = 30;

/// Default for `firm.excess_share_max`: the most of its excess coin a firm pays
/// out in a day by the share rule.
pub const EXCESS_SHARE_MAX: f64 = 0.5;

/// Default for `firm.excess_over_ratio`: the purse over what it keeps, as a
/// ratio, past which a day counts toward the days over.
pub const EXCESS_OVER_RATIO: f64 = 1.1;

/// Default for `firm.dividend_smooth_days`: the days of dividends a firm
/// averages so a slow day can still pay that average out of excess coin.
pub const DIVIDEND_SMOOTH_DAYS: u32 = 30;

/// Default for `firm.wage_cap_share`: the share of a firm's recent margin its
/// owner wage may take. The margin is the lower of its last
/// [`OWNER_WAGE_SHORT_DAYS`] days' average and its last
/// [`OWNER_WAGE_MARGIN_DAYS`] days' average.
pub const OWNER_WAGE_CAP_SHARE: f64 = 0.5;

/// Default for `firm.wage_short_days`: the short margin window of the owner
/// wage cap.
pub const OWNER_WAGE_SHORT_DAYS: u32 = 7;

/// Default for `firm.wage_idle_days`: days in a row with no finished run after
/// which a firm pays no owner wage.
pub const OWNER_WAGE_IDLE_DAYS: u32 = 7;

/// Default for `firm.reserve_floor_days`: the days of a firm's realized
/// running cost its buffer never falls under, whatever the coin cap.
pub const FIRM_RESERVE_FLOOR_DAYS: f64 = 10.0;

/// Days of running cost a firm averages to size its dividend buffer.
pub const DIVIDEND_COST_DAYS: u32 = 30;

/// Share of a firm's held output stock it offers each day, on top of the last day's output.
pub const FIRM_STOCK_OFFER_SHARE: f64 = 0.10;

/// Share of a firm's output buffer that must survive decay while it waits to sell. Higher keeps a smaller buffer.
pub const FIRM_STOCK_KEEP_SHARE: f64 = 0.9;

/// Days a firm's average sales look back over. Each day moves the average one part in this many.
pub const FIRM_DEMAND_WINDOW_DAYS: f64 = 3.0;

/// Share a firm plans above its average sales, so a line can grow into new demand.
pub const FIRM_DEMAND_HEADROOM: f64 = 0.10;

/// Iterations a firm keeps on one line when demand would idle every line.
///
/// This is the smallest nonzero plan, so a firm needs only a plan above 0
/// to keep working. It equals [`FIRM_MIN_TARGET`].
pub const FIRM_MIN_LINE_TARGET: f64 = 0.05;

/// Iterations a newly founded firm runs on its first line.
pub const FIRM_FOUND_TARGET: f64 = 1.0;

/// Days of a firm's average sales it holds back as stock that is never hard.
///
/// The hold is also limited by how long the good keeps, see
/// [`crate::game::firm::buffer_days`].
pub const FIRM_STOCK_BUFFER_DAYS: f64 = 4.0;
/// Default for `firm.backlog_days`: the most days of its planned runs a daily
/// line keeps as a backlog of missed runs. A line whose backlog reaches this
/// is chronically short of an input, see [`crate::game::firm::Firm::chronic`].
pub const FIRM_BACKLOG_DAYS: f64 = 7.0;

/// Default for `firm.catch_up_days`: the most days of its planned runs a daily
/// line adds to one day's order out of its backlog.
pub const FIRM_CATCH_UP_DAYS: f64 = 2.5;

/// Default for `firm.chronic_bid_boost`: the factor a chronic shortage
/// multiplies a firm's bid raise by for that input.
pub const FIRM_CHRONIC_BID_BOOST: f64 = 2.0;

/// Default for `firm.chronic_security_weight`: the pick weight a new line
/// that makes one of the firm's chronically short inputs adds, on top of the
/// security factor, see [`FIRM_SECURITY_WEIGHT`].
pub const FIRM_CHRONIC_SECURITY_WEIGHT: f64 = 4.0;
/// Default for `firm.batch_days`: the longest a batch of a line planned
/// under one run a day is meant to cover.
pub const FIRM_BATCH_DAYS: f64 = 4.0;

/// Days a firm spreads its unsold output stock over when it plans, so 1 takes it all off today's runs.
pub const FIRM_UNSOLD_STOCK_DAYS: f64 = 1.0;

/// Days of its last owner wage a firm keeps back when it plans how many runs it can buy inputs for.
pub const FIRM_WAGE_RESERVE_DAYS: f64 = 1.0;

/// Days a firm's growth averages look back over: its sales, its output, and the demand its good leaves unmet.
pub const FIRM_GROWTH_WINDOW_DAYS: f64 = 7.0;

/// Share of its average output a firm must average in sales before it adds a run.
pub const FIRM_GROWTH_SELL_SHARE: f64 = 0.9;

/// Days of running costs at one more run a firm's purse must cover before it adds that run. 0 skips the check.
pub const FIRM_GROWTH_RUNWAY_DAYS: f64 = 10.0;

/// Days of the added runs' running cost a firm's coin above its reserve
/// must cover before it grows a line. 0 skips the coin check.
pub const FIRM_EXPAND_FUND_DAYS: f64 = 5.0;

/// Share of the excess share a firm pays while its starting capital is
/// still held. 0 pays no excess share then.
pub const FIRM_FOUND_HOLD_EXCESS_SHARE: f64 = 0.0;

/// Days of its running cost a new firm's opening save goal sets aside.
pub const FIRM_SETTLE_SAVE_DAYS: f64 = 10.0;

/// Days old a new firm must be before it leaves its settling phase.
pub const FIRM_SETTLE_MIN_DAYS: u32 = 30;

/// Days in a row a new firm must go without a chronically short input
/// before it leaves its settling phase.
pub const FIRM_SETTLE_CALM_DAYS: u32 = 10;

/// Days old at which a new firm's settling phase ends whatever its state.
/// 0 turns the settling phase off.
pub const FIRM_SETTLE_MAX_DAYS: u32 = 90;

/// Margin a line's run must clear before the margin push can fire: a run's output at market prices
/// over its input cost, less 1. 2 is a run worth three times its inputs.
pub const FIRM_MARGIN_PUSH_MARGIN: f64 = 2.0;

/// Share of its target a line's margin push adds for each run's output of lasting unmet demand.
pub const FIRM_MARGIN_PUSH_WEIGHT: f64 = 0.05;

/// Most the margin push adds to a line's target in one review, as a share of that target. 0 turns the push off.
///
/// The push is off by default. In the 4,500-day fi_0 run, with the push at 0.15 on top of whole-unit supply,
/// live firms fell from 30 at day 1000 to 2 at day 4500, and with the push off they held at 36 to 54. 0.15 is
/// the value that run used, and it is a sensible one to set when trying the push.
pub const FIRM_MARGIN_PUSH_MAX: f64 = 0.0;

/// Multiplier a firm applies to its current target when Strategy sets Grow.
/// Softened from 1.5 so a strong day does not jump the line far enough to
/// overshoot and reverse the next window.
pub const FIRM_GROW_AIM: f64 = 1.15;

/// Multiplier a firm applies to its current target when Strategy sets Shrink.
/// Softened from 0.9 so a weak window trims instead of cutting hard.
pub const FIRM_SHRINK_AIM: f64 = 0.95;

/// Fraction of the gap to the Strategy aim that one planning step closes.
/// Softened from 0.25 so the daily move is smaller and prices have room to
/// settle before the next step.
pub const FIRM_GAP_STEP: f64 = 0.10;

/// Coin a pop puts into a firm it founds.
pub const FIRM_FOUND_CAPITAL: f64 = 500.0;

/// Days a firm counts as supplying a good after it last made or sold some.
pub const FIRM_SUPPLY_WINDOW_DAYS: u32 = 10;

/// Chance the day's first founding is tried. Each later founding the same day
/// is tried at [`FIRM_FOUND_REPEAT_FACTOR`] of the one before, and the day
/// stops at the first roll that fails. 0 never founds.
pub const FIRM_FOUND_CHANCE: f64 = 1.0;

/// Factor each founding after the first on a day takes on its chance.
pub const FIRM_FOUND_REPEAT_FACTOR: f64 = 0.5;

/// Factor a founding takes on its chance for each firm already founded for
/// the same good that day.
pub const FIRM_FOUND_GOOD_REPEAT_FACTOR: f64 = 0.5;

/// Days after a founding before a pop founds another firm for the same good,
/// at no shortage pressure. Pressure shortens it, see
/// [`crate::game::market::pressure_factor`].
pub const FIRM_FOUND_GOOD_COOLDOWN_DAYS: u32 = 30;

/// Days of inputs and owner wage a new firm's capital must cover before a pop founds it.
pub const FIRM_FOUND_VIABLE_DAYS: f64 = 5.0;

/// Coin a day a new firm's least output must clear, at today's prices, over its inputs and owner wage before a pop founds it.
pub const FIRM_FOUND_MIN_MARGIN: f64 = 0.0;

/// Share of the demand buyers could not pay for, past what was sought, that
/// counts toward a good's gap when founders and firms weigh a new line, see
/// [`crate::game::market::Market::demand_gap`].
pub const FIRM_SELECT_WANT_WEIGHT: f64 = 0.5;

/// Most a candidate's profit or return on cost counts, as a multiple of the
/// median over the candidates, in the selection score, see
/// [`crate::game::market::selection_scores`].
pub const FIRM_SELECT_CAP_RATIO: f64 = 4.0;

/// Most runs' worth of output a good's gap counts in the selection score.
pub const FIRM_SELECT_GAP_RUNS_MAX: f64 = 3.0;

/// Largest share of an owner's spare coin it pays into its own firm at once to fund a new line.
pub const OWNER_REINVEST_SHARE: f64 = 0.5;


/// Days after founding a firm before the same pop may found another.
pub const FIRM_FOUND_COOLDOWN_DAYS: u32 = 30;


/// Share of a founding pop's households that split off to own the new firm.
pub const FIRM_FOUND_SHARE: f64 = 0.1;
/// Households a new firm owner starts with. Must be at least 1.
///
/// The default is 2. A founding pop still needs room to leave one
/// household behind, and the actual split is the smaller of this and
/// what [`crate::playstate::split_households`] would take.
pub const FIRM_FOUND_OWNER_HOUSEHOLDS: f64 = 2.0;

/// Whether a pop that holds a firm share may split in half to found a
/// firm when no other founder is found. The default is on.
pub const FIRM_OWNER_SPLIT_FOUND: bool = true;
/// Days of its basic needs the new half of an owner split keeps out of the
/// starting capital it pays in. The default is 3.
pub const FIRM_OWNER_SPLIT_CUSHION_DAYS: f64 = 3.0;

/// Days over which a new firm releases its starting capital to the excess
/// dividend.
pub const FIRM_FOUND_HOLD_DAYS: u32 = 30;

/// Days a pop whose firms have all died may still found a new firm before
/// it lets go of their shares and can merge into a matching pop. A served
/// good must stay short 30 days before a firm is founded for it, so 30 days
/// give the owner one full wait for a new chance.
pub const FIRM_OWNER_GRACE_DAYS: u32 = 30;

/// Most a capital-only line offers, as a share of what buyers sought of its
/// good on the last market day.
pub const FIRM_RENT_OFFER_SHARE: f64 = 1.0;

/// Chance a day that a live firm in profit with spare coin adds its second
/// production line. [`FIRM_ADD_LINE_FACTOR`] is applied once for each line
/// past the first it already runs. A one-line firm tries on 10% of days.
pub const FIRM_ADD_LINE_CHANCE: f64 = 0.10;

/// Factor the add-line chance is multiplied by for each line a firm runs
/// past its first. A firm with `n` lines tries with
/// `FIRM_ADD_LINE_CHANCE * FIRM_ADD_LINE_FACTOR^(n - 1)`.
pub const FIRM_ADD_LINE_FACTOR: f64 = 0.5;

/// Most a firm's add-line chance reaches with the gap boost, see
/// [`FIRM_LINE_GAP_BOOST`].
pub const FIRM_ADD_LINE_CHANCE_MAX: f64 = 0.5;

/// Factor on a good's gap ratio that raises a firm's add-line chance: the
/// chance is the base times one plus this times the largest gap ratio among
/// its candidates, the gap over one run's output held to 1.
pub const FIRM_LINE_GAP_BOOST: f64 = 4.0;

/// Gap ratio, a good's gap over one run's output split with its makers, past
/// which a line ramps fast toward the gap.
pub const FIRM_LINE_RAMP_GAP_RATIO: f64 = 0.5;

/// Share of its part of the gap a fast-ramping line may chase a day whatever
/// it sells, see [`FIRM_LINE_RAMP_GAP_RATIO`].
pub const FIRM_LINE_RAMP_GAP_SHARE: f64 = 0.25;

/// Fraction of the gap to its aim a fast-ramping line closes in one planning
/// step, in place of [`FIRM_GAP_STEP`].
pub const FIRM_GAP_STEP_FAST: f64 = 0.25;

/// Pick weight factor for a new line that makes an input one of the firm's
/// lines uses. Ties that hold multiply.
pub const FIRM_RELATED_INPUT_WEIGHT: f64 = 6.0;

/// Pick weight factor for a new line that uses a good one of the firm's
/// lines makes.
pub const FIRM_RELATED_OUTPUT_WEIGHT: f64 = 6.0;

/// Pick weight factor for a new line that shares a process tag other than
/// industrial, or an output good category, with one of the firm's lines.
pub const FIRM_RELATED_TAG_WEIGHT: f64 = 2.0;

/// Pick weight factor for a new line that uses an input good one of the
/// firm's lines also uses.
pub const FIRM_RELATED_SHARED_WEIGHT: f64 = 1.25;

/// Coin a day a new line unrelated to any of the firm's lines costs to
/// manage. It is set to 0 so unrelated lines stay open while relatedness
/// still weights the pick.
pub const FIRM_UNRELATED_LINE_COST: f64 = 0.0;

/// Days in a row a later line may sit at the least target or fail to fund a
/// run before the firm drops it.
pub const FIRM_LINE_DROP_DAYS: u32 = 30;

/// Most days in a row a later line that is the last supplier of its good
/// is held at the least target instead of being dropped.
///
/// A line whose idle or loss count reaches `line_drop_days` while no other
/// firm makes or supplies its good would leave the good with no maker. It
/// steps down to the least target and holds for up to this many days, so
/// the good keeps a maker through a glut.
pub const FIRM_LAST_SUPPLIER_HOLD_DAYS: u32 = 90;

/// Most coin a held last-supplier line may lose, as a share of its firm's
/// purse.
///
/// The losses a line takes while held add up. Once they pass this share of
/// the firm's purse at market prices, the line is dropped.
pub const FIRM_LAST_SUPPLIER_BURN_SHARE: f64 = 0.10;

/// Days of a firm's average sales of a good it offers while the good sells
/// below what a run of its line costs.
///
/// A firm whose line for a good does not clear its inputs at market prices
/// holds its stock back and offers this many days of its average sales,
/// and at least one whole unit, so the good stays on the market without
/// being sold into the floor.
pub const FIRM_BELOW_COST_OFFER_DAYS: f64 = 1.0;

/// Share of one least run's output that demand for a new line's good must
/// reach before a firm adds the line. Demand is the units a day the firm's
/// own lines spend of the good plus what buyers sought past what was
/// offered or sold.
pub const FIRM_LINE_DEMAND_SHARE: f64 = 1.0;

/// Strength of the security factor. A line that makes a good the firm
/// struggles to buy gets its pick weight multiplied by one plus this times
/// the share of what the firm sought of the good that it did not get.
pub const FIRM_SECURITY_WEIGHT: f64 = 4.0;

/// Share of the demand buyers showed past what was offered or sold that a
/// line after the first plans to supply. The line steps toward it, see
/// [`FIRM_GAP_STEP`].
pub const FIRM_LINE_CHASE_SHARE: f64 = 0.5;
/// Default for `firm.line_chase_sales`: a later line chases at most its own
/// sales a day of the market's unmet demand.
pub const FIRM_LINE_CHASE_SALES: f64 = 1.0;

/// Days a line after the first counts as new, and is funded only from the
/// firm's profit surplus, before it joins the firm's collective budget.
pub const FIRM_LINE_RAMP_DAYS: u32 = 30;

/// Share of the pop moved into anger and into fear for each full share of
/// basic needs left unmet.
pub const BASIC_UNMET_SENTIMENT: f64 = 0.04;

/// Share of the pop moved into contentment for each full share of common
/// needs met. A share above one still counts.
pub const COMMON_SENTIMENT: f64 = 0.02;

/// Share of the pop moved into hope and into happiness for each luxury
/// level met. Further levels still count.
pub const LUXURY_SENTIMENT: f64 = 0.01;

/// Share of the pop moved per point of wealth per household.
///
/// Positive wealth moves that share into hope. Negative wealth moves the
/// absolute share into fear.
pub const WEALTH_SENTIMENT: f64 = 0.01;

/// Market days kept for the living average.
pub const SOL_AVERAGE_DAYS: usize = 5;

/// Share of the pop moved per point of living above or below its recent average.
pub const SOL_CHANGE_SENTIMENT: f64 = 0.25;

/// Fraction of each other emotion moved into contentment.
///
/// A larger share moves more. A content pop moves nothing.
pub const CONTENTMENT_PULL: f64 = 0.15;

/// Share above the dearest method's unit cost where an opening price sits and a rising price stops.
pub const COST_MARGIN: f64 = 0.10;

/// Fractional gain on a day's surplus or shortage ratio.
///
/// With [`PRICE_CAP`] a 10% shortage moves a price 1% and a 20% one 2%.
pub const PRICE_GAIN: f64 = 0.10;

/// Largest surplus or shortage ratio a day's price step counts.
///
/// With [`PRICE_GAIN`] a price moves at most 5% a day, up or down, and only
/// when one side of the book is at least half again the other.
pub const PRICE_CAP: f64 = 0.50;

/// Share of the dearest unit cost a short good's rise stop lifts a day, at a full shortage.
///
/// Two and a half times the earlier 0.01, in step with the 5% band.
pub const CAP_LIFT_STEP: f64 = 0.025;

/// Share of the dearest unit cost a good's lift falls on a day that is not short.
pub const CAP_LIFT_FALL: f64 = 0.05;

/// Most a good's rise stop lifts, as a share of its dearest unit cost. With
/// the default [`COST_MARGIN`] the stop reaches five times the cost.
pub const CAP_LIFT_MAX: f64 = 3.9;

/// Largest daily fall of a good that was offered and did not trade.
///
/// A quarter of the largest traded step, as at the earlier 2% band.
pub const UNSOLD_FALL: f64 = 0.0125;

/// Share of a good's core price move kept on a day it had buyable supply
/// posted and traded nothing.
///
/// The move is the day's whole step, rise or fall. Such a day has bids and
/// asks that did not meet, so the price waits for them to overlap instead of
/// running away from them. A day with nothing buyable posted keeps the whole
/// move. It only applies with `deal.enabled`.
pub const NO_TRADE_DAMP: f64 = 0.25;

/// Days unsold soft stock takes to count fully as hard, for a good held for
/// [`SOFT_AGE_REF_DAYS`].
///
/// Each day an offer is left with units unsold, one part in this many of
/// its soft units counts as hard, so stock that does not move is pressed
/// to sell. The period is scaled by how long the seller expects to hold the
/// good, see [`SOFT_AGE_REF_DAYS`]. A sell-out starts the count over.
pub const SOFT_AGE_DAYS: f64 = 10.0;

/// Days a seller expects to hold a good at which [`SOFT_AGE_DAYS`] applies as it is.
///
/// The hold is the smaller of the good's shelf life, one over its decay
/// rate, and the seller's days of cover, its stock over its average sales.
/// The aging period is [`SOFT_AGE_DAYS`] times the hold over this, kept
/// between [`SOFT_AGE_MIN_SCALE`] and [`SOFT_AGE_MAX_SCALE`]. A good that
/// rots fast ages sooner and a durable, slow seller ages later.
pub const SOFT_AGE_REF_DAYS: f64 = 10.0;

/// Smallest share of [`SOFT_AGE_DAYS`] the aging period scales down to.
pub const SOFT_AGE_MIN_SCALE: f64 = 0.25;

/// Largest multiple of [`SOFT_AGE_DAYS`] the aging period scales up to.
pub const SOFT_AGE_MAX_SCALE: f64 = 4.0;

/// How strongly a partial sale slows the aging clock.
///
/// A day with units left adds one day minus this share of the units that
/// sold. At 0 any unsold day adds one whole day. At 1 a day that sold
/// half adds half a day.
pub const SOFT_AGE_SALE_WEIGHT: f64 = 1.0;

/// Share of the soft offers counted in the price-fall threshold.
///
/// A price falls when sought is below the hard offers plus this share of
/// the soft offers. A rise still needs sought above all offered.
pub const SOFT_FALL_SHARE: f64 = 0.5;

/// Weight of the units traded against the units left over in the price move.
///
/// The share of the full step kept is the left-over units over this many
/// times the units traded, at most 1.
pub const PRICE_STAB_WEIGHT: f64 = 1.0;

/// Grid every price sits on, and the least a price moves.
///
/// A price that moves is rounded to a multiple of this, up for a rise and
/// down for a fall, so any move changes it by at least one tick. It is a
/// tenth of [`CURRENCY_STEP`].
pub const PRICE_TICK: f64 = 0.0001;

/// Days a good's average unmet demand spreads over.
pub const UNMET_WINDOW_DAYS: f64 = 7.0;

/// Default for `market.pressure_decay`: the factor a good's shortage pressure
/// takes on a day it is not short. A short day adds the share of what was
/// sought that was not offered.
pub const MARKET_PRESSURE_DECAY: f64 = 0.95;

/// Default for `market.chronic_pressure_per_firm`: the shortage pressure each
/// firm chronically short of a good adds to it a day.
pub const MARKET_CHRONIC_PRESSURE_PER_FIRM: f64 = 0.25;

/// Default for `market.pressure_score_scale`: the pressure that adds one whole
/// to the selection multiplier, see [`crate::game::market::pressure_factor`].
pub const MARKET_PRESSURE_SCORE_SCALE: f64 = 10.0;

/// Default for `market.pressure_score_max`: the largest selection multiplier
/// shortage pressure gives.
pub const MARKET_PRESSURE_SCORE_MAX: f64 = 3.0;

/// Default for `market.pressure_select_min`: the shortage pressure at which a
/// good counts as short for an owner's reinvestment and for a firm out of
/// profit that adds a line for a good nobody supplies.
pub const MARKET_PRESSURE_SELECT_MIN: f64 = 1.0;

/// Default for `market.pressure_day_share`: the shortage pressure that stands
/// for one short day when a pop asks whether a good's price is a real one
/// before it splits off to work it.
pub const MARKET_PRESSURE_DAY_SHARE: f64 = 0.5;

/// Days a good's recent price spreads over.
pub const PRICE_MEMORY_DAYS: f64 = 30.0;

/// Smallest abstract market value a pass writes.
pub const MIN_PRICE: f64 = 0.001;

/// Turns in one year. One V1 turn is one day.
pub const TURNS_PER_YEAR: f64 = 365.0;

/// Pop-day tunables.
///
/// [`crate::game::household::Household::update`] reads the age lengths, the
/// birth sex ratio, the partnership step, and [`Self::turn_length`].
/// [`crate::game::pop::Pop::run_subsistence`] reads the subsistence stock
/// days and trade days. [`crate::game::pop::Pop::consume`] reads the
/// desire share minimum divisor.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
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
    fn validate(&self, problems: &mut Vec<String>) {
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

/// # Finite
///
/// Whether `value` is finite.
///
/// Appends a problem for `name` when it is not. Returns that check.
fn finite(problems: &mut Vec<String>, name: &str, value: f64) -> bool {
    if value.is_finite() {
        true
    } else {
        problems.push(format!("{name} must be finite"));
        false
    }
}

/// # Unit Share
///
/// Appends a problem when `value` is not a finite share from 0 to 1.
///
/// `name` is the key in the message. Nothing is returned.
fn unit_share(problems: &mut Vec<String>, name: &str, value: f64) {
    if !finite(problems, name, value) {
        return;
    }
    if !(0.0..=1.0).contains(&value) {
        problems.push(format!("{name} must be from 0 to 1, got {value}"));
    }
}

/// # At Least
///
/// Appends a problem when `value` is not finite or is below `min`.
///
/// `name` is the key in the message. Nothing is returned.
fn at_least(problems: &mut Vec<String>, name: &str, value: f64, min: f64) {
    if !finite(problems, name, value) {
        return;
    }
    if value < min {
        problems.push(format!("{name} must be >= {min}, got {value}"));
    }
}

/// # Zero Or At Least
///
/// Appends a problem when `value` is not finite, or when it is neither 0 nor at least `min`.
///
/// `name` is the key in the message. Nothing is returned.
fn zero_or_at_least(problems: &mut Vec<String>, name: &str, value: f64, min: f64) {
    if !finite(problems, name, value) {
        return;
    }
    if value != 0.0 && value < min {
        problems.push(format!("{name} must be 0 or >= {min}, got {value}"));
    }
}

/// # Above
///
/// Appends a problem when `value` is not finite or is not above `min`.
///
/// `name` is the key in the message. Nothing is returned.
fn above(problems: &mut Vec<String>, name: &str, value: f64, min: f64) {
    if !finite(problems, name, value) {
        return;
    }
    if value <= min {
        problems.push(format!("{name} must be > {min}, got {value}"));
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
#[derive(Debug, Clone, Deserialize, PartialEq)]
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
    fn validate(&self, problems: &mut Vec<String>) {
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
#[derive(Debug, Clone, Deserialize, PartialEq)]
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
    fn validate(&self, problems: &mut Vec<String>) {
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
#[derive(Debug, Clone, Deserialize, PartialEq)]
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
    fn validate(&self, problems: &mut Vec<String>) {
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
#[derive(Debug, Clone, Deserialize, PartialEq)]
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
    fn validate(&self, problems: &mut Vec<String>) {
        let chance = self.reconsider_chance;
        if !(chance.is_finite() && (0.0..=1.0).contains(&chance)) {
            problems.push(format!("religion.reconsider_chance must be in 0..=1, got {chance}"));
        }
    }
}

/// Who goes first in a market day. Empty until that order is redesigned.
#[derive(Debug, Clone, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct MarketPriorityConfig {}

/// Time created for one unit of household labor at day start.
pub const TIME_PER_LABOR: f64 = 16.0;

/// Labor tunables.
///
/// `time_per_labor` is the morning time grant. The share of time a pop may
/// sell lives on species, culture, stratum, and religion, not here.
#[derive(Debug, Clone, Deserialize, PartialEq)]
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
    fn validate(&self, problems: &mut Vec<String>) {
        above(problems, "labor.time_per_labor", self.time_per_labor, 0.0);
    }
}

/// Firm tunables.
///
/// `owner_wage_basic_days` and `owner_profit_share` set what a firm pays
/// its owner pops each morning, read by
/// [`crate::game::market::Market::pay_owners`]. `stock_offer_share` sets
/// how much held stock [`crate::game::firm::Firm::post_sale_offers`] lists.
#[derive(Debug, Clone, Deserialize, PartialEq)]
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
            line_drop_days: FIRM_LINE_DROP_DAYS,
            line_demand_share: FIRM_LINE_DEMAND_SHARE,
            security_weight: FIRM_SECURITY_WEIGHT,
            line_chase_share: FIRM_LINE_CHASE_SHARE,
            line_chase_sales: FIRM_LINE_CHASE_SALES,
            line_ramp_days: FIRM_LINE_RAMP_DAYS,
            last_supplier_hold_days: FIRM_LAST_SUPPLIER_HOLD_DAYS,
            last_supplier_burn_share: FIRM_LAST_SUPPLIER_BURN_SHARE,
            below_cost_offer_days: FIRM_BELOW_COST_OFFER_DAYS,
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
    fn validate(&self, problems: &mut Vec<String>) {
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
        at_least(problems, "firm.line_demand_share", self.line_demand_share, 0.0);
        at_least(problems, "firm.security_weight", self.security_weight, 0.0);
        at_least(problems, "firm.line_chase_sales", self.line_chase_sales, 0.0);
        unit_share(problems, "firm.line_chase_share", self.line_chase_share);
        unit_share(problems, "firm.last_supplier_burn_share", self.last_supplier_burn_share);
        at_least(problems, "firm.below_cost_offer_days", self.below_cost_offer_days, 0.0);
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
