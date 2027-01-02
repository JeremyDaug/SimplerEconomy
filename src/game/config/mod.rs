//! Gameplay tunables. Defaults live here. `data/world/config.toml` may override them.
//!
//! Missing keys keep [`Default`]. Call sites with [`crate::game::factuals::Factuals`]
//! should read `factuals.config`.
//!
//! Section structs stay so later pop, firm, and market work has a place to put knobs.

use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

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
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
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
    pub relations: RelationsConfig,
    pub finance: FinanceConfig,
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
        self.relations.validate(&mut problems);
        self.finance.validate(&mut problems);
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

/// Bank managerial scale per account (depositors plus loans).
pub const MGMT_BANK_SCALE_PER_ACCOUNT: f64 = 1.0;

/// Bank managerial scale per coin of book (deposits plus loan principal).
pub const MGMT_BANK_SCALE_PER_COIN: f64 = 0.02;

/// Exponent on each module's activity scale. Under 1, so splitting the same
/// scale over more modules raises the summed scale (1 x 1000 < 2 x 500 < ...).
pub const MGMT_SCALE_EXPONENT: f64 = 0.75;

/// Coordination weight of a module vertically integrated with the firm's
/// other modules (a line that feeds or is fed by another, a merchant trading
/// what the firm makes or uses).
pub const MGMT_W_VERTICAL: f64 = 0.20;

/// Coordination weight of a module related to the firm's other modules (same
/// industry or a shared spent input, or a domestic and a border merchant).
pub const MGMT_W_RELATED: f64 = 0.45;

/// Coordination weight of a module unrelated to the firm's other modules (a
/// distinct domain, or a bank beside non-bank modules).
pub const MGMT_W_UNRELATED: f64 = 1.00;

/// Activity scale given to an active merchant, border merchant or bank with
/// no trade, loans or deposits yet, so a new module still counts.
pub const MGMT_MODULE_SCALE_FLOOR: f64 = 1.0;

/// Daily managerial work (units) per point of complexity above the free
/// threshold.
pub const MGMT_WORK_PER_COMPLEXITY: f64 = 0.25;

/// Lowest fulfillment, so a shortage of managerial work slows a firm and
/// does not stop it.
pub const MGMT_MIN_FULFILLMENT: f64 = 0.6;

/// A firm bids up to this multiple of the market price for managerial work.
pub const MGMT_PRICE_MULT: f64 = 2.0;

/// Most of its coin a firm spends on management overhead in one day.
pub const MGMT_CASH_SHARE: f64 = 0.25;

/// Fulfillment under which a firm holds off adding another line.
pub const MGMT_EXPAND_MIN_FULFILLMENT: f64 = 0.85;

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


mod pop;
mod market;
mod firm;
mod relations;
mod finance;

pub use pop::PopConfig;
pub use market::{MarketConfig, DealConfig, MarketPriorityConfig};
pub use firm::{FirmConfig, ManagementConfig, MutualConfig, SubfirmConfig};
pub use firm::{
    FIRM_THIN_DEMAND_RATIO, FIRM_CASH_TARGET_SHRINK_MULT, FIRM_CASH_TARGET_GROW_MULT,
    FIRM_PRICE_TREND_FALL_THRESHOLD, FIRM_SHARE_CONTROL_FRACTION, FIRM_SHARE_MIN_FRACTION,
    FIRM_PERSONALITY_INHERIT_RATE, FIRM_AGGRESSIVE_AIM_BASE, FIRM_AGGRESSIVE_AIM_SLOPE,
    FIRM_PASSIVE_AIM_BASE, FIRM_PASSIVE_AIM_SLOPE, FIRM_GOAL_SAVE_DAYS, FIRM_GOAL_GATHER_TARGET,
    FIRM_ASK_HOLD_FRACTION, FIRM_INPUT_SHORTFALL_THRESHOLD,
};
pub use relations::{RelationsConfig, ASSOCIATION_COFOUND_SEED_RELATION};
pub use finance::FinanceConfig;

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

pub use market::{
    DEAL_ENABLED, DEAL_BID_START_MAX, DEAL_ASK_START_MAX, DEAL_WEALTH_BONUS_RATE,
    DEAL_WEALTH_BONUS_MAX, DEAL_RANDOM_TRIES, DEAL_PICK_PRICE_SLOPE, DEAL_PICK_PRICE_FLOOR,
    DEAL_ZERO_SALE_DAYS, DEAL_LABOR_ASK_FLOOR, DEAL_STEP, DEAL_STEP_MAX, DEAL_OVERBID_MARGIN,
    DEAL_OVERBID_STEP, CORE_WEIGHT, DEAL_RECENTER_RATE, DEAL_BAND, DEAL_PULL_RATE, DEAL_PULL_CAP,
    DEAL_REALIZED_RATE, DEAL_QUOTE_MARGIN, DEAL_TAPER_SPAN, DEAL_TAPER_FLOOR, DEAL_MIN_WEAR,
    DEAL_MARGIN_WINDOW_DAYS, DEAL_PROBE_STEP, DEAL_PRODUCER_PULL, DEAL_FILL_BALANCE, DEAL_FILL_RATE,
    DEAL_FILL_PULL_MAX, DEAL_RESERVE_BID_RATE, DEAL_RESERVE_BID_MAX, DEAL_QUOTE_PULL_STRENGTH,
    DEAL_QUOTE_PULL_SCALE, BUCKET_SWITCH_MARGIN, BUCKET_PROBE_UNITS, BUCKET_PROBE_SHARE,
    TECH_SPREAD_DAYS, POP_EXPERIENCE_RATE, RELIGION_RECONSIDER_CHANCE, TIME_PER_LABOR,
};
pub use market::{LaborConfig, ProcessConfig, ReligionConfig, TechConfig};
