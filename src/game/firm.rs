use std::collections::{HashMap, HashSet};

use rand::RngCore;

use crate::game::config::{FIRM_FINISH_GRACE, FIRM_MIN_MARGIN, FIRM_MIN_TARGET, FIRM_SELL_SHARE, FIRM_GROW_AIM, FIRM_SHRINK_AIM, FIRM_GAP_STEP};
use crate::game::factuals::Factuals;
use crate::game::good::{GoodTag, TIME};
use crate::game::market::Market;
use crate::game::pop::{
    affordable_runs, can_fund_one, firm_purse, line_value, market_price, optional_keeps_value_by, purchase_cost,
    Pop, SellOffer, ShopBook,
};
use crate::game::process::{fit_removal, InputEffect, InputType, Process, ProcessResult};
use crate::game::actor::Actor;

/// The day's money, in abstract value.
///
/// [`Market::pay_owners`] clears this and writes the wage and dividend that
/// were paid. A sale adds [`Self::sold_value`] at the price then.
/// [`Firm::produce`] adds the input cost and the output value, and
/// [`Firm::book_rot`] the rot and the depreciation. [`Firm::record_keeping`]
/// leaves it.
#[derive(Debug, Clone, Copy, Default)]
pub struct FirmBudget {
    /// Required inputs the runs destroyed or consumed.
    ///
    /// Capital and time are not in this cost, and neither are the goods
    /// another of the firm's lines made the same day.
    pub input_cost: f64,
    /// Goods the runs put out, less the goods a later line spent the same
    /// day.
    pub output_value: f64,
    /// Goods one line made and a later line spent the same day, at market
    /// value. The firm is one accounting unit, so this own use is neither
    /// a cost nor a sale. A record only.
    pub internal_value: f64,
    /// Goods sold, at the price when they sold.
    pub sold_value: f64,
    /// Tender paid as the owner wage.
    pub wage: f64,
    /// Tender paid as the owner dividend.
    pub dividend: f64,
    /// Market value of the goods that rotted overnight, inputs, labor and
    /// unsold output alike, but not the firm's bought capital. It is a pure
    /// loss.
    ///
    /// [`Firm::book_rot`] adds it after decay.
    pub rot_cost: f64,
    /// The day's share of what the firm's capital cost, spread over each
    /// good's life. See [`Firm::is_depreciated`].
    ///
    /// [`Firm::book_rot`] adds it after decay.
    pub depreciation: f64,
    /// Research the firm turned into tech experience today, at the market
    /// price. A running cost like its inputs, see [`Firm::research_budget`].
    pub research: f64,
}

/// What some capital cost, still to be spread over the days left of its life.
///
/// [`Firm::note_capital`] adds one. [`Firm::book_rot`] books `per_day`
/// each night until `days_left` runs out.
#[derive(Debug, Clone, Copy)]
pub struct CapitalCost {
    /// The capital good.
    pub good: usize,
    /// Units the cost was paid for.
    pub units: f64,
    /// Cost booked each night.
    pub per_day: f64,
    /// Nights still to book.
    pub days_left: u32,
}

/// # Capital Life Days
///
/// The days a capital good's cost is spread over.
///
/// `decay_rate` is the share of the good that rots a day. Its life is one
/// over that rate, rounded up to whole days and at least 1. A good that
/// does not rot has no life to spread over. Returns those days, or `None`.
pub fn capital_life_days(decay_rate: f64) -> Option<u32> {
    if !(decay_rate.is_finite() && decay_rate > 0.0) {
        return None;
    }
    Some((1.0 / decay_rate).ceil().clamp(1.0, u32::MAX as f64) as u32)
}

/// # Inputs Obtainable
///
/// Whether every required input `runs` runs of `process` spend or keep,
/// destroyed, consumed or capital, other than time, can be had.
///
/// An input counts when `firm` already holds `runs` times its amount, or
/// when the firm is not chronically short of it, see
/// [`Firm::chronic_inputs`], and the firm's own lines make it, see
/// [`Firm::produced_goods`], it is offered on `market` today, a live
/// firm makes it, see [`crate::game::market::MarketGood::makers`], some was
/// made today, as a pop's labor is, or it is a labor good in `worked`
/// that a pop works to order. With no `firm` nothing is held or chronic.
/// A process with no such input needs nothing. Returns that.
pub(crate) fn inputs_obtainable(
    process: &Process, runs: f64, firm: Option<&Firm>, market: &Market, worked: Option<&HashSet<usize>>,
    factuals: &Factuals,
) -> bool {
    let chronic = firm.map(|firm| firm.chronic_inputs()).unwrap_or_default();
    let made = firm.map(|firm| firm.produced_goods(factuals)).unwrap_or_default();
    process
        .inputs
        .iter()
        .filter(|input| {
            input.good != TIME
                && !input.is_optional()
                && matches!(input.input_type, InputType::Destroyed | InputType::Consumed | InputType::Capital)
        })
        .all(|input| {
            // A bucket slot counts every member held.
            let held = firm.map_or(0.0, |firm| input.units_by(|good| firm.holding(good)));
            if held + 1e-9 >= runs.max(0.0) * input.amount {
                return true;
            }
            if chronic.contains(&input.good) {
                return false;
            }
            made.contains(&input.good)
                || worked.is_some_and(|worked| worked.contains(&input.good))
                || market
                    .goods
                    .get(&input.good)
                    .is_some_and(|row| row.offered > 0.0 || row.makers > 0 || row.production > 0.0)
        })
}

/// # Buffer Days
///
/// Days of average sales a firm holds back as output stock.
///
/// `decay_rate` is the share of the good that rots a day and `keep` is
/// `firm.stock_keep_share`. The buffer is held for as many days as the good
/// takes to decay to `keep` of itself, `ln(keep) / ln(1 - decay_rate)`, at
/// most `cap`. A good that rots in a day keeps none, and one that does not
/// rot keeps `cap`. Returns those days.
pub(crate) fn buffer_days(decay_rate: f64, keep: f64, cap: f64) -> f64 {
    debug_assert!(keep > 0.0 && keep <= 1.0);
    if !(decay_rate < 1.0) {
        return 0.0;
    }
    if decay_rate <= 0.0 {
        return cap.max(0.0);
    }
    (keep.ln() / (1.0 - decay_rate).ln()).clamp(0.0, cap.max(0.0))
}

/// # Run Step
///
/// The size of one step a line takes from a target of `current` runs.
///
/// A run may be a fraction, so a step is one iteration only from one run
/// up. Under that a step up is the line's own size, which doubles it, and a
/// step down is half of it, so a small line moves in proportion to itself.
/// Both are at least [`FIRM_MIN_TARGET`] and at most 1. Returns that step.
pub(crate) fn run_step(current: f64, up: bool) -> f64 {
    let size = if up { current } else { current / 2.0 };
    size.clamp(FIRM_MIN_TARGET, 1.0)
}

/// # Trend Step
///
/// Moves an average `avg` one part in `window` toward `today`.
///
/// No average yet starts at `today`. Returns the new average.
fn trend_step(avg: Option<f64>, today: f64, window: f64) -> f64 {
    match avg {
        Some(avg) => avg + (today - avg) / window,
        None => today,
    }
}


/// Daily scale bias for lines the firm already runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StrategyMode {
    #[default]
    Hold,
    Grow,
    Shrink,
}

/// Slow structural choice. Changes rarely.
///
/// Consolidate is the complex default. HoldPattern and Expand are simpler
/// intents that do not rearrange lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StrategyIntent {
    /// Keep the current lines and do not open or close any.
    #[default]
    HoldPattern,
    /// Raise the target on the best current line.
    Expand,
    /// Keep the best line, close the rest.
    Consolidate,
    /// Add a process that is not an input or output of the current ones.
    Diversify,
    /// Add a process that produces an input the firm currently buys.
    Secure,
    /// Close a weak line and open a better one.
    Reorganize,
    /// Close the worst line and do not replace it.
    Retreat,
}

/// Status of one process Strategy is tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineStatus {
    Active,
    Opening,
    Closing,
}

/// One process Strategy is tracking.
#[derive(Debug, Clone)]
pub struct StrategyLine {
    pub process: usize,
    pub target_runs: f64,
    pub status: LineStatus,
}

/// Multi-day intent. Plan does not write this.
///
/// [`Firm::review_strategy`] updates it. The daily planner only reads it
/// once it is wired.
#[derive(Debug, Clone)]
pub struct FirmStrategy {
    pub mode: StrategyMode,
    pub intent: StrategyIntent,
    /// Days until the next review.
    pub review_in: u32,
    /// Cash runway Strategy wants before it will set Grow.
    pub cash_target_days: f64,
    pub lines: Vec<StrategyLine>,
    /// Whether the last review set Grow by the margin push, see
    /// [`Firm::margin_push`], and not by the firm's own sales.
    pub pushed: bool,
    /// Reviews that ran.
    pub reviews: u32,
    /// Reviews that were a margin push.
    pub pushes: u32,
}

impl Default for FirmStrategy {
    fn default() -> Self {
        Self {
            mode: StrategyMode::Hold,
            intent: StrategyIntent::HoldPattern,
            review_in: 0,
            cash_target_days: 0.0,
            lines: Vec::new(),
            pushed: false,
            reviews: 0,
            pushes: 0,
        }
    }
}

/// A firm is one workshop: production and stock.
///
/// Labor is a process input bought on the market. This firm does not keep
/// a workforce, and it does not record who owns it.
#[derive(Debug, Clone)]
pub struct Firm {
    pub id: usize,
    pub name: String,
    /// Tech this firm unlocked on top of its market's, see
    /// [`crate::game::techtree::TechTree`]. Its own lines' runs teach it.
    pub tech: crate::game::techtree::TechState,
    pub property: HashMap<usize, FirmPRow>,
    pub production_line: Vec<ProductionLine>,
    /// Today's costs and receipts. [`Market::pay_owners`] starts it over.
    pub budget: FirmBudget,
    /// Set when this firm cannot fund one run of its first line.
    ///
    /// [`Self::planning`] writes it. A dead firm does not plan, shop,
    /// produce, or pay its owners.
    pub dead: bool,
    /// Days in a row this firm could not fund one run of its first line.
    ///
    /// [`Self::planning`] increments it on a failed funding check and
    /// resets it on success. The firm is marked dead only after it reaches
    /// [`STARVE_DAYS`]. A dead firm stays dead.
    pub starve_days: u32,
    /// Days this firm has planned since it opened. [`Self::planning`] adds a
    /// day.
    pub age: u32,
    /// Days in a row this firm had no chronically short input.
    /// [`Self::planning`] counts it; it is 0 on any day with one.
    pub calm_days: u32,
    /// Whether this firm is settling in: a new firm's opening phase.
    ///
    /// [`crate::playstate::PlayState::open_firm`] sets it, with a save goal
    /// of `firm.settle_save_days`, for every founded or split-off firm.
    /// While it is set the firm draws only save, drop, price and reduce-cost
    /// goals; it holds or shrinks its lines to what it sells and never grows
    /// one, by Grow mode, the margin push, a goal, a ramp or organic growth;
    /// and it adds no line, itself or paid by its owner. It still dies when
    /// it starves and still drops a weak line. [`Self::update_settling`] ends
    /// it. A firm made any other way starts with it off.
    pub settling: bool,
    /// Coin this firm keeps back before an excess dividend.
    ///
    /// [`Market::pay_owners`] writes it each morning:
    /// `firm.dividend_buffer_days` of [`Self::buffer_cost`] plus the coin to
    /// buy the capital its planned runs lack, held to its share of the coin
    /// on the market, `firm.reserve_coin_share` over the live firms, plus
    /// the starting capital still held.
    pub reserve_target: f64,
    /// Units of each good posted for sale this morning.
    ///
    /// [`Self::post_sale_offers`] writes it. [`Self::clear_sold`] clears
    /// it, so a morning with no offer reads as 0 instead of yesterday.
    pub day_offered: HashMap<usize, f64>,
    /// Units of each good this firm bid for today.
    ///
    /// Written as it shops and cleared with [`Self::clear_sold`], so a day
    /// with no bid reads as 0 instead of the line target.
    pub day_sought: HashMap<usize, f64>,
    /// Units of each good this firm bought today.
    ///
    /// Written on a completed purchase and cleared with [`Self::clear_sold`].
    pub day_bought: HashMap<usize, f64>,
    /// Reserved share of stock at the last close. Written before the clear.
    pub last_reserve_rate: f64,
    /// Sold value less input cost on each of the last days its budget
    /// closed, oldest first.
    ///
    /// [`Self::record_margin`] adds a day. [`Self::wage_cap`] reads them.
    pub margins: Vec<f64>,
    /// Days in a row no line finished a run, as of the last budget close.
    ///
    /// [`Self::record_margin`] counts it. At `firm.wage_idle_days` the owner
    /// wage stops, see [`Self::wage_cap`].
    pub idle_run_days: u32,
    /// Days in a row the purse held more than `firm.excess_over_ratio` times
    /// what the firm keeps. The market's owner pay counts it, and the excess
    /// share rises with it, see [`crate::game::market::excess_share`].
    pub days_over: u32,
    /// Dividends paid on each of the last days, profit and excess together,
    /// oldest first, over `firm.dividend_smooth_days`.
    ///
    /// [`Self::record_dividend`] adds a day. [`Self::average_dividend`]
    /// reads them.
    pub dividends: Vec<f64>,
    /// Input cost plus owner wage on each of the last days its budget
    /// closed, oldest first.
    ///
    /// [`Self::record_cost`] adds a day. [`Self::day_cost`] reads them.
    pub costs: Vec<f64>,
    /// Capital costs still being depreciated, oldest first.
    pub capital_costs: Vec<CapitalCost>,
    /// Whether the capital this firm started with has been put on
    /// [`Self::capital_costs`].
    pub capital_seeded: bool,
    /// Units of each good this firm makes that are booked as its own
    /// capital rather than sale stock. See [`Self::is_own_capital`].
    ///
    /// It is a split on the books only: the units stay in the good's row.
    /// [`Self::book_rot`] keeps it.
    pub own_capital: HashMap<usize, f64>,
    /// The coin this firm started with, in principal value, held out of
    /// the excess dividend while [`Self::held_days`] last.
    ///
    /// A founding sets it to the founding capital. Otherwise
    /// [`Market::pay_owners`] sets it to the firm's tender on its first
    /// day. `None` until then.
    pub starting_capital: Option<f64>,
    /// Days of [`Market::pay_owners`] left before all of
    /// [`Self::starting_capital`] is released.
    pub held_days: u32,
    /// Running cost the excess buffer is held against: the higher of
    /// [`Self::day_cost`] and a day of the firm's planned runs at its own
    /// paid prices and bids plus its owner wage.
    ///
    /// It rises to today's cost at once and falls a tenth of the way toward it, so a
    /// cut in iterations barely releases the reserve.
    pub buffer_cost: f64,
    /// Average units of its first line's first output that buyers sought
    /// past what was offered, over `firm.growth_window_days`.
    ///
    /// [`Self::planning`] moves it each day it has a market. `None` until
    /// then.
    pub unmet_trend: Option<f64>,
    /// Units of its first output each production line made per finished
    /// run, smoothed over `firm.demand_window_days`, by line index.
    ///
    /// [`Self::produce`] writes it. [`Self::planning`] reads it through
    /// [`Self::realized_per_run`].
    pub yields: HashMap<usize, f64>,
    /// Multi-day intent. The daily planner does not write this.
    pub strategy: FirmStrategy,
    /// Runs [`Self::cap_to_purse`] took off the lines' targets in the last
    /// planning, because the purse could not buy their inputs.
    ///
    /// A record only; no decision reads it. 0 means the purse held no line
    /// back. The visualizer shows it beside coin held.
    pub purse_cut: f64,
    /// Days in a row each line after the first, by process id, sat at the
    /// least target or could not fund a run.
    ///
    /// [`Self::planning`] writes it and drops a line once its count reaches
    /// `firm.line_drop_days`.
    pub line_idle_days: HashMap<usize, u32>,
    /// Days in a row each line after the first, by process id, did not pay
    /// for itself.
    ///
    /// [`Self::planning`] writes it from [`Self::line_books`] and drops a
    /// line once its count reaches `firm.line_drop_days`.
    pub line_loss_days: HashMap<usize, u32>,
    /// Later lines, by process id, held at the least target as the last
    /// supplier of their good instead of being dropped.
    ///
    /// [`Self::planning`] writes it, see [`Self::drop_weak_lines`]. A line
    /// leaves it once its idle and loss counts are under
    /// `firm.line_drop_days` again, or when it is dropped.
    pub held_lines: HashMap<usize, HeldLine>,
    /// Goods whose line did not clear its inputs at market prices at the
    /// last planning while buyers were not short of them.
    ///
    /// [`Self::planning`] writes it. [`Self::post_sale_offers`] offers only
    /// `firm.below_cost_offer_days` of average sales of these goods.
    pub below_cost: HashSet<usize>,
    /// This firm's bid and ask differentials, see [`crate::game::deal`].
    pub deal: crate::game::deal::DealBook,
    /// Days in a row the firm neither made nor sold each good its lines
    /// put out, by good id.
    ///
    /// [`Self::record_keeping`] writes it. A good with no entry has not had
    /// a day counted yet and counts as 0. See [`Self::supplies`].
    pub quiet_days: HashMap<usize, u32>,
    /// What each line made and bought on the last [`Self::produce`], by
    /// process id.
    pub line_books: HashMap<usize, LineBook>,
    /// Coin an owner paid into the firm for its new lines that those lines
    /// have not spent yet.
    ///
    /// [`Self::cap_to_purse`] lets the new lines draw on it beside the
    /// profit surplus, and the excess dividend leaves it in the firm.
    /// [`Self::record_keeping`] takes off what the new lines bought, and
    /// clears it once no line is new.
    pub line_fund: f64,
    /// Coin owners have paid into the firm for new lines, all told.
    pub owner_funded: f64,
    /// Days since each line the firm added was added, by process id.
    ///
    /// [`crate::playstate::PlayState::add_firm_lines`] sets a new line at 0
    /// and [`Self::planning`] adds one a day. A line under
    /// `firm.line_ramp_days` is new and is funded from the firm's profit
    /// surplus only, see [`Self::is_new_line`]. A line with no entry is a
    /// normal one.
    pub line_age: HashMap<usize, u32>,
    /// Coin a day this firm spends on research, see
    /// [`crate::game::techtree::TechTree::research`].
    ///
    /// A firm starts with none. Only a research goal grows it, see
    /// [`crate::game::personality::FirmGoal::Research`], and it stays when
    /// the goal ends. The firm buys research up to it each market day, at
    /// the market price and never over it. A day its purse cannot pay it
    /// all, it buys less and keeps the budget. [`Self::hold_research_budget`]
    /// shrinks it only when the firm cannot carry it.
    pub research_budget: f64,
    /// How many techs the firm's research aims at, split equally, see
    /// [`Self::research_targets`]. 1 by default.
    pub research_focus: usize,
    /// Smoothed profit a day of the firm without its new lines, over
    /// `firm.growth_window_days`, see [`Self::note_base_profit`]. `None`
    /// until planning first writes it.
    pub profit_avg: Option<f64>,
    /// Private stream notes for auctioned goods this firm holds.
    ///
    /// Keyed by the auctioned good. Updated after the day from sold +
    /// personal use of the derived good, capital cost 0.
    pub auction_notes: std::collections::HashMap<usize, crate::game::auction_note::AuctionNote>,
    /// Intent this firm recorded for the next auction. Planning writes it.
    pub auction_intent: Vec<crate::game::auction::AuctionIntent>,
    /// Shares currently issued. Whole units only. Set when shares are minted.
    pub shares_outstanding: f64,
    /// Time preference. 1.0 is neutral. Defaults to the market config.
    pub time_preference: f64,
    /// Weights that bias this firm's plan selection.
    pub personality: crate::game::personality::Personality,
    /// The short sequence of steps this firm is working through.
    pub plan: crate::game::personality::FirmPlan,
    /// Every line this firm added or dropped, in order. A record only.
    pub line_log: Vec<LineEvent>,
    /// Smoothed units a day this firm sought and bought of each good, as
    /// `(sought, bought)`, over `firm.demand_window_days`.
    ///
    /// [`Self::record_keeping`] writes it. A good sought more than it was
    /// bought is one the firm struggles to get, see
    /// [`Self::input_shortfall`].
    pub input_gap: HashMap<usize, (f64, f64)>,
    /// How the firm died. `None` while it lives. A record only.
    pub death: Option<DeathRecord>,
    /// Lines this firm has added since it was founded. A record only.
    pub lines_added: u32,
    /// Lines dropped for staying idle. A record only.
    pub lines_dropped_idle: u32,
    /// Lines dropped for not paying for themselves. A record only.
    pub lines_dropped_loss: u32,
    /// Runs ordered today for each line that batches, by line index.
    ///
    /// [`Self::plan_batches`] writes it at the end of planning. A line with
    /// no entry runs its target. An entry of 0 is a day the line idles.
    pub batch_runs: HashMap<usize, f64>,
    /// Runs each batching line has accrued toward its next batch, by line
    /// index. [`Self::plan_batches`] keeps it, and starts it over when a
    /// line is dropped, since a later line's index then changes.
    pub batch_tally: HashMap<usize, f64>,
    /// Runs each daily line, by line index, has missed and still owes, its
    /// backlog, see [`Self::plan_batches`]. A line with no entry owes nothing.
    /// At most `firm.backlog_days` days of its target.
    pub catch_up: HashMap<usize, f64>,
    /// Runs out of its backlog each daily line, by line index, added to
    /// today's order. [`Self::plan_batches`] writes it, and tomorrow's backlog
    /// takes it off before it adds what the line missed.
    pub catch_up_order: HashMap<usize, f64>,
    /// Inputs each line, by line index, is chronically short of.
    ///
    /// A daily line whose backlog reaches its cap, `firm.backlog_days` of its
    /// target, flags its required inputs that the firm could not fully buy,
    /// or all its required inputs when none shows a gap, and keeps the flag
    /// until the backlog falls under half the cap. A chronic input raises its
    /// bid faster, see `firm.chronic_bid_boost`, weighs a new line that makes
    /// it, see `firm.chronic_security_weight`, and adds to its good's shortage
    /// pressure. See [`Self::chronic_inputs`].
    pub chronic: HashMap<usize, Vec<usize>>,
}

/// What one production line made and bought on a day.
///
/// [`Firm::produce`] writes it. [`Firm::planning`] reads it when it weighs
/// whether a later line pays for itself.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LineBook {
    /// Value at market of the goods the line put out, sold or not.
    pub made_value: f64,
    /// Cost at market of the inputs the line bought. Goods an earlier line
    /// made the same day are not bought.
    pub bought: f64,
    /// Value at market of this line's output that a later line spent the
    /// same day.
    pub internal: f64,
}

/// Why a line event was logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEventKind {
    /// The firm added the line.
    Added,
    /// The firm dropped the line for staying idle.
    DroppedIdle,
    /// The firm dropped the line for not paying for itself.
    DroppedLoss,
}

/// What justified adding a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineReason {
    /// Buyers sought the line's good past what was offered or sold.
    Market,
    /// The firm's own lines spend the good.
    Own,
    /// The firm struggled to buy the good as an input.
    Security,
}

/// How a firm died, kept as a record.
///
/// [`Firm::planning`] writes it when the first line cannot fund a run. No
/// decision reads it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DeathRecord {
    /// Production lines the firm ran.
    pub lines: usize,
    /// Lines the firm had added since it was founded.
    pub lines_added: u32,
    /// Loose tender held, at market prices.
    pub purse: f64,
    /// What one run of the first line costs to buy.
    pub need: f64,
    /// The day's sales, at the price when they sold.
    pub sold_value: f64,
    /// The day's inputs bought.
    pub input_cost: f64,
    /// The owner wage paid that day.
    pub wage: f64,
    /// The owner dividend paid that day.
    pub dividend: f64,
    /// Cost of the inputs the lines after the first bought that day.
    pub later_bought: f64,
}

/// One line added or dropped, kept on the firm as a record.
///
/// No decision reads it. An add carries what the pick looked like; a drop
/// carries only the process and the kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineEvent {
    /// The turn of an add. 0 for a drop.
    pub turn: u64,
    /// The line's process.
    pub process: usize,
    pub kind: LineEventKind,
    /// The relatedness weight of the pick, or `None` when unrelated. 1 for a
    /// drop.
    pub relation: Option<f64>,
    /// Share of the drawn pool's weight the pick held.
    pub share: f64,
    /// Share of the drawn pool's weight its heaviest candidate held.
    pub top_share: f64,
    /// Candidates in the drawn pool.
    pub pool: usize,
    /// Candidates with a positive margin before the demand and cost
    /// filters.
    pub all_pool: usize,
    /// Share of those candidates' weight the heaviest held.
    pub all_top_share: f64,
    /// Why the line was added. `Market` for a drop.
    pub reason: LineReason,
    /// Return on cost of the pick: its margin over its spend.
    pub roi: f64,
    /// The profitability part of the pick weight, see
    /// [`crate::playstate::LineCandidate`].
    pub profit_weight: f64,
    /// The relatedness part of the pick weight. 1 when unrelated.
    pub relation_factor: f64,
    /// The security part of the pick weight. 1 when the firm has no
    /// shortfall in what the line makes.
    pub security_factor: f64,
    /// Units a day of market demand, own use and security shortfall the
    /// pick's good had.
    pub demand_market: f64,
    pub demand_own: f64,
    pub demand_security: f64,
    /// For a drop, the days in a row the line was idle and unprofitable.
    pub idle_days: u32,
    pub loss_days: u32,
}

/// # Needs Daily Input
///
/// Whether `process` has a required input other than time that rots in a
/// day, a decay rate of 1 or more, such as labor. `factuals` supplies the
/// goods, and a good it does not know does not count. Returns that.
pub fn needs_daily_input(process: &Process, factuals: &Factuals) -> bool {
    process.inputs.iter().any(|input| {
        !input.is_optional()
            && input.good != crate::game::good::TIME
            && factuals.get_good(input.good).is_some_and(|good| good.decay_rate >= 1.0 - 1e-9)
    })
}

/// One process the firm can run, plus the day's quota.
/// # Optional Goods
///
/// The optional inputs of `process` a new line lists, so the line may draw
/// them: every optional input but time, in recipe order, with every member
/// of a bucket slot, see [`crate::game::process::ProcessInput::members`],
/// so the line keeps the slot whichever member is current. A line still buys
/// one only when it keeps its value, see
/// [`crate::game::pop::optional_keeps_value`]. Returns those goods.
pub fn optional_goods(process: &Process) -> Vec<usize> {
    process
        .inputs
        .iter()
        .filter(|input| input.is_optional() && input.good != crate::game::good::TIME)
        .flat_map(|input| input.members().iter().copied())
        .collect()
}

#[derive(Debug, Clone)]
pub struct ProductionLine {
    pub process: usize,
    /// Iterations sought. `None` means as many as inputs allow.
    pub target: Option<f64>,
    /// Optional inputs the line is allowed to draw.
    pub inputs: Vec<usize>,
    /// Iterations this line was asked to run today.
    ///
    /// [`Firm::produce`] writes this before the run.
    pub attempted: f64,
    /// Iterations this line finished today.
    ///
    /// [`Firm::produce`] writes this from the process result.
    pub completed: f64,
}

/// Stock of one good held by a firm.
#[derive(Debug, Clone, Copy, Default)]
pub struct FirmPRow {
    pub quantity: f64,
    /// Units earmarked and not for sale.
    pub reserve: f64,
    /// Capital tied up in a run. Returned to `quantity` at decay.
    pub used: f64,
    /// Fresh units in `quantity`. [`Firm::decay_goods`] leaves this portion in place.
    ///
    /// [`Firm::record_keeping`] clears it after that night.
    pub fresh: f64,
    /// Units lost to rot tonight.
    ///
    /// [`Firm::decay_goods`] writes this. [`Firm::record_keeping`] clears it.
    pub lost: f64,
    /// Destroyed in production today. Already left `quantity`.
    pub consumed: f64,
    /// Units a haul destroyed today. Already left `quantity`.
    ///
    /// [`Firm::record_keeping`] clears it.
    pub spent: f64,
    /// Units sold today.
    ///
    /// A completed sale adds to this. [`Firm::record_keeping`] leaves it.
    /// The next market day clears it before the new sales.
    pub sold: f64,
    /// Units produced today, including decay byproducts when a run records them.
    pub produced: f64,
    /// Units produced on the last day.
    ///
    /// [`Firm::record_keeping`] copies `produced` here before clearing it.
    pub made: f64,
    /// Average units sold a day, recent days weighted most.
    ///
    /// `None` until [`Firm::record_keeping`] records the first day.
    pub sold_avg: Option<f64>,
    /// Average units sold a day over `firm.growth_window_days`.
    ///
    /// `None` until [`Firm::record_keeping`] records the first day.
    pub sold_trend: Option<f64>,
    /// Average units made a day over `firm.growth_window_days`.
    ///
    /// `None` until [`Firm::record_keeping`] records the first day.
    pub made_trend: Option<f64>,
}

/// Days a firm may fail to fund a run before it is marked dead.
const STARVE_DAYS: u32 = 5;

impl Firm {
    /// # New
    ///
    /// A firm with this id and name.
    ///
    /// An empty budget, and no property, production lines or held
    /// capital. It is not dead.
    pub fn new(id: usize, name: String) -> Self {
        Self {
            id,
            name,
            tech: crate::game::techtree::TechState::default(),
            property: HashMap::new(),
            production_line: vec![],
            budget: FirmBudget::default(),
            dead: false,
            starve_days: 0,
            reserve_target: 0.0,
            day_offered: HashMap::new(),
            day_sought: HashMap::new(),
            day_bought: HashMap::new(),
            last_reserve_rate: 0.0,
            margins: Vec::new(),
            idle_run_days: 0,
            days_over: 0,
            dividends: Vec::new(),
            costs: Vec::new(),
            capital_costs: Vec::new(),
            capital_seeded: false,
            own_capital: HashMap::new(),
            starting_capital: None,
            held_days: 0,
            buffer_cost: 0.0,
            unmet_trend: None,
            yields: HashMap::new(),
            strategy: FirmStrategy::default(),
            purse_cut: 0.0,
            line_idle_days: HashMap::new(),
            line_loss_days: HashMap::new(),
            held_lines: HashMap::new(),
            below_cost: HashSet::new(),
            deal: crate::game::deal::DealBook::default(),
            quiet_days: HashMap::new(),
            line_books: HashMap::new(),
            age: 0,
            calm_days: 0,
            settling: false,
            line_fund: 0.0,
            owner_funded: 0.0,
            line_age: HashMap::new(),
            research_budget: 0.0,
            research_focus: 1,
            profit_avg: None,
            auction_notes: std::collections::HashMap::new(),
            auction_intent: Vec::new(),
            shares_outstanding: 0.0,
            time_preference: 1.0,
            personality: crate::game::personality::Personality::default(),
            plan: crate::game::personality::FirmPlan::default(),
            line_log: Vec::new(),
            input_gap: HashMap::new(),
            death: None,
            lines_added: 0,
            lines_dropped_idle: 0,
            lines_dropped_loss: 0,
            batch_runs: HashMap::new(),
            batch_tally: HashMap::new(),
            catch_up: HashMap::new(),
            catch_up_order: HashMap::new(),
            chronic: HashMap::new(),
        }
    }

    /// # Record Cost
    ///
    /// Adds the day [`Self::budget`] closed on to [`Self::costs`].
    ///
    /// The day's cost is [`FirmBudget::input_cost`] plus
    /// [`FirmBudget::wage`] and [`FirmBudget::research`]. Only the last
    /// `days` costs are kept, and `days` of 0 keeps none.
    pub fn record_cost(&mut self, days: usize) {
        self.costs.push(self.budget.input_cost + self.budget.wage + self.budget.research);
        if self.costs.len() > days {
            let extra = self.costs.len() - days;
            self.costs.drain(..extra);
        }
    }

    /// # Day Cost
    ///
    /// This firm's recent running cost a day.
    ///
    /// The average of [`Self::costs`]. Returns that, or `None` when no
    /// costs are kept.
    pub fn day_cost(&self) -> Option<f64> {
        if self.costs.is_empty() {
            return None;
        }
        Some(self.costs.iter().sum::<f64>() / self.costs.len() as f64)
    }

    /// # Planned Input Cost
    ///
    /// What a day of this firm's planned runs would spend on inputs.
    ///
    /// Each line's runs are its target, or what it attempted when it has
    /// none, and the first line runs at least `floor`. A run's cost is the
    /// required inputs it spends, from [`line_value`] at `market` prices,
    /// and `factuals` supplies the processes. A line whose process is
    /// missing costs nothing. The firm buys none of its
    /// [`Self::own_supply`], so those units at `market` prices come off.
    /// Returns the sum, at least 0.
    pub fn planned_input_cost(&self, factuals: &Factuals, market: &Market, floor: f64) -> f64 {
        let own: f64 = self
            .own_supply(factuals)
            .iter()
            .map(|(&good, &units)| units * market_price(Some(market), good))
            .sum();
        let total: f64 = self.production_line
            .iter()
            .enumerate()
            .filter_map(|(at, line)| {
                let process = factuals.get_process(line.process)?;
                let mut runs = line.target.unwrap_or(line.attempted);
                if at == 0 {
                    runs = runs.max(floor);
                }
                Some(runs * line_value(process, Some(market), factuals).cost)
            })
            .sum();
        (total - own).max(0.0)
    }

    /// # First Line Cost
    ///
    /// What the first line's next run costs this firm to buy.
    ///
    /// `factuals` supplies the process and `firm.min_line_target`, and
    /// `market` the prices. The runs are the first line's target, or what it
    /// attempted when it has none, and at least the floor. The cost is
    /// [`purchase_cost`] of those runs: stock the firm holds, and units its
    /// other lines make for the first line the same day, come off the need.
    /// A firm with no first line or a missing process costs nothing.
    /// Returns that cost.
    pub fn first_line_cost(&self, factuals: &Factuals, market: &Market) -> f64 {
        let Some(line) = self.production_line.first() else {
            return 0.0;
        };
        let Some(process) = factuals.get_process(line.process) else {
            return 0.0;
        };
        let floor = factuals.config.firm.min_line_target;
        let runs = line.target.unwrap_or(line.attempted).max(floor);
        purchase_cost(self, process, market, factuals, runs)
    }

    /// # Line Order
    ///
    /// The order this firm's production lines run in.
    ///
    /// `factuals` supplies the processes. A line that puts out a good
    /// another line spends as a required destroyed or consumed input runs
    /// before that line, so the later line can use the good the same day.
    /// Of the lines with no supplier left to wait on, the lowest index runs
    /// first. When lines feed each other in a loop, or a process is
    /// missing, the order is the lines' own order. Returns the line
    /// indexes in run order.
    pub fn line_order(&self, factuals: &Factuals) -> Vec<usize> {
        let count = self.production_line.len();
        let natural: Vec<usize> = (0..count).collect();
        if count < 2 {
            return natural;
        }
        let mut makes = Vec::with_capacity(count);
        let mut spends = Vec::with_capacity(count);
        for line in &self.production_line {
            let Some(process) = factuals.get_process(line.process) else {
                return natural;
            };
            makes.push(made_goods(process));
            spends.push(spent_goods(process));
        }
        // `waits[b]` counts the suppliers line `b` still waits on.
        let mut waits = vec![0usize; count];
        let mut feeds: Vec<Vec<usize>> = vec![Vec::new(); count];
        for a in 0..count {
            for b in 0..count {
                if a != b && makes[a].iter().any(|good| spends[b].contains(good)) {
                    feeds[a].push(b);
                    waits[b] += 1;
                }
            }
        }
        let mut done = vec![false; count];
        let mut order = Vec::with_capacity(count);
        while order.len() < count {
            let Some(next) = (0..count).find(|&at| !done[at] && waits[at] == 0) else {
                return natural;
            };
            done[next] = true;
            order.push(next);
            for &fed in &feeds[next] {
                waits[fed] -= 1;
            }
        }
        order
    }

    /// # Own Supply
    ///
    /// Units of each good this firm's lines plan to put out and then spend
    /// the same day.
    ///
    /// `factuals` supplies the processes. The lines are walked in
    /// [`Self::line_order`], each at its target, or what it attempted when
    /// it has none. A line's required destroyed or consumed inputs take
    /// first from what the lines before it put out, up to its runs times
    /// the input's amount, and the units taken are the firm's own supply.
    /// Then its runs times each output's amount is added to what later
    /// lines can take. A missing process adds and takes nothing. A firm
    /// with fewer than two lines has none. Returns the units taken by good.
    pub fn own_supply(&self, factuals: &Factuals) -> HashMap<usize, f64> {
        let mut total: HashMap<usize, f64> = HashMap::new();
        for (_, good, units) in self.own_takes(factuals) {
            *total.entry(good).or_insert(0.0) += units;
        }
        total
    }

    /// # Own Cover
    ///
    /// Units of each good the line running `process` takes from the
    /// firm's own supply in a day.
    ///
    /// `factuals` supplies the processes. The takes are those of
    /// [`Self::own_supply`] that fall to that line. A process the firm does
    /// not run takes nothing. Returns the units by good.
    pub fn own_cover(&self, factuals: &Factuals, process: usize) -> HashMap<usize, f64> {
        let mut cover: HashMap<usize, f64> = HashMap::new();
        for (taker, good, units) in self.own_takes(factuals) {
            if taker == process {
                *cover.entry(good).or_insert(0.0) += units;
            }
        }
        cover
    }

    /// # Own Takes
    ///
    /// The walk behind [`Self::own_supply`].
    ///
    /// `factuals` supplies the processes. A line's runs are its order today,
    /// see [`Self::run_target`], so a line that idles between batches makes
    /// and takes nothing. Returns each take as the taking line's process id,
    /// the good and the units, in run order.
    fn own_takes(&self, factuals: &Factuals) -> Vec<(usize, usize, f64)> {
        let mut taken = Vec::new();
        if self.production_line.len() < 2 {
            return taken;
        }
        let mut pool: HashMap<usize, f64> = HashMap::new();
        for at in self.line_order(factuals) {
            let line = &self.production_line[at];
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            let runs = self.run_target(at).unwrap_or(line.attempted).max(0.0);
            if runs <= 0.0 {
                continue;
            }
            for input in &process.inputs {
                if input.good == TIME || input.is_optional() {
                    continue;
                }
                if !matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
                    continue;
                }
                let Some(left) = pool.get_mut(&input.good) else {
                    continue;
                };
                let take = left.min(runs * input.amount);
                if take > 0.0 {
                    *left -= take;
                    taken.push((line.process, input.good, take));
                }
            }
            for output in &process.outputs {
                if output.good != TIME {
                    *pool.entry(output.good).or_insert(0.0) += runs * output.amount;
                }
            }
        }
        taken
    }

    /// # Own Want
    ///
    /// Units of line `at`'s first output that the lines run after it plan
    /// to spend in a day.
    ///
    /// `factuals` supplies the processes. Each line after `at` in
    /// [`Self::line_order`] spends its target, or what it attempted when it
    /// has none, times the amount of that good it needs as a required
    /// destroyed or consumed input. A missing process, or a line with no
    /// output, wants nothing. Returns the sum.
    pub fn own_want(&self, factuals: &Factuals, at: usize) -> f64 {
        let Some(good) = self
            .production_line
            .get(at)
            .and_then(|line| factuals.get_process(line.process))
            .and_then(|process| process.outputs.first())
            .map(|output| output.good)
        else {
            return 0.0;
        };
        let order = self.line_order(factuals);
        let Some(place) = order.iter().position(|&line| line == at) else {
            return 0.0;
        };
        let mut want = 0.0;
        for &later in &order[place + 1..] {
            let line = &self.production_line[later];
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            let runs = line.target.unwrap_or(line.attempted).max(0.0);
            for input in &process.inputs {
                if input.good == good
                    && !input.is_optional()
                    && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
                {
                    want += runs * input.amount;
                }
            }
        }
        want
    }

    /// # Input Reserve
    ///
    /// The coin that buys `days` days of the inputs this firm's planned runs
    /// spend, past what it holds.
    ///
    /// Each line's runs are those of [`Self::planned_input_cost`]. For each
    /// required [`InputType::Destroyed`] or [`InputType::Consumed`] input
    /// other than time, `days` times the runs times its amount is the units
    /// the days need. The firm's stock of the good, and `days` of its
    /// [`Self::own_supply`] of it, count toward them, and the units still
    /// missing are priced at [`Market::reference_price`].
    /// `factuals` supplies the processes. A missing process adds nothing.
    /// Returns the sum.
    pub fn input_reserve(&self, factuals: &Factuals, market: &Market, floor: f64, days: f64) -> f64 {
        let mut units: HashMap<usize, f64> = HashMap::new();
        for (at, line) in self.production_line.iter().enumerate() {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            let mut runs = line.target.unwrap_or(line.attempted);
            if at == 0 {
                runs = runs.max(floor);
            }
            for input in &process.inputs {
                if input.good == TIME || input.is_optional() {
                    continue;
                }
                if !matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
                    continue;
                }
                *units.entry(input.good).or_insert(0.0) += days * runs * input.amount;
            }
        }
        let own = self.own_supply(factuals);
        units
            .into_iter()
            .map(|(good, need)| {
                let held = self.property.get(&good).map_or(0.0, |row| row.quantity)
                    + days * own.get(&good).copied().unwrap_or(0.0);
                (need - held).max(0.0) * market.reference_price(good)
            })
            .sum()
    }

    /// # Record Margin
    ///
    /// Adds the day [`Self::budget`] closed on to [`Self::margins`].
    ///
    /// The day's margin is [`FirmBudget::sold_value`] less
    /// [`FirmBudget::input_cost`], [`FirmBudget::rot_cost`] and
    /// [`FirmBudget::depreciation`]. Only the last `days` margins are kept,
    /// and `days` of 0 keeps none. A day no line finished a run adds one to
    /// [`Self::idle_run_days`], and any finished run sets it back to 0.
    pub fn record_margin(&mut self, days: usize) {
        self.idle_run_days = if self.production_line.iter().any(|line| line.completed > 1e-9) {
            0
        } else {
            self.idle_run_days.saturating_add(1)
        };
        let budget = &self.budget;
        self.margins
            .push(budget.sold_value - budget.input_cost - budget.rot_cost - budget.depreciation);
        if self.margins.len() > days {
            let extra = self.margins.len() - days;
            self.margins.drain(..extra);
        }
    }

    /// # Wage Cap
    ///
    /// The most this firm pays its owners as a wage today.
    ///
    /// `firm.wage_cap_share` of the lower of its average margin over its last
    /// `firm.wage_short_days` days and over all its kept days,
    /// [`Self::average_margin`], not below 0. A firm that is starving, see
    /// [`Self::starve_days`], or that finished no run in `firm.wage_idle_days`
    /// days, see [`Self::idle_run_days`], pays none. So the wage is paid out of
    /// margin and never drains a firm that is not earning. `config` is the
    /// firm config. Returns that, or `None` when no margins are kept, which
    /// sets no cap.
    pub fn wage_cap(&self, config: &crate::game::config::FirmConfig) -> Option<f64> {
        let long = self.average_margin()?;
        let idle = config.wage_idle_days > 0 && self.idle_run_days >= config.wage_idle_days;
        if self.starve_days > 0 || idle {
            return Some(0.0);
        }
        let days = (config.wage_short_days.max(1) as usize).min(self.margins.len());
        let recent = &self.margins[self.margins.len() - days..];
        let short = recent.iter().sum::<f64>() / days as f64;
        Some(config.wage_cap_share.clamp(0.0, 1.0) * short.min(long).max(0.0))
    }

    /// # Record Dividend
    ///
    /// Adds today's dividends, [`FirmBudget::dividend`], to
    /// [`Self::dividends`]. Only the last `days` are kept, and `days` of 0
    /// keeps none.
    pub fn record_dividend(&mut self, days: usize) {
        self.dividends.push(self.budget.dividend.max(0.0));
        if self.dividends.len() > days {
            let extra = self.dividends.len() - days;
            self.dividends.drain(..extra);
        }
    }

    /// # Average Dividend
    ///
    /// This firm's recent dividend a day: the mean of [`Self::dividends`], or
    /// 0 with none kept. Returns that.
    pub fn average_dividend(&self) -> f64 {
        if self.dividends.is_empty() {
            return 0.0;
        }
        self.dividends.iter().sum::<f64>() / self.dividends.len() as f64
    }

    /// # Chronic Inputs
    ///
    /// The inputs any of this firm's lines is chronically short of, see
    /// [`Self::chronic`]. Returns them.
    pub fn chronic_inputs(&self) -> HashSet<usize> {
        self.chronic.values().flatten().copied().collect()
    }

    /// # Average Margin
    ///
    /// This firm's recent margin a day.
    ///
    /// The average of [`Self::margins`]. Returns that, or `None` when no
    /// margins are kept.
    pub fn average_margin(&self) -> Option<f64> {
        if self.margins.is_empty() {
            return None;
        }
        let total: f64 = self.margins.iter().sum();
        Some(total / self.margins.len() as f64)
    }

    /// # Is Dead
    ///
    /// Whether this firm has been marked dead.
    ///
    /// Returns [`Self::dead`].
    pub fn is_dead(&self) -> bool {
        self.dead
    }

    /// # Review Strategy
    ///
    /// Updates [`Self::strategy`] from the firm's recent trends.
    ///
    /// Decrements `review_in` most days. When it hits zero, sets mode from
    /// sell-through and runway, leaves intent unchanged for now, and resets
    /// the review timer. A line that would not grow, with a big margin and
    /// lasting unmet demand, grows by [`Self::margin_push`] instead and the
    /// review is noted in [`FirmStrategy::pushed`]. Does not write production
    /// line targets.

    pub fn review_strategy(
        &mut self, window: u32, cash_target_days: f64, marks: u8, current: f64,
        process: &Process, market: Option<&Market>, factuals: &Factuals,
    ) {
        if self.strategy.review_in > 0 {
            self.strategy.review_in -= 1;
            return;
        }
        let process_id = process.id;
        if self.strategy.lines.is_empty() {
            self.strategy.lines.push(StrategyLine {
                process: process_id,
                target_runs: current,
                status: LineStatus::Active,
            });
        }
        let selling = self.selling_well(process, factuals);
        let has_trends = self.has_sales_trends(process);
        let unmet = self.unmet_trend.unwrap_or(0.0);
        let per_run = self.realized_per_run(0, process, market);
        // Lasting unmet is the only signal that more production can be consumed.
        // Marks and a rising price are not enough: they can be true while the
        // good is already covered, and a Grow that sticks for the review window
        // then overshoots.
        let lasting = unmet + 1e-9 >= per_run;
        let price_trend = output_price_trend(process, market);
        // A falling output price is a reason to ease off before the margin dies.
        // Grow only when there is lasting unmet demand. Without it, hold or shrink.
        let (mode, aim) = if price_trend < -0.005 && !selling {
            (StrategyMode::Shrink, (current * FIRM_SHRINK_AIM).max(FIRM_MIN_TARGET))
        } else if has_trends {
            if selling && lasting && price_trend >= -0.005 {
                (StrategyMode::Grow, (current * FIRM_GROW_AIM).max(current + run_step(current, true)))
            } else if !selling && (marks == 0 || unmet + 1e-9 < per_run * 0.5) {
                (StrategyMode::Shrink, (current * FIRM_SHRINK_AIM).max(FIRM_MIN_TARGET))
            } else {
                (StrategyMode::Hold, current)
            }
        } else if marks == 3 && lasting {
            (StrategyMode::Grow, (current * FIRM_GROW_AIM).max(current + run_step(current, true)))
        } else if marks == 0 || unmet + 1e-9 < per_run * 0.5 {
            (StrategyMode::Shrink, (current * FIRM_SHRINK_AIM).max(FIRM_MIN_TARGET))
        } else {
            (StrategyMode::Hold, current)
        };
        // A big margin with lasting unmet demand grows the line a little even
        // when its own sales trail its output. A falling price does not.
        let push = self.margin_push(process, market, factuals);
        let pushed = push > 0.0 && mode != StrategyMode::Grow && !self.settling;
        let (mode, aim) = if pushed { (StrategyMode::Grow, current * (1.0 + push)) } else { (mode, aim) };
        // A settling firm holds where it is rather than grow.
        let (mode, aim) = if self.settling && mode == StrategyMode::Grow { (StrategyMode::Hold, current) } else { (mode, aim) };
        self.strategy.pushed = pushed;
        self.strategy.reviews += 1;
        self.strategy.pushes += u32::from(pushed);
        self.strategy.mode = mode;
        if let Some(line) = self.strategy.lines.iter_mut().find(|line| line.process == process_id) {
            line.target_runs = aim;
        }
        // Ask for more runway after a shrink, less after a grow.
        self.strategy.cash_target_days = match mode {
            StrategyMode::Shrink => cash_target_days * 1.25,
            StrategyMode::Grow => cash_target_days * 0.9,
            StrategyMode::Hold => cash_target_days,
        };
        self.strategy.review_in = window.max(1);
    }


    /// # Margin Push
    ///
    /// The share of its target the first line may add at a review on the
    /// strength of its margin and the unmet demand it faces.
    ///
    /// `process` is the first line's recipe and `market` prices it. The push
    /// is 0 with no market, when `firm.margin_push_max` or
    /// `firm.margin_push_weight` is 0, when the recipe's margin, see
    /// [`crate::game::pop::LineValue::margin_percent`], is under
    /// `firm.margin_push_margin`, when the output price is falling, or when
    /// the line is not facing lasting unmet demand: [`Self::unmet_trend`],
    /// whole units sought past whole units offered, must be at least one
    /// run's output, see [`Self::realized_per_run`]. Otherwise it is
    /// `firm.margin_push_weight` for each run's output of that trend, at
    /// most `firm.margin_push_max`. Returns that share.
    pub fn margin_push(&self, process: &Process, market: Option<&Market>, factuals: &Factuals) -> f64 {
        let config = &factuals.config.firm;
        let Some(market) = market else {
            return 0.0;
        };
        if config.margin_push_max <= 0.0 || config.margin_push_weight <= 0.0 {
            return 0.0;
        }
        let Some(margin) = line_value(process, Some(market), factuals).margin_percent() else {
            return 0.0;
        };
        if margin / 100.0 + 1e-9 < config.margin_push_margin || output_price_trend(process, Some(market)) < -0.005 {
            return 0.0;
        }
        let per_run = self.realized_per_run(0, process, Some(market));
        if per_run <= 1e-9 {
            return 0.0;
        }
        let runs = self.unmet_trend.unwrap_or(0.0) / per_run;
        if runs + 1e-9 < 1.0 {
            return 0.0;
        }
        (config.margin_push_weight * runs).min(config.margin_push_max)
    }

    /// # Has Sales Trends
    ///
    /// Whether the first output has both a sold and a made trend.
    fn has_sales_trends(&self, process: &Process) -> bool {
        let Some(output) = process.outputs.first() else { return false; };
        self.property.get(&output.good).is_some_and(|row| {
            row.sold_trend.is_some() && row.made_trend.is_some()
        })
    }
    /// # Selling Well
    ///
    /// Whether the first output's sold trend covers the sell-share of its made trend.
    fn selling_well(&self, process: &Process, factuals: &Factuals) -> bool {
        let Some(output) = process.outputs.first() else { return true; };
        let Some(row) = self.property.get(&output.good) else { return true; };
        match (row.sold_trend, row.made_trend) {
            (Some(sold), Some(made)) if made > 1e-9 => {
                sold + 1e-9 >= factuals.config.firm.growth_sell_share * made
            }
            _ => true,
        }
    }



    /// # Produced Goods
    ///
    /// Goods these lines output.
    ///
    /// `factuals` supplies the process. A missing process is skipped.
    /// Returns the set of output good ids.
    pub fn produced_goods(&self, factuals: &Factuals) -> HashSet<usize> {
        let mut goods = HashSet::new();
        for line in &self.production_line {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            for output in &process.outputs {
                goods.insert(output.good);
            }
        }
        goods
    }

    /// # Decay Goods
    ///
    /// End-of-day decay for this firm's stock.
    ///
    /// `factuals` supplies each good. `used` returns to `quantity`, less
    /// the good's [`crate::game::good::Good::working_decay`] of it, its wear,
    /// or its decay rate when it has no wear, and none for an Exposure good
    /// with no wear. Then the aging part of
    /// `quantity` that was not used today decays by the good's rate, so a
    /// used unit wears and does not also rot. [`FirmPRow::fresh`]
    /// stays. [`GoodTag::Exposure`] skips decay while the good is owned.
    /// Byproducts are credited into `quantity`. [`FirmPRow::lost`] is the
    /// units that wore or rotted.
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
    }

    /// # Holding
    ///
    /// Units of `good` this firm holds.
    ///
    /// The row's [`FirmPRow::holding`]. A good the firm has never held is 0.
    /// Returns that amount.
    pub fn holding(&self, good: usize) -> f64 {
        self.property.get(&good).map(FirmPRow::holding).unwrap_or(0.0)
    }

    /// # Reset Day
    ///
    /// Clears yesterday's fresh marker and yesterday's production record.
    ///
    /// `fresh` and `produced` on every property row are set to 0. Quantity
    /// stays, so those units can rot on the coming night.
    pub fn reset_day(&mut self) {
        for row in self.property.values_mut() {
            row.fresh = 0.0;
            row.produced = 0.0;
        }
    }

    /// # Clear Property Records
    ///
    /// Zeros today's consumed counter. Leaves stock, `fresh`, and `produced`.
    pub fn clear_property_records(&mut self) {
        for row in self.property.values_mut() {
            row.consumed = 0.0;
        }
    }

    /// # Receive Good
    ///
    /// Adds `units` of `good` that this firm was given, such as research
    /// from an institution.
    ///
    /// `quantity` gains `units`. `fresh` and `produced` stay put, because
    /// this firm did not make the units. `units` is finite and `>= 0`.
    pub fn receive_good(&mut self, good: usize, units: f64) {
        debug_assert!(units.is_finite() && units >= 0.0);
        if units <= 0.0 {
            return;
        }
        self.property.entry(good).or_default().quantity += units;
    }

    /// # Release Good
    ///
    /// Removes up to `units` of `good` from on-hand stock.
    ///
    /// Old units go before fresh. `reserve` falls by the units that left,
    /// and not below 0. A missing good releases nothing. Returns the units
    /// removed.
    pub fn release_good(&mut self, good: usize, units: f64) -> f64 {
        debug_assert!(units.is_finite() && units >= 0.0);
        if units <= 0.0 {
            return 0.0;
        }
        let Some(row) = self.property.get_mut(&good) else {
            return 0.0;
        };
        let take = units.min(row.quantity).max(0.0);
        if take == 0.0 {
            return 0.0;
        }
        row.spend_aged_first(take);
        row.quantity -= take;
        row.reserve = (row.reserve - take).max(0.0);
        take
    }

    /// # Take Good
    ///
    /// Removes this good's row and returns the on-hand quantity.
    ///
    /// `fresh` is a portion of that quantity, so it is not added again.
    /// A missing good returns 0.
    pub fn take_good(&mut self, good: usize) -> f64 {
        self.property
            .remove(&good)
            .map(|row| row.quantity)
            .unwrap_or(0.0)
    }

    /// # Clear Sold
    ///
    /// Sets every property row's `sold` back to 0.
    ///
    /// The market day calls this before the new offers are posted.
    pub(crate) fn clear_sold(&mut self) {
        self.day_offered.clear();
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

    /// # Post Sale Offers
    ///
    /// Reserves this firm's inputs and lists the outputs it will sell.
    ///
    /// `factuals` supplies the processes and `firm.stock_offer_share`.
    /// Earlier reserves do not carry in. Required inputs are reserved
    /// first, then listed optionals that keep the iteration's margin.
    /// Prices in that check are 1. An output with anything left unreserved
    /// becomes one offer: the units made on the last day, up to what is
    /// unreserved, plus `stock_offer_share` of the unreserved units left
    /// over, and at least one whole unit when the firm has one unreserved. An
    /// output that made nothing on the last day offers the larger
    /// of that share and its [`FirmPRow::sold_avg`], up to what is
    /// unreserved. A good in [`Self::below_cost`] offers no more than
    /// `firm.below_cost_offer_days` of its average sales. A firm that could
    /// not fund a run today, see [`Self::starve_days`], offers all it has
    /// unreserved instead, a fire sale before it starves. Every output with
    /// a whole unit unreserved lists at least that unit, so a good the firm
    /// holds stays on the market. The rest is held stock and stays off the
    /// book, as do other goods. A dead firm lists nothing. Returns those offers, in good-id
    /// order.
    pub fn post_sale_offers(&mut self, factuals: &Factuals) -> Vec<SellOffer> {
        if self.is_dead() {
            return Vec::new();
        }
        for row in self.property.values_mut() {
            row.reserve = 0.0;
        }
        self.reserve_inputs(factuals);
        self.day_offered.clear();
        let outputs = self.produced_goods(factuals);
        let share = factuals.config.firm.stock_offer_share;
        let mut offers = Vec::new();
        for (&good, row) in &self.property {
            if !outputs.contains(&good) {
                continue;
            }
            let available = row.available();
            let made = row.made.min(available);
            // A day without a run still offers its usual sales from stock.
            let amount = if row.made > 0.0 {
                made + share * (available - made)
            } else {
                (share * available).max(row.sold_avg.unwrap_or(0.0).min(available))
            };
            // A good that sells below what its run costs is held back to a
            // few days of sales, so it stays listed without being dumped.
            // A firm that could not fund a run sells off all it has.
            let hold_days = factuals.config.firm.below_cost_offer_days;
            let amount = if self.starve_days > 0 {
                available
            } else if hold_days > 0.0 && self.below_cost.contains(&good) {
                let floor = if available >= 1.0 { 1.0 } else { available };
                amount.min((hold_days * row.sold_avg.unwrap_or(0.0)).max(floor))
            } else {
                amount
            };
            // A whole unit is the smallest sale, so a firm with a unit on
            // hand lists it rather than a fraction the market would cut away.
            let amount = if amount > 0.0 && amount < 1.0 && available >= 1.0 { 1.0 } else { amount };
            if amount > 0.0 {
                self.day_offered.insert(good, amount);
                offers.push(SellOffer {
                    seller: Actor::Firm(self.id),
                    good,
                    amount,
                });
            }
        }
        offers.sort_by_key(|offer| offer.good);
        offers
    }

    /// # Market Day
    ///
    /// Buys this firm's inputs from the open offers.
    ///
    /// `market` prices the goods. `factuals` supplies the processes.
    /// `offers` are the sell offers already posted, including this firm's.
    /// `pops` and the other firm slices are the sellers. This firm is not
    /// in either slice. `rng` draws the seller. Lines that spend the same
    /// good bid for the sum of their needs, see [`shop_firm`]. Required
    /// inputs are bought before listed optionals. An optional is bought only when it keeps
    /// the iteration's margin. Research the firm's budget pays for comes
    /// after the inputs and before the buffer, at the market price, see
    /// [`Self::research_budget`]. Time is not bought. An open line buys the
    /// iterations its coins can pay for, on top of the inputs already in
    /// stock. A line with a target buys the gap up to that target. A target
    /// of 0 buys nothing. This firm does not buy its own offer. A dead firm
    /// buys nothing. Returns the bids and the completed exchanges.
    pub(crate) fn market_day(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut Vec<SellOffer>,
        pops: &mut [Pop],
        firms_before: &mut [Firm],
        firms_after: &mut [Firm],
        rng: &mut dyn RngCore,
    ) -> ShopBook {
        let mut index = crate::game::pop::OfferIndex::default();
        self.market_day_with(market, factuals, offers, &mut index, pops, firms_before, firms_after, rng)
    }

    /// [`Firm::market_day`] with the day's offer index, which every shop of
    /// the day shares.
    pub(crate) fn market_day_with(
        &mut self,
        market: &Market,
        factuals: &Factuals,
        offers: &mut Vec<SellOffer>,
        index: &mut crate::game::pop::OfferIndex,
        pops: &mut [Pop],
        firms_before: &mut [Firm],
        firms_after: &mut [Firm],
        rng: &mut dyn RngCore,
    ) -> ShopBook {
        if self.is_dead() {
            return ShopBook::default();
        }
        crate::game::pop::shop_firm_with(
            self,
            firms_before,
            firms_after,
            pops,
            market,
            factuals,
            offers,
            index,
            rng,
        )
    }

    /// # Produce
    ///
    /// Runs this firm's production lines.
    ///
    /// `factuals` supplies the processes. `market` prices the run for the
    /// budget. No market prices every good at 1. The lines run in
    /// [`Self::line_order`], so a line spends what its suppliers made the
    /// same day. A good that two or more set lines destroy or consume is
    /// split by need: each line's run is cut to its share of what is on hand
    /// when its turn comes, see [`Self::shared_share`], so 50 labor for two
    /// lines that each need 50 runs both at half. A missing process is
    /// skipped, and so is one neither this firm's tech nor `market`'s has
    /// opened, see [`crate::game::techtree::TechTree::is_process_open`].
    /// `Some(0)` does not run. `None` runs
    /// as many iterations as the required inputs on hand allow. Each line
    /// records the iterations it was asked for and the iterations it
    /// finished. A line that finished some runs moves its entry in
    /// [`Self::yields`] one `firm.demand_window_days` share of the way
    /// toward the units of its first output it made per run; the first
    /// such day sets it. Process effects are not stored. A dead firm
    /// records a run of 0 on every line.
    pub fn produce(&mut self, factuals: &Factuals, market: Option<&Market>) {
        if self.is_dead() {
            // Yesterday's ask would still be on the line.
            for line in &mut self.production_line {
                line.attempted = 0.0;
                line.completed = 0.0;
            }
            return;
        }
        let lines: Vec<(usize, Option<f64>, Vec<usize>)> = self
            .production_line
            .iter()
            .enumerate()
            .map(|(at, line)| (line.process, self.run_target(at), line.inputs.clone()))
            .collect();
        let mut need_left = shared_needs(&lines, factuals);
        // Units earlier lines made today that no line has spent yet.
        let mut own_made: HashMap<usize, f64> = HashMap::new();
        // The process that put out each good in `own_made`.
        let mut makers: HashMap<usize, usize> = HashMap::new();
        self.line_books.clear();
        for index in self.line_order(factuals) {
            let (process_id, target, optional) = lines[index].clone();
            let Some(process) = factuals.get_process(process_id) else {
                self.record_run(index, 0.0, 0.0);
                continue;
            };
            // A process neither this firm nor its market has unlocked does not run.
            let mut holders = vec![&self.tech];
            holders.extend(market.map(|market| &market.tech));
            if !factuals.tech_tree.is_process_open(process, &holders) {
                self.record_run(index, 0.0, 0.0);
                continue;
            }
            // The ask is measured before the run spends inputs.
            let attempted = self.planned_iterations(process, target);
            let run_target = match target {
                Some(n) => {
                    debug_assert!(n.is_finite() && n >= 0.0);
                    if n == 0.0 {
                        self.record_run(index, 0.0, 0.0);
                        continue;
                    }
                    Some(n)
                }
                None => None,
            };
            // A line that shares a good with later lines takes only its
            // share of what is on hand, so short goods slow every line
            // that spends them alike.
            let run_target = match run_target {
                Some(n) => {
                    let share = self.shared_share(process, &need_left);
                    for input in process.inputs.iter().filter(|input| splits_by_runs(input)) {
                        if let Some(left) = need_left.get_mut(&input.good) {
                            *left = (*left - n * input.amount).max(0.0);
                        }
                    }
                    if n * share <= 1e-12 {
                        self.record_run(index, attempted, 0.0);
                        continue;
                    }
                    Some(n * share)
                }
                None => None,
            };
            let inputs = self.line_inputs(process, &optional);
            let result = process.do_process(&inputs, run_target, factuals);
            self.apply_result(&result);
            let book = self.note_run(&result, market, &mut own_made, process_id, &mut makers);
            let entry = self.line_books.entry(process_id).or_default();
            entry.made_value += book.made_value;
            entry.bought += book.bought;
            self.record_run(index, attempted, result.iterations);
            if let Some(output) = process.outputs.first() {
                if result.iterations > 1e-9 {
                    let made = result.changes.get(&output.good).copied().unwrap_or(0.0).max(0.0)
                        / result.iterations;
                    let window = factuals.config.firm.demand_window_days.max(1.0);
                    let entry = self.yields.entry(index).or_insert(made);
                    *entry += (made - *entry) / window;
                }
            }
        }
    }

    /// # Record Keeping
    ///
    /// Clears this firm's day counters.
    ///
    /// `factuals` supplies `firm.demand_window_days` and
    /// `firm.growth_window_days`. Today's `sold` moves `sold_avg` one
    /// demand window's share of the way toward it, and `sold_trend` one
    /// growth window's share. Today's `produced` moves `made_trend` the same
    /// way. The first day sets each to today's value. `produced` is copied
    /// to `made`. Then `produced`,
    /// `consumed`, `spent`, `lost`, `reserve`, and `fresh` return to 0.
    /// `sold` stays. Quantity stays. The budget stays. Each good the firm's
    /// lines put out adds a day to [`Self::quiet_days`] when the firm made
    /// and sold none of it today, and starts over at 0 otherwise. A good no
    /// line puts out leaves the count. What the new lines, see
    /// [`Self::is_new_line`] under `firm.line_ramp_days`, bought today comes
    /// off [`Self::line_fund`], to at least 0, and the fund is cleared when
    /// no line is new.
    pub fn record_keeping(&mut self, factuals: &Factuals) {
        self.note_input_gap(factuals.config.firm.demand_window_days);
        if self.line_fund > 0.0 {
            let ramp = factuals.config.firm.line_ramp_days;
            let new: Vec<usize> = self
                .production_line
                .iter()
                .skip(1)
                .filter(|line| self.is_new_line(line.process, ramp))
                .map(|line| line.process)
                .collect();
            let bought: f64 = new.iter().map(|process| self.line_books.get(process).map_or(0.0, |book| book.bought)).sum();
            self.line_fund = if new.is_empty() { 0.0 } else { (self.line_fund - bought).max(0.0) };
        }
        let outputs = self.produced_goods(factuals);
        self.quiet_days.retain(|good, _| outputs.contains(good));
        for good in outputs {
            let active = self
                .property
                .get(&good)
                .is_some_and(|row| row.produced > 1e-9 || row.sold > 1e-9);
            let days = self.quiet_days.entry(good).or_insert(0);
            *days = if active { 0 } else { days.saturating_add(1) };
        }
        let window = factuals.config.firm.demand_window_days;
        let growth = factuals.config.firm.growth_window_days;
        let mut reserved = 0.0;
        let mut total = 0.0;
        for row in self.property.values() {
            reserved += row.reserve;
            total += row.quantity;
        }
        self.last_reserve_rate = if total > 0.0 { reserved / total } else { 0.0 };
        for row in self.property.values_mut() {
            row.sold_avg = Some(match row.sold_avg {
                Some(avg) => avg + (row.sold - avg) / window,
                None => row.sold,
            });
            row.sold_trend = Some(trend_step(row.sold_trend, row.sold, growth));
            row.made_trend = Some(trend_step(row.made_trend, row.produced, growth));
            row.made = row.produced;
            row.produced = 0.0;
            row.consumed = 0.0;
            row.spent = 0.0;
            row.lost = 0.0;
            row.reserve = 0.0;
            row.fresh = 0.0;
        }
    }

    /// # Note Input Gap
    ///
    /// Moves [`Self::input_gap`] toward today's bids and purchases.
    ///
    /// Each good the firm sought or has a gap for moves its smoothed units
    /// sought and bought one part in `window` toward today's
    /// [`Self::day_sought`] and [`Self::day_bought`]. The first day a good
    /// is sought sets it. A window below 1 counts as 1.
    pub(crate) fn note_input_gap(&mut self, window: f64) {
        let window = window.max(1.0);
        let mut goods: Vec<usize> = self.day_sought.keys().copied().collect();
        goods.extend(self.input_gap.keys().copied());
        goods.sort_unstable();
        goods.dedup();
        for good in goods {
            let sought = self.day_sought.get(&good).copied().unwrap_or(0.0);
            let bought = self.day_bought.get(&good).copied().unwrap_or(0.0).min(sought.max(0.0));
            match self.input_gap.get_mut(&good) {
                Some(entry) => {
                    entry.0 += (sought - entry.0) / window;
                    entry.1 += (bought - entry.1) / window;
                }
                None => {
                    self.input_gap.insert(good, (sought, bought));
                }
            }
        }
    }

    /// # Line Stalled
    ///
    /// Whether the line at `at`, running `process`, made none of its first
    /// output today or the firm sold none of it.
    ///
    /// Made is the line's `completed` runs. Sold is the output's `sold` in
    /// [`Self::property`]. A missing line or a process with no output is
    /// stalled. Returns that.
    fn line_stalled(&self, at: usize, process: &Process) -> bool {
        let made = self.production_line.get(at).is_some_and(|line| line.completed > 1e-9);
        let sold = process
            .outputs
            .first()
            .and_then(|output| self.property.get(&output.good))
            .is_some_and(|row| row.sold > 1e-9);
        !(made && sold)
    }

    /// # Supplies
    ///
    /// Whether this firm is supplying `good` to the market.
    ///
    /// The good is an output of one of its lines, see
    /// [`Self::produced_goods`], and the firm made or sold some of it within
    /// the last `window` days, its [`Self::quiet_days`] under `window`. A
    /// firm whose lines put out the good but that has done neither does not
    /// supply it. `factuals` supplies the processes. A dead firm supplies
    /// nothing. Returns that.
    pub fn supplies(&self, factuals: &Factuals, good: usize, window: u32) -> bool {
        !self.is_dead()
            && self.produced_goods(factuals).contains(&good)
            && self.quiet_days.get(&good).copied().unwrap_or(0) < window.max(1)
    }

    /// # Is New Line
    ///
    /// Whether the line running `process` is still new.
    ///
    /// `ramp_days` is `firm.line_ramp_days`. A line is new when
    /// [`Self::line_age`] holds it under `ramp_days` days. A line the firm
    /// did not add, or one aged `ramp_days` or more, is not new. Returns that
    /// check.
    pub fn is_new_line(&self, process: usize, ramp_days: u32) -> bool {
        self.line_age.get(&process).is_some_and(|&age| age < ramp_days)
    }

    /// # Line Sold Value
    ///
    /// What the firm sold today of the goods `process` puts out, at market
    /// price.
    ///
    /// `process` is the line's process and `market` prices the goods. Each
    /// output good's sold units are shared evenly by the firm's lines that
    /// put out the same good. No market prices every good at 1. Returns the
    /// sum.
    fn line_sold_value(&self, factuals: &Factuals, market: Option<&Market>, process: &Process) -> f64 {
        process
            .outputs
            .iter()
            .filter(|output| output.good != TIME)
            .map(|output| {
                let makers = self
                    .production_line
                    .iter()
                    .filter(|line| {
                        factuals
                            .get_process(line.process)
                            .is_some_and(|other| other.outputs.iter().any(|row| row.good == output.good))
                    })
                    .count()
                    .max(1) as f64;
                let units = self.property.get(&output.good).map_or(0.0, |row| row.sold);
                units / makers * market_price(market, output.good)
            })
            .sum()
    }

    /// # Note Base Profit
    ///
    /// Moves [`Self::profit_avg`] toward today's profit without the new
    /// lines.
    ///
    /// Today's profit is [`FirmBudget::sold_value`] less
    /// [`FirmBudget::input_cost`], [`FirmBudget::rot_cost`],
    /// [`FirmBudget::depreciation`] and [`FirmBudget::wage`], as in
    /// [`Self::made_a_profit`], and less [`FirmBudget::research`]. The inputs the new lines bought today (their
    /// [`LineBook::bought`]) are added back, and the value of what they sold,
    /// see [`Self::line_sold_value`], is taken off, so the figure is what the
    /// firm's other lines earned after their own costs and the owner wage. The
    /// first day sets the average; after that it moves one part in
    /// `firm.growth_window_days` toward today's figure.
    fn note_base_profit(&mut self, factuals: &Factuals, market: Option<&Market>) {
        let ramp = factuals.config.firm.line_ramp_days;
        let budget = &self.budget;
        let mut today = budget.sold_value
            - budget.input_cost
            - budget.rot_cost
            - budget.depreciation
            - budget.wage
            - budget.research;
        for line in &self.production_line {
            if !self.is_new_line(line.process, ramp) {
                continue;
            }
            today += self.line_books.get(&line.process).map_or(0.0, |book| book.bought);
            if let Some(process) = factuals.get_process(line.process) {
                today -= self.line_sold_value(factuals, market, process);
            }
        }
        let window = factuals.config.firm.growth_window_days.max(1.0);
        self.profit_avg = Some(match self.profit_avg {
            Some(average) => average + (today - average) / window,
            None => today,
        });
    }

    /// # Research Targets
    ///
    /// The techs this firm's research aims at today.
    ///
    /// The industry is every category on the processes of the firm's lines.
    /// `market` is its market's tech, which counts as known. The targets
    /// are the first [`Self::research_focus`] techs of
    /// [`crate::game::techtree::TechTree::research_targets`]: the lowest
    /// tier unknown tech in the industry, the lowest id on a tie. Returns
    /// them, empty when the firm has nothing left to research.
    pub fn research_targets(&self, factuals: &Factuals, market: &crate::game::techtree::TechState) -> Vec<usize> {
        let mut categories: Vec<String> = Vec::new();
        for line in &self.production_line {
            let Some(process) = factuals.get_process(line.process) else { continue };
            for tag in &process.categories {
                if !categories.contains(tag) {
                    categories.push(tag.clone());
                }
            }
        }
        factuals.tech_tree.research_targets(&categories, &[&self.tech, market], self.research_focus)
    }

    /// # Grow Research Budget
    ///
    /// Adds [`crate::game::personality::RESEARCH_GOAL_SHARE`] of
    /// [`Self::profit_surplus`], the firm's average profit at least 0, to
    /// [`Self::research_budget`]. A research goal calls it once when
    /// picked, so each pick adds another share. Returns the coin added.
    pub fn grow_research_budget(&mut self) -> f64 {
        let added = crate::game::personality::RESEARCH_GOAL_SHARE * self.profit_surplus();
        self.research_budget += added;
        added
    }

    /// # Hold Research Budget
    ///
    /// Shrinks [`Self::research_budget`] only when the firm cannot carry it,
    /// and holds it otherwise.
    ///
    /// A starving firm, see [`Self::starve_days`], halves it each day it
    /// starves. A firm whose average profit, [`Self::profit_avg`], is under
    /// 0 cuts it by that loss, to at least 0, since research is one of the
    /// costs in that figure. Any other firm keeps it as it is. It never grows
    /// here, see [`Self::grow_research_budget`]. A budget under a
    /// billionth is cleared.
    pub fn hold_research_budget(&mut self) {
        if self.research_budget <= 0.0 {
            return;
        }
        if self.starve_days > 0 {
            self.research_budget *= 0.5;
        } else if let Some(average) = self.profit_avg.filter(|average| *average < 0.0) {
            self.research_budget = (self.research_budget + average).max(0.0);
        }
        if self.research_budget < 1e-9 {
            self.research_budget = 0.0;
        }
    }

    /// # Profit Surplus
    ///
    /// The coin a day the firm's new lines may spend.
    ///
    /// [`Self::profit_avg`], at least 0: what the firm's other lines clear a
    /// day after their own costs and the owner wage. A firm that has not
    /// written it has none. Returns that.
    pub fn profit_surplus(&self) -> f64 {
        self.profit_avg.unwrap_or(0.0).max(0.0)
    }

    /// # Free Surplus
    ///
    /// What is left of [`Self::profit_surplus`] after what the firm's new
    /// lines bought today.
    ///
    /// `ramp_days` is `firm.line_ramp_days`. Each new line's
    /// [`LineBook::bought`] comes off, to at least 0. Returns that.
    pub fn free_surplus(&self, ramp_days: u32) -> f64 {
        let spent: f64 = self
            .production_line
            .iter()
            .filter(|line| self.is_new_line(line.process, ramp_days))
            .map(|line| self.line_books.get(&line.process).map_or(0.0, |book| book.bought))
            .sum();
        (self.profit_surplus() - spent).max(0.0)
    }

    /// # Input Shortfall
    ///
    /// The share of what this firm sought of `good` that it did not get.
    ///
    /// From [`Self::input_gap`]: one less the smoothed units bought over the
    /// smoothed units sought, from 0 to 1. A good the firm has not sought is
    /// 0. Returns that share.
    pub fn input_shortfall(&self, good: usize) -> f64 {
        match self.input_gap.get(&good) {
            Some(&(sought, bought)) if sought > 1e-9 => (1.0 - bought / sought).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// # Input Gap Units
    ///
    /// Units a day of `good` this firm sought and did not get, smoothed.
    ///
    /// From [`Self::input_gap`], at least 0. Returns that.
    pub fn input_gap_units(&self, good: usize) -> f64 {
        self.input_gap.get(&good).map_or(0.0, |&(sought, bought)| (sought - bought).max(0.0))
    }

    /// # Reserve Inputs
    ///
    /// Reserves production inputs up to each line's plan.
    ///
    /// `factuals` supplies the processes. A missing process is skipped.
    /// `Some(0)` reserves nothing. `Some(n)` reserves `n` iterations.
    /// `None` reserves as many iterations as the required inputs on hand
    /// allow. Every line's required inputs are reserved first. A factor is
    /// reserved once, at its listed amount. Units of
    /// [`Self::own_supply`] come off a destroyed or consumed input's need,
    /// so stock another line will make today stays free to sell. A listed
    /// optional is reserved after that, and only when it keeps the
    /// iteration's margin. A bucket slot reserves its members through
    /// [`Self::reserve_slot`].
    fn reserve_inputs(&mut self, factuals: &Factuals) {
        let lines: Vec<(usize, Option<f64>, Vec<usize>)> = self
            .production_line
            .iter()
            .enumerate()
            .map(|(at, line)| (line.process, self.run_target(at), line.inputs.clone()))
            .collect();
        let mut own = self.own_supply(factuals);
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
                let mut need = if matches!(input.input_type, InputType::Factor) {
                    input.amount
                } else {
                    iterations * input.amount
                };
                if matches!(input.input_type, InputType::Destroyed | InputType::Consumed) {
                    if let Some(left) = own.get_mut(&input.good) {
                        let take = left.min(need);
                        *left -= take;
                        need -= take;
                    }
                }
                self.reserve_slot(input, need);
            }
        }
        for (process_id, target, listed) in &lines {
            let Some(process) = factuals.get_process(*process_id) else {
                continue;
            };
            let iterations = self.planned_iterations(process, *target);
            if iterations <= 0.0 {
                continue;
            }
            for input in process.listed_optionals(listed) {
                // The member the run takes first, by what the firm holds.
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
    /// limits the run. The morning reserve is not subtracted.
    fn planned_iterations(&self, process: &Process, target: Option<f64>) -> f64 {
        match target {
            Some(n) => {
                debug_assert!(n.is_finite() && n >= 0.0);
                n
            }
            None => self.iterations_on_hand(process),
        }
    }

    /// # Iterations On Hand
    ///
    /// The most iterations `process` can run from property on hand.
    ///
    /// Only required inputs that are not factors limit the run. A bucket
    /// slot counts every member on hand. Returns 0 when no such input
    /// exists.
    fn iterations_on_hand(&self, process: &Process) -> f64 {
        let mut cap = None;
        for input in &process.inputs {
            if input.is_optional() || matches!(input.input_type, InputType::Factor) {
                continue;
            }
            debug_assert!(input.amount.is_finite() && input.amount > 0.0);
            let runs = input.units_by(|good| self.on_hand(good)) / input.amount;
            cap = Some(cap.map(|held: f64| held.min(runs)).unwrap_or(runs));
        }
        cap.unwrap_or(0.0)
    }

    /// # On Hand
    ///
    /// Quantity of `good`. A missing row is 0.
    fn on_hand(&self, good: usize) -> f64 {
        self.property.get(&good).map(|row| row.quantity).unwrap_or(0.0)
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
            row.reserve += take;
        }
        take
    }

    /// # Reserve Slot
    ///
    /// Reserves `need` units of the slot `input`, its members in
    /// [`crate::game::process::ProcessInput::draw_order`], each through
    /// [`Self::reserve_up_to`] until the need is met. A one-good slot
    /// reserves its good. Returns the units reserved.
    fn reserve_slot(&mut self, input: &crate::game::process::ProcessInput, need: f64) -> f64 {
        let mut left = need;
        for good in input.draw_order() {
            if left <= 0.0 {
                break;
            }
            left -= self.reserve_up_to(good, left);
        }
        need - left.max(0.0)
    }

    /// # Record Run
    ///
    /// Stores one line's ask and its finish.
    ///
    /// `index` selects the line. `attempted` is the iterations it was asked
    /// for. `completed` is the iterations it finished.
    fn record_run(&mut self, index: usize, attempted: f64, completed: f64) {
        debug_assert!(attempted.is_finite() && attempted >= 0.0);
        debug_assert!(completed.is_finite() && completed >= 0.0);
        self.production_line[index].attempted = attempted;
        self.production_line[index].completed = completed;
    }

    /// # Shared Share
    ///
    /// Share of its set run that line `process` may take of the goods it
    /// shares with other lines.
    ///
    /// `need_left` holds, for each shared good, the units the set lines that
    /// have not run yet today need, this line included, see
    /// [`shared_needs`]. For each required destroyed or consumed input of
    /// `process` in `need_left`, the share is the units on hand over the
    /// units still needed, at most 1. Returns the smallest of these, or 1
    /// when the line shares no good.
    fn shared_share(&self, process: &Process, need_left: &HashMap<usize, f64>) -> f64 {
        process
            .inputs
            .iter()
            .filter(|input| splits_by_runs(input))
            .filter_map(|input| need_left.get(&input.good).map(|&left| (input.good, left)))
            .map(|(good, left)| if left > 1e-9 { (self.on_hand(good) / left).min(1.0) } else { 1.0 })
            .fold(1.0, f64::min)
    }

    /// # Line Inputs
    ///
    /// On-hand quantity for the inputs one line may draw.
    ///
    /// A required input is included when its `quantity` is positive. An
    /// optional input is included only when `optional` lists it and that
    /// quantity is positive. Each member of a bucket slot is included the
    /// same way, and an optional bucket is listed when any member is. Any
    /// other good is left out.
    fn line_inputs(&self, process: &Process, optional: &[usize]) -> HashMap<usize, f64> {
        let mut inputs = HashMap::new();
        for input in &process.inputs {
            let listed = !input.is_optional() || input.members().iter().any(|good| optional.contains(good));
            if !listed {
                continue;
            }
            for &good in input.members() {
                let quantity = self.on_hand(good);
                if quantity > 0.0 {
                    inputs.insert(good, quantity);
                }
            }
        }
        inputs
    }

    /// # Note Run
    ///
    /// Adds `result` to this firm's budget.
    ///
    /// `market` prices the goods. No market prices every good at 1.
    /// `own_made` holds the units earlier lines put out today that no line
    /// has spent yet. A spent input takes from it first. Those units are
    /// own use: [`FirmBudget::internal_value`] gains them and
    /// [`FirmBudget::output_value`] loses them, since the earlier line
    /// added them. [`FirmBudget::input_cost`] gains the rest of each spent
    /// input. [`FirmBudget::output_value`] then gains the goods put out,
    /// and they are added to `own_made`, with `process` as their maker in
    /// `makers`. The value of the units a spent input took gives the maker's
    /// [`LineBook::internal`]. Time is skipped. Returns the line's book for
    /// the run: the value at `market` of the goods put out, whether or not a
    /// later line spends them, and the cost of the inputs bought.
    fn note_run(
        &mut self, result: &ProcessResult, market: Option<&Market>,
        own_made: &mut HashMap<usize, f64>, process: usize, makers: &mut HashMap<usize, usize>,
    ) -> LineBook {
        let (mut made_value, mut bought) = (0.0, 0.0);
        for (&good, &spent) in &result.spent {
            if good == TIME || spent <= 0.0 {
                continue;
            }
            let price = market_price(market, good);
            let own = own_made.get_mut(&good).map_or(0.0, |left| {
                let take = left.min(spent);
                *left -= take;
                take
            });
            self.budget.internal_value += own * price;
            if own > 0.0 {
                if let Some(&maker) = makers.get(&good) {
                    self.line_books.entry(maker).or_default().internal += own * price;
                }
            }
            self.budget.output_value -= own * price;
            self.budget.input_cost += (spent - own) * price;
            bought += (spent - own) * price;
        }
        for (&good, &change) in &result.changes {
            if good == TIME {
                continue;
            }
            let spent = result.spent.get(&good).copied().unwrap_or(0.0);
            let made = change + spent;
            if made > 0.0 {
                self.budget.output_value += made * market_price(market, good);
                made_value += made * market_price(market, good);
                *own_made.entry(good).or_insert(0.0) += made;
                makers.insert(good, process);
            }
        }
        LineBook { made_value, bought, internal: 0.0 }
    }

    /// # Apply Result
    ///
    /// Writes one process result onto this firm's property.
    ///
    /// Units destroyed are removed from `quantity` and added to `consumed`.
    /// Capital leaves `quantity` and is added to `used`. Aged units go
    /// before fresh. `reserve` falls by the units that left. Units put out
    /// are added to `quantity`, `produced`, and `fresh`. Effects are not
    /// stored.
    fn apply_result(&mut self, result: &ProcessResult) {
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
                    row.consumed += spent;
                }
                if used > 0.0 {
                    row.quantity -= used;
                    row.used += used;
                }
                if removed > 0.0 {
                    row.reserve = (row.reserve - removed).max(0.0);
                }
            }
            if made > 0.0 {
                self.add_made(good, made);
            }
        }
    }

    /// # Add Made
    ///
    /// Adds `amount` of `good` that this firm just produced.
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

    /// # Planning
    ///
    /// Sets the next target on each of this firm's production lines.
    ///
    /// `factuals` supplies the processes and the `firm.*` keys. `market`
    /// prices a run the firm still has to buy. No market cannot buy a
    /// missing input. A dead firm stays dead. A firm with no first line, or
    /// whose first process is missing, is left as it is. A firm that
    /// cannot fund its first line's target, at most one run, becomes dead
    /// and keeps its targets. A target may be a fraction of a run, since a
    /// process scales its inputs and outputs by the iterations it is given.
    ///
    /// The first line plans from the iterations it was asked to run. It
    /// rises by one [`run_step`] when the day was profitable, the run
    /// finished, and the firm sold, and [`Self::may_grow`] lets it. It holds
    /// when one or two of those are true. It falls by one step when none are,
    /// and it stops at [`FIRM_MIN_TARGET`]. A line of capital alone is not
    /// stepped by the marks: it steps toward its own aim below. Profitable
    /// means [`FirmBudget::output_value`] cleared [`FIRM_MIN_MARGIN`] on
    /// [`FirmBudget::input_cost`]. A later line starts from its own target.
    ///
    /// Each line is then held to demand, see [`Self::demand_target`]. A
    /// line with no target takes the demand target. When the line's first
    /// output had more sought than offered on `market` and the firm
    /// [`Self::made_a_profit`], its runs paid at market value, see
    /// [`Self::output_paid`], or one run is worth more than its inputs at
    /// market prices, the line is not held to demand, so it can grow past
    /// its sales; that last only for a line that made or sold none of its
    /// output today, which has no sales or output value to show a profit.
    /// While that output is short, such a line does not step down toward
    /// demand, and the first line does not step down on its marks, so held
    /// stock and days without a run or a sale do not shrink a line buyers
    /// are waiting on. Each of these holds only while the good is short and
    /// ends the first day offers cover the bids. When the firm did not make a profit and that
    /// output was not short, the line first gives up one iteration, down to
    /// [`FIRM_MIN_TARGET`], so a losing firm works back toward breaking
    /// even. A firm competes with subsistence like any other seller, so a
    /// good pops also make for themselves is planned the same way. With a
    /// market, the lines whose process is there are then held to what the
    /// firm can buy inputs for, see [`Self::cap_to_purse`]. Last, when
    /// every such line is under `firm.min_line_target`, the smallest nonzero
    /// plan, the first of them is raised to it, so the firm keeps working
    /// and needs only a plan above 0, however small. When the first line's
    /// output is short on `market` that floor is `firm.found_target`, so a
    /// firm facing demand it is not meeting does not shrink under the size
    /// it started at. The held stock comes off each line's demand spread over
    /// `firm.unsold_stock_days`. A line whose process needs only capital,
    /// such as land rented out, costs nothing more to run, so it skips all
    /// of that and its target is [`Self::capital_runs`], held to the runs
    /// that make `firm.rent_offer_share` of what was sought of its first
    /// output on `market`, at what a run of the line makes, see
    /// [`Self::realized_per_run`], when that share is above 0 and some was
    /// sought.
    ///
    /// Last, [`Self::plan_batches`] turns each line's plan under one run a
    /// day into tomorrow's order. A first line that idled today because of
    /// its batch cycle, see [`Self::is_resting`], earned no marks, so the
    /// marks do not step it, and its plan stays. A day it idles counts
    /// toward no drop, and does not bear on [`can_fund_one`], which reads the
    /// plan and not the order.

    /// # Strategy Aim
    ///
    /// The Active line target for `process`, if Strategy is tracking it.
    fn strategy_aim(&self, process: usize) -> Option<f64> {
        self.strategy.lines.iter().find(|line| {
            line.process == process && line.status == LineStatus::Active
        }).map(|line| line.target_runs)
    }

    /// # Step Toward
    ///
    /// One step from `current` toward `aim`, biased by Strategy mode.
    ///
    /// Hold freezes. Shrink allows a down step even on mixed marks.
    /// Grow steps up only on three marks and when [`Self::may_grow`] passes,
    /// so growth outside a goal stays reserved; a goal's growth is
    /// [`Self::apply_goal_target`]. Returns the new target.
    fn step_toward(
        &self, aim: f64, current: f64, marks: u8, process: &Process,
        market: Option<&Market>, factuals: &Factuals,
    ) -> f64 {
        match self.strategy.mode {
            StrategyMode::Hold => current,
            StrategyMode::Shrink => {
                if current > aim || marks == 0 {
                    self.gap_step(current, aim.min(current), FIRM_GAP_STEP).max(FIRM_MIN_TARGET)
                } else {
                    current
                }
            }
            StrategyMode::Grow => {
                // Do not climb if there is no lasting unmet. A Grow that was
                // set on an earlier review must not keep adding runs after
                // the demand has gone.
                let unmet = self.unmet_trend.unwrap_or(0.0);
                let per_run = self.realized_per_run(0, process, market);
                let has_demand = unmet + 1e-9 >= per_run * 0.5;
                if current + 1e-9 < aim && marks == 3 && has_demand && self.may_grow(process, current, market, factuals) {
                    let stepped = self.gap_step(current, aim, self.ramp_step(0, process, market, factuals));
                    self.cap_by_runway(stepped, process, market, factuals)
                } else if marks == 0 || !has_demand {
                    self.gap_step(current, aim.min(current), FIRM_GAP_STEP).max(FIRM_MIN_TARGET)
                } else {
                    current
                }
            }
        }
    }

    /// # Gap Step
    ///
    /// Moves `fraction` of the way from `current` to `aim`, at least one
    /// [`run_step`], and never past `aim`.
    fn gap_step(&self, current: f64, aim: f64, fraction: f64) -> f64 {
        gap_toward(current, aim, fraction)
    }

    /// # Cap By Runway
    ///
    /// Holds `proposed` to the runs the purse can fund for the cash target days.
    ///
    /// No market or a non-positive cash target leaves `proposed` alone.
    fn cap_by_runway(
        &self, proposed: f64, process: &Process, market: Option<&Market>, factuals: &Factuals,
    ) -> f64 {
        let Some(market) = market else { return proposed; };
        let days = if self.strategy.cash_target_days > 0.0 {
            self.strategy.cash_target_days
        } else {
            factuals.config.firm.growth_runway_days
        };
        if days <= 0.0 {
            return proposed;
        }
        let purse = firm_purse(self, market, factuals);
        // Linear search down from proposed until the cost fits. Runs are small.
        let mut runs = proposed;
        while runs > FIRM_MIN_TARGET && purse + 1e-9 < days * self.running_cost(process, runs, market, factuals) {
            runs -= run_step(runs, false);
        }
        runs.max(FIRM_MIN_TARGET)
    }

    /// # Execute Plan
    ///
    /// Works the share goals for the day: [`FirmGoal::Buyback`],
    /// [`FirmGoal::Reissue`] and [`FirmGoal::Acquire`] step the firm's bid or
    /// ask on a share each day it did not trade. The other goals act once
    /// when picked, see [`Self::start_goal`], and move their line in
    /// [`Self::apply_goal_target`]. `market` prices the shares; with none,
    /// nothing is done.
    ///
    /// [`FirmGoal::Buyback`]: crate::game::personality::FirmGoal::Buyback
    /// [`FirmGoal::Reissue`]: crate::game::personality::FirmGoal::Reissue
    /// [`FirmGoal::Acquire`]: crate::game::personality::FirmGoal::Acquire
    pub fn execute_plan(&mut self, _factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::FirmGoal;
        let Some(step) = self.plan.active().cloned() else { return; };
        let Some(market) = market else { return; };
        match step {
            FirmGoal::Buyback => {
                // Bid up on our own shares until half (rounded up) are back,
                // or only one remains outstanding.
                let id = crate::game::share::share_id(self.id);
                let outstanding = self.shares_outstanding;
                let total = crate::game::good::SHARES_PER_FIRM;
                let target = (outstanding / 2.0).ceil().max((total * 0.1).ceil()).min(outstanding);
                let have = self.holding(id);
                if outstanding <= 1.0 || have + 1e-9 >= target { return; }
                // Traded today: hold the bid. Do not chase a price that cleared.
                if market.goods.get(&id).is_some_and(|r| r.volume > 0.0) { return; }
                let price = market.price(id).max(1.0);
                let bid = self.deal.bid_abs.get(&id).copied().unwrap_or(price);
                self.deal.bid_abs.insert(id, bid * 1.1 + 1.0);
            }
            FirmGoal::Reissue => {
                let id = crate::game::share::share_id(self.id);
                if self.holding(id) <= self.plan.aim + 1e-9 { return; }
                // Sold today: hold the ask. Do not undersell a price that cleared.
                if market.goods.get(&id).is_some_and(|r| r.volume > 0.0) { return; }
                let price = market.price(id).max(1.0);
                let ask = self.deal.ask_abs.get(&id).copied().unwrap_or(price);
                self.deal.ask_abs.insert(id, (ask * 0.95).max(1.0));
            }
            FirmGoal::Acquire { firm } => {
                // Bid on one peer's shares up to 5. Industry filter is not
                // wired; all firms are producers for now.
                let id = crate::game::share::share_id(firm);
                if self.holding(id) + 1e-9 >= 5.0 { return; }
                let price = market.price(id).max(1.0);
                let bid = self.deal.bid_abs.get(&id).copied().unwrap_or(price);
                self.deal.bid_abs.insert(id, bid * 1.05 + 1.0);
            }
            _ => {}
        }
    }

    /// # Goal Line
    ///
    /// The line a new goal works on. With `best` it is the line whose recipe
    /// has the highest margin at `market` prices, see [`line_value`], so a
    /// growth goal builds on what already succeeds. Without, it is the least
    /// efficient line: the lowest return on cost, see [`Self::line_return`].
    /// Lines whose process `factuals` lacks, or whose measure cannot be
    /// read, are passed over. Returns its index, or 0 when none is read.
    fn goal_line(&self, factuals: &Factuals, market: Option<&Market>, best: bool) -> usize {
        let mut pick: Option<(usize, f64)> = None;
        for (at, line) in self.production_line.iter().enumerate() {
            let Some(process) = factuals.get_process(line.process) else { continue; };
            let measure = if best {
                line_value(process, market, factuals).margin_percent()
            } else {
                self.line_return(at, factuals, market)
            };
            let Some(margin) = measure else { continue; };
            let better = pick.is_none_or(|(_, kept)| if best { margin > kept + 1e-9 } else { margin + 1e-9 < kept });
            if better {
                pick = Some((at, margin));
            }
        }
        pick.map_or(0, |(at, _)| at)
    }

    /// # Line Take
    ///
    /// What line `at` took in and cost today, as `(revenue, cost)`.
    ///
    /// Revenue is the units of its outputs the firm sold today at `market`
    /// prices (shared evenly by the lines that put out the same good), plus
    /// the value of its output that a later line spent the same day,
    /// [`LineBook::internal`]. Cost is the inputs it bought, `wage_share` of
    /// the day's owner wage, and `firm.unrelated_line_cost` when the line
    /// ties to none of the firm's other lines, see
    /// [`crate::playstate::line_relation`]. A line with no book for the day
    /// bought nothing and used nothing. `factuals` supplies the processes;
    /// a missing process takes in nothing and has no relation cost.
    fn line_take(&self, at: usize, wage_share: f64, factuals: &Factuals, market: Option<&Market>) -> (f64, f64) {
        let process_id = self.production_line[at].process;
        let process = factuals.get_process(process_id);
        let managed = process.map_or(0.0, |process| {
            let others: Vec<&Process> = self
                .production_line
                .iter()
                .enumerate()
                .filter(|&(other, _)| other != at)
                .filter_map(|(_, line)| factuals.get_process(line.process))
                .collect();
            match crate::playstate::line_relation(process, &others, factuals) {
                Some(_) => 0.0,
                None => factuals.config.firm.unrelated_line_cost,
            }
        });
        let book = self.line_books.get(&process_id).copied().unwrap_or_default();
        let sold: f64 = process.map_or(0.0, |process| self.line_sold_value(factuals, market, process));
        (sold + book.internal, book.bought + wage_share + managed)
    }

    /// # Line Return
    ///
    /// Line `at`'s return on cost: what it takes in for each coin it costs.
    ///
    /// On a day the line bought inputs it is today's revenue over cost, see
    /// [`Self::line_take`], with an even share of the owner wage. Otherwise
    /// it is its recipe's output value over its input cost at `market`
    /// prices, see [`line_value`]. `factuals` supplies the processes.
    /// Returns that, or `None` when neither can be read.
    fn line_return(&self, at: usize, factuals: &Factuals, market: Option<&Market>) -> Option<f64> {
        let process_id = self.production_line.get(at)?.process;
        let bought = self.line_books.get(&process_id).is_some_and(|book| book.bought > 1e-9);
        if bought {
            let wage_share = self.budget.wage / self.production_line.len().max(1) as f64;
            let (revenue, cost) = self.line_take(at, wage_share, factuals, market);
            if cost > 1e-9 {
                return Some(revenue / cost);
            }
        }
        let value = line_value(factuals.get_process(process_id)?, market, factuals);
        (value.cost > 1e-9).then(|| value.output / value.cost)
    }

    /// # Should Close Line
    ///
    /// Whether a drop goal closes line `at` outright instead of trimming it.
    ///
    /// Only a line after the first closes; the first is trimmed, and left to
    /// the firm's own death check. It closes when it is really unprofitable,
    /// a return on cost, see [`Self::line_return`], under
    /// [`DROP_CLOSE_RETURN`], or inconsistent: its idle or losing streak, see
    /// [`Self::line_idle_days`] and [`Self::line_loss_days`], is at least
    /// [`DROP_CLOSE_STREAK`] of `firm.line_drop_days`. `factuals` supplies
    /// the processes and the key, and `market` the prices. Returns that.
    ///
    /// [`DROP_CLOSE_RETURN`]: crate::game::personality::DROP_CLOSE_RETURN
    /// [`DROP_CLOSE_STREAK`]: crate::game::personality::DROP_CLOSE_STREAK
    fn should_close_line(&self, at: usize, factuals: &Factuals, market: Option<&Market>) -> bool {
        use crate::game::personality::{DROP_CLOSE_RETURN, DROP_CLOSE_STREAK};
        if at == 0 || at >= self.production_line.len() {
            return false;
        }
        let poor = self.line_return(at, factuals, market).is_some_and(|ret| ret + 1e-9 < DROP_CLOSE_RETURN);
        let process_id = self.production_line[at].process;
        let limit = factuals.config.firm.line_drop_days as f64;
        let streak = self.line_idle_days.get(&process_id).copied().unwrap_or(0)
            .max(self.line_loss_days.get(&process_id).copied().unwrap_or(0)) as f64;
        let inconsistent = limit > 0.0 && streak + 1e-9 >= DROP_CLOSE_STREAK * limit;
        poor || inconsistent
    }

    /// # Remove Line
    ///
    /// Removes line `at` and everything kept for it by index or process.
    ///
    /// `idle_reason` picks the count it adds to, [`Self::lines_dropped_idle`]
    /// or [`Self::lines_dropped_loss`], and the kind it writes to
    /// [`Self::line_log`] with `idle_days` and `loss_days`. Its idle and
    /// loss counts, book and age go. [`Self::yields`] moves down to the new
    /// line indexes, and the batch orders and tallies, see
    /// [`Self::plan_batches`], start over.
    fn remove_line(&mut self, at: usize, idle_reason: bool, idle_days: u32, loss_days: u32) {
        let process_id = self.production_line[at].process;
        if idle_reason {
            self.lines_dropped_idle += 1;
        } else {
            self.lines_dropped_loss += 1;
        }
        self.line_log.push(LineEvent {
            turn: 0,
            process: process_id,
            kind: if idle_reason { LineEventKind::DroppedIdle } else { LineEventKind::DroppedLoss },
            relation: None,
            share: 0.0,
            top_share: 0.0,
            pool: 0,
            all_pool: 0,
            all_top_share: 0.0,
            reason: LineReason::Market,
            roi: 0.0,
            profit_weight: 0.0,
            relation_factor: 1.0,
            security_factor: 1.0,
            demand_market: 0.0,
            demand_own: 0.0,
            demand_security: 0.0,
            idle_days,
            loss_days,
        });
        self.line_idle_days.remove(&process_id);
        self.line_loss_days.remove(&process_id);
        self.line_books.remove(&process_id);
        self.line_age.remove(&process_id);
        self.production_line.remove(at);
        // Later lines move down an index, and the orders and tallies go by index.
        self.batch_runs.clear();
        self.batch_tally.clear();
        self.catch_up.clear();
        self.catch_up_order.clear();
        self.chronic.clear();
        self.yields = std::mem::take(&mut self.yields)
            .into_iter()
            .filter(|&(line, _)| line != at)
            .map(|(line, made)| (if line > at { line - 1 } else { line }, made))
            .collect();
    }

    /// # Goal Line At
    ///
    /// The index of the line the active goal moves: the add or drop goal's
    /// line. A sales goal moves the first line whose first output is its
    /// good, from `factuals`. Returns it, or `None` when the goal moves no
    /// line.
    fn goal_line_at(&self, factuals: &Factuals) -> Option<usize> {
        use crate::game::personality::FirmGoal;
        match self.plan.active()? {
            FirmGoal::AddLine { process } | FirmGoal::DropLine { process } => {
                self.production_line.iter().position(|line| line.process == *process)
            }
            FirmGoal::SalesTarget { good, .. } => self.production_line.iter().position(|line| {
                factuals.get_process(line.process).is_some_and(|p| p.outputs.first().is_some_and(|o| o.good == *good))
            }),
            _ => None,
        }
    }

    /// # Return On Cost
    ///
    /// Today's sales, [`FirmBudget::sold_value`], over the firm's day cost,
    /// see [`Self::day_cost`], at least 1. Returns that.
    fn return_on_cost(&self) -> f64 {
        self.budget.sold_value / self.day_cost().unwrap_or(1.0).max(1.0)
    }

    /// # Dearest Input
    ///
    /// The required input of `process` with the highest price on `market`.
    /// `factuals` supplies the process. Returns its good, or `None` when it
    /// has none.
    fn dearest_input(process: usize, factuals: &Factuals, market: &Market) -> Option<usize> {
        let process = factuals.get_process(process)?;
        process
            .inputs
            .iter()
            .filter(|input| !input.is_optional())
            .map(|input| (input.good, market.price(input.good)))
            .fold(None, |kept: Option<(usize, f64)>, (good, price)| match kept {
                Some((_, dear)) if dear >= price => kept,
                _ => Some((good, price)),
            })
            .map(|(good, _)| good)
    }

    /// # Goal Progress
    ///
    /// How far the active goal has come and how far it must go, as
    /// `(have, target)`. A save counts its fund against `days` of cost, an
    /// add or drop the distance its line's target has moved from where it
    /// started, a gather its holding, and a sales goal today's sales. Other
    /// goals have no pace. Returns that, or `None`.
    fn goal_progress(&self) -> Option<(f64, f64)> {
        use crate::game::personality::FirmGoal;
        let target_of = |process: usize| {
            self.production_line.iter().find(|line| line.process == process).map(|line| line.target.unwrap_or(line.attempted))
        };
        match self.plan.active()? {
            FirmGoal::SaveFor { days } => Some((self.plan.fund, days * self.day_cost().unwrap_or(1.0))),
            FirmGoal::AddLine { process } => target_of(*process).map(|target| (target - self.plan.base, self.plan.aim - self.plan.base)),
            FirmGoal::DropLine { process } => target_of(*process).map(|target| (self.plan.base - target, self.plan.base - self.plan.aim)),
            FirmGoal::Gather { good, target } => Some((self.holding(*good), *target)),
            FirmGoal::SalesTarget { good, per_day } => Some((self.property.get(good).map_or(0.0, |row| row.sold), *per_day)),
            _ => None,
        }
    }

    /// # Goal Met
    ///
    /// Whether the active goal is met today. An add is met when its line
    /// completes its aim in runs, a drop when its line's target is at or
    /// under its aim, a save when the fund covers `days` of cost, a price
    /// goal on a day the output sold with its ask at least 95% of the aim, a
    /// sales goal when today's sales reach `per_day`, and reduce-cost when
    /// return on cost, see [`Self::return_on_cost`], is up 5% on where it
    /// started, 15% for the most aggressive. A research goal is met at once,
    /// since it acts when picked. Returns that.
    fn goal_met(&self) -> bool {
        use crate::game::personality::FirmGoal;
        match self.plan.active() {
            Some(FirmGoal::AddLine { process }) => {
                self.production_line.iter().find(|l| l.process == *process)
                    .is_some_and(|l| l.completed + 1e-9 >= self.plan.aim)
            }
            Some(FirmGoal::DropLine { process }) => {
                self.production_line.iter().find(|l| l.process == *process)
                    .is_none_or(|l| l.target.unwrap_or(l.attempted) <= self.plan.aim + 1e-9)
            }
            Some(FirmGoal::SaveFor { days }) => self.plan.fund + 1e-9 >= days * self.day_cost().unwrap_or(1.0),
            Some(FirmGoal::PriceTarget { good, .. }) => {
                let sold = self.property.get(good).is_some_and(|row| row.sold > 1e-9);
                sold && self.deal.ask_abs.get(good).is_some_and(|ask| *ask + 1e-9 >= self.plan.aim * 0.95)
            }
            Some(FirmGoal::SalesTarget { good, per_day }) => {
                self.property.get(good).is_some_and(|r| r.sold + 1e-9 >= *per_day)
            }
            Some(FirmGoal::Buyback) => {
                let id = crate::game::share::share_id(self.id);
                let outstanding = self.shares_outstanding;
                let total = crate::game::good::SHARES_PER_FIRM;
                let target = (outstanding / 2.0).ceil().max((total * 0.1).ceil()).min(outstanding.max(1.0));
                outstanding <= 1.0 || self.holding(id) + 1e-9 >= target
            }
            Some(FirmGoal::Reissue) => self.holding(crate::game::share::share_id(self.id)) <= self.plan.aim + 1e-9,
            Some(FirmGoal::Acquire { firm }) => {
                self.holding(crate::game::share::share_id(*firm)) + 1e-9 >= 5.0
            }
            Some(FirmGoal::Gather { good, target }) => self.holding(*good) + 1e-9 >= *target,
            Some(FirmGoal::Research) => true,
            Some(FirmGoal::ReduceCost { .. }) => {
                let lift = 0.05 + 0.10 * self.personality.aggression.max(0.0);
                self.plan.base > 0.0 && self.return_on_cost() + 1e-9 >= self.plan.base * (1.0 + lift)
            }
            _ => false,
        }
    }

    /// # Start Goal
    ///
    /// Sets the active goal's start and aim, and makes its one market move.
    ///
    /// An add aims its line 25% over its target, up to 50% for the most
    /// aggressive, at least one run more. A drop closes its line outright
    /// when [`Self::should_close_line`] says so; otherwise it aims the line
    /// 25% under, down to 40% for the most passive, never under
    /// `FIRM_MIN_TARGET`. Each is counted in [`FirmPlan::stats`]. Above one run
    /// an aim is whole runs. A price goal aims 5% over its `target`, or 10%
    /// under it for an aggressive firm that made a profit, and sets the ask
    /// there. A sales goal eases the ask on its good 5%, up to 10% for the
    /// most aggressive. Reduce-cost keeps today's return on cost, see
    /// [`Self::return_on_cost`], and cuts the bid on its input 3%, up to 10%.
    /// A reissue aims to keep the treasury less the larger of half of it or
    /// a tenth of all shares. A research goal grows the research budget, see
    /// [`Self::grow_research_budget`]. After this the deal layer moves the asks and
    /// bids; the goal does not override them each day. `market` prices the
    /// moves; with none, they are skipped. `factuals` supplies the processes.
    ///
    /// [`FirmPlan::stats`]: crate::game::personality::FirmPlan::stats
    fn start_goal(&mut self, factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::FirmGoal;
        let Some(step) = self.plan.active().cloned() else { return; };
        let aggressive = self.personality.aggression.max(0.0);
        let passive = (-self.personality.aggression).max(0.0);
        let target_of = |firm: &Self, process: usize| {
            firm.production_line.iter().find(|line| line.process == process).map(|line| line.target.unwrap_or(line.attempted))
        };
        match step {
            FirmGoal::AddLine { process } => {
                if let Some(target) = target_of(self, process) {
                    let mut aim = (target * (1.25 + 0.25 * aggressive)).max(target + run_step(target, true));
                    if target >= 1.0 {
                        aim = aim.ceil();
                    }
                    self.plan.base = target;
                    self.plan.aim = aim;
                }
            }
            FirmGoal::DropLine { process } => {
                let at = self.production_line.iter().position(|line| line.process == process);
                if let Some(at) = at.filter(|&at| self.should_close_line(at, factuals, market)) {
                    // Really unprofitable or inconsistent: close the line.
                    let idle = self.line_idle_days.get(&process).copied().unwrap_or(0);
                    let loss = self.line_loss_days.get(&process).copied().unwrap_or(0);
                    self.held_lines.remove(&process);
                    self.remove_line(at, idle > loss, idle, loss);
                    self.plan.stats.closes += 1;
                } else if let Some(target) = target_of(self, process) {
                    self.plan.stats.trims += 1;
                    let mut aim = target * (0.75 - 0.15 * passive);
                    if target >= 1.0 {
                        aim = aim.floor();
                    }
                    self.plan.base = target;
                    self.plan.aim = aim.max(FIRM_MIN_TARGET).min(target);
                }
            }
            FirmGoal::PriceTarget { good, target } => {
                let mark = if self.personality.aggression > 0.3 && self.made_a_profit() { 0.9 } else { 1.05 };
                self.plan.aim = target * mark;
                if market.is_some() {
                    self.deal.ask_abs.insert(good, self.plan.aim);
                }
            }
            FirmGoal::SalesTarget { good, .. } => {
                if let Some(market) = market {
                    let ask = self.deal.ask_abs.get(&good).copied().unwrap_or(market.price(good));
                    self.deal.ask_abs.insert(good, ask * (1.0 - 0.05 - 0.05 * aggressive));
                }
            }
            FirmGoal::ReduceCost { input, .. } => {
                self.plan.base = self.return_on_cost();
                if let Some(market) = market {
                    let bid = self.deal.bid_abs.get(&input).copied().unwrap_or(market.price(input));
                    self.deal.bid_abs.insert(input, bid * (1.0 - 0.03 - 0.07 * aggressive));
                }
            }
            FirmGoal::Reissue => {
                let treasury = self.holding(crate::game::share::share_id(self.id));
                let total = crate::game::good::SHARES_PER_FIRM;
                let sell = (treasury / 2.0).ceil().max((total * 0.1).ceil()).min(treasury);
                self.plan.aim = (treasury - sell).max(0.0);
            }
            FirmGoal::Research => {
                self.grow_research_budget();
            }
            _ => {}
        }
    }

    /// # Apply Goal Target
    ///
    /// Moves the line the active goal works on toward the goal's aim. This
    /// is the focused driver of growth; growth outside a goal is reserved,
    /// see [`Self::step_toward`].
    ///
    /// `start` holds each line's target from the start of the day. An add
    /// steps its line up from there toward its aim, and a sales goal short
    /// of `per_day` with no more stock than a day's aim on hand steps the
    /// line that makes its good up one run. The day's earlier steps, organic
    /// growth or shrink, can only take the line higher. A goal grows only a
    /// successful line: its recipe pays at `market` prices, see
    /// [`recipe_pays`], and its good is short or it is selling well, see
    /// [`Self::selling_well`]. The purse cap that runs after still holds it
    /// to what the firm can buy. A drop steps its line
    /// down from `start` toward its aim, and the earlier steps can only take
    /// it lower. A step is `PACE_BOOST` times the gap over the goal's days,
    /// see [`crate::game::personality::plan_days`], at least one run step,
    /// whole runs above one run, and never past the aim. `factuals`
    /// supplies the processes.
    fn apply_goal_target(&mut self, start: &[f64], factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::{plan_days, FirmGoal, PACE_BOOST};
        let Some(at) = self.goal_line_at(factuals) else { return; };
        let Some(&from) = start.get(at) else { return; };
        let Some(process) = factuals.get_process(self.production_line[at].process) else { return; };
        let (aim, up) = match self.plan.active() {
            Some(FirmGoal::AddLine { .. }) => (self.plan.aim, true),
            Some(FirmGoal::DropLine { .. }) => (self.plan.aim, false),
            Some(FirmGoal::SalesTarget { good, per_day }) => {
                let row = self.property.get(good);
                let sold = row.map_or(0.0, |row| row.sold);
                let held = row.map_or(0.0, |row| row.quantity);
                if sold + 1e-9 >= *per_day || held > *per_day + 1e-9 {
                    return;
                }
                (from + run_step(from, true), true)
            }
            _ => return,
        };
        // A goal grows a successful line only: its recipe pays, and its good
        // is short or its sales keep up with what it makes.
        let short = market.is_some_and(|market| {
            process.outputs.first().and_then(|o| market.goods.get(&o.good)).is_some_and(|row| row.short_days > 0)
        });
        let successful = recipe_pays(process, market, factuals) && (short || self.selling_well(process, factuals));
        if up && (from + 1e-9 >= aim || !successful) {
            return;
        }
        if !up && from <= aim + 1e-9 {
            return;
        }
        let span = plan_days(&self.personality).max(1) as f64;
        let gap = (aim - from).abs();
        let mut size = (gap / span * PACE_BOOST).max(run_step(from, up));
        if from >= 1.0 {
            size = size.ceil();
        }
        let size = size.min(gap);
        let today = self.production_line[at].target.unwrap_or(from);
        self.production_line[at].target = Some(if up {
            today.max(from + size)
        } else {
            today.min(from - size).max(FIRM_MIN_TARGET)
        });
    }

    /// # Open Settling
    ///
    /// Puts this new firm in its settling phase, see [`Self::settling`].
    ///
    /// Its plan is one save goal of `firm.settle_save_days` of cost, so it
    /// sets coin aside, out of the excess dividend, from its first day. Does
    /// nothing when `firm.settle_max_days` is 0.
    pub fn open_settling(&mut self, factuals: &Factuals) {
        use crate::game::personality::{check_interval, plan_days, FirmGoal};
        let config = &factuals.config.firm;
        if config.settle_max_days == 0 {
            return;
        }
        self.settling = true;
        self.plan.steps = vec![FirmGoal::SaveFor { days: config.settle_save_days }];
        self.plan.current = 0;
        self.plan.fund = 0.0;
        self.plan.elapsed = 0;
        self.plan.held = 0;
        self.plan.check_in = check_interval(plan_days(&self.personality), 0);
    }

    /// # Settled
    ///
    /// Whether this firm has settled in. All must hold: it is at least
    /// `firm.settle_min_days` old; its average margin, see
    /// [`Self::average_margin`], is above 0; every line sells through, see
    /// [`Self::sells_through`], so its sold trend is `firm.growth_sell_share`
    /// of its made trend; its coin, see [`crate::game::pop::firm_purse`],
    /// covers its [`Self::reserve_target`] and its savings fund
    /// ([`FirmPlan::fund`]); and it has had no chronically short input, see
    /// [`Self::calm_days`], for `firm.settle_calm_days`. A day of starving
    /// does not count against it. With no market the coin check passes.
    /// `factuals` supplies the keys. Returns that.
    ///
    /// [`FirmPlan::fund`]: crate::game::personality::FirmPlan::fund
    pub fn settled(&self, market: Option<&Market>, factuals: &Factuals) -> bool {
        let config = &factuals.config.firm;
        if self.age < config.settle_min_days || self.calm_days < config.settle_calm_days {
            return false;
        }
        if !self.average_margin().is_some_and(|margin| margin > 0.0) {
            return false;
        }
        let sells = self
            .production_line
            .iter()
            .filter_map(|line| factuals.get_process(line.process))
            .all(|process| self.sells_through(process, factuals));
        if !sells {
            return false;
        }
        market.is_none_or(|market| firm_purse(self, market, factuals) + 1e-9 >= self.reserve_target + self.plan.fund)
    }

    /// # Update Settling
    ///
    /// Ends this firm's settling phase when it is over, see
    /// [`Self::settling`]. It ends when the firm is [`Self::settled`], and at
    /// `firm.settle_max_days` whatever its state, so a firm still losing
    /// then is under the normal rules. Its save goal is left as it is, and
    /// its fund carries into whatever follows. A firm not settling is left
    /// alone. `factuals` supplies the keys.
    pub fn update_settling(&mut self, market: Option<&Market>, factuals: &Factuals) {
        if !self.settling {
            return;
        }
        let max = factuals.config.firm.settle_max_days;
        if max == 0 || self.age >= max || self.settled(market, factuals) {
            self.settling = false;
        }
    }

    /// # Hold Settling Growth
    ///
    /// Takes back today's growth of every line of a settling firm.
    ///
    /// `before` holds each line's process and its target when planning
    /// began. A line now above that goes back to it; shrinking is kept. A
    /// firm not settling is left alone.
    fn hold_settling_growth(&mut self, before: &[(usize, f64)]) {
        if !self.settling {
            return;
        }
        for line in &mut self.production_line {
            let Some(&(_, from)) = before.iter().find(|(process, _)| *process == line.process) else {
                continue;
            };
            if line.target.unwrap_or(line.attempted) > from + 1e-9 {
                line.target = Some(from);
            }
        }
    }

    /// # Fund Goal
    ///
    /// Sets coin aside in [`FirmPlan::fund`] for a save goal, and holds the
    /// fund to the coin the firm has.
    ///
    /// The surplus is the firm's coin in `market`'s principal currency
    /// above [`Self::reserve_target`], [`Self::line_fund`] and the fund
    /// itself. A save goal adds [`crate::game::personality::fund_share`] of
    /// it at a pace of its whole target over the goal's days. Any other goal
    /// adds nothing. [`Market::pay_owners`] keeps the fund out of the excess
    /// dividend. With no market the coin is 0.
    ///
    /// [`FirmPlan::fund`]: crate::game::personality::FirmPlan::fund
    pub fn fund_goal(&mut self, market: Option<&Market>) {
        use crate::game::personality::{fund_share, plan_days, FirmGoal};
        let coin = market.and_then(|m| m.principal()).map_or(0.0, |c| self.holding(c));
        if let Some(FirmGoal::SaveFor { days }) = self.plan.active() {
            let target = days * self.day_cost().unwrap_or(1.0);
            let pace = target / plan_days(&self.personality).max(1) as f64;
            let surplus = coin - self.reserve_target - self.line_fund - self.plan.fund;
            self.plan.fund += fund_share(surplus, pace);
        }
        self.plan.fund = self.plan.fund.min(coin).max(0.0);
    }

    /// # Review Plan
    ///
    /// Reviews the active goal, picks a new one when it is due, and funds it.
    ///
    /// A goal met five days running finishes, and one still on the plan when
    /// it falls due is abandoned; both are counted in `FirmPlan::stats`. A
    /// goal is due when there is
    /// none, when its days run out, see [`crate::game::personality::plan_days`],
    /// or at a check-in when it is at least half way through and 50% behind
    /// pace on [`Self::goal_progress`], see
    /// [`crate::game::personality::falling_behind`]. A new goal is drawn
    /// from the personality weights leaned by the firm's state, see
    /// [`crate::game::personality::leaned_weights`]; after a finished save,
    /// only add, reduce-cost, buyback or acquire, and the saved fund carries
    /// into that goal. Research is drawn only with a market, a tech left to
    /// aim at, see [`Self::research_targets`], and a profit surplus, and
    /// never while settling or right after a save. Add, price, gather and sales work the line with the
    /// best margin, drop and reduce-cost the worst, see [`Self::goal_line`].
    /// The draw uses `market`'s day rng. Then [`Self::start_goal`] sets it up
    /// and [`Self::fund_goal`] funds it. `factuals` supplies the processes.
    pub fn review_plan(&mut self, factuals: &Factuals, market: Option<&Market>) {
        use crate::game::personality::{
            check_interval, falling_behind, firm_step_weights, leaned_weights, plan_days, step_kind, FirmGoal,
        };
        self.plan.elapsed = self.plan.elapsed.saturating_add(1);
        if self.goal_met() {
            self.plan.held = self.plan.held.saturating_add(1);
        } else {
            self.plan.held = 0;
        }
        if self.plan.held >= 5 {
            let saved = matches!(self.plan.active(), Some(FirmGoal::SaveFor { .. }));
            if let Some(kind) = self.plan.active().map(step_kind) {
                self.plan.stats.finished[kind as usize] += 1;
            }
            self.plan.steps.clear();
            self.plan.held = 0;
            if saved { self.plan.last_kind = Some(255); }
        }
        let span = plan_days(&self.personality);
        // Check pace on the check-in day only.
        self.plan.check_in = self.plan.check_in.saturating_sub(1);
        let behind = self.plan.check_in == 0
            && self.goal_progress().is_some_and(|(have, target)| falling_behind(target, span, self.plan.elapsed, have));
        if self.plan.check_in == 0 {
            self.plan.check_in = check_interval(span, self.plan.elapsed);
        }
        let due = self.plan.steps.is_empty() || self.plan.elapsed >= span || behind;
        if due {
            // A goal still on the plan when it falls due is abandoned.
            if let Some(kind) = self.plan.active().map(step_kind) {
                self.plan.stats.abandoned[kind as usize] += 1;
            }
            let all_ok = self.production_line.iter().all(|l| l.target.unwrap_or(0.0) > 0.0);
            let any_weak = self.starve_days > 0;
            let base = firm_step_weights(&self.personality);
            let mut w = leaned_weights(base, all_ok, any_weak, self.plan.last_kind);
            // Research needs a tech left to aim at and a profit to fund it.
            let can_research = self.profit_surplus() > 0.0
                && market.is_some_and(|market| !self.research_targets(factuals, &market.tech).is_empty());
            if !can_research {
                w[10] = 0.0;
            }
            let after_save = self.plan.last_kind == Some(255);
            if after_save && !self.settling {
                // After a save, only expansion: add, reduce-cost, buyback, acquire.
                for (i, weight) in w.iter_mut().enumerate() {
                    if !matches!(i, 1 | 6 | 7 | 9) { *weight = 0.0; }
                }
                self.plan.last_kind = None;
            } else if after_save {
                self.plan.last_kind = None;
            }
            // A settling firm draws only save, drop, price and reduce-cost.
            if self.settling {
                for (i, weight) in w.iter_mut().enumerate() {
                    if !matches!(i, 0 | 2 | 4 | 6) { *weight = 0.0; }
                }
            }
            let total: f64 = w.iter().sum();
            let best = self.goal_line(factuals, market, true);
            let worst = self.goal_line(factuals, market, false);
            let process = self.production_line.get(best).map(|l| l.process).unwrap_or(0);
            let weak = self.production_line.get(worst).map(|l| l.process).unwrap_or(process);
            let good = factuals.get_process(process).and_then(|p| p.outputs.first()).map(|o| o.good).unwrap_or(0);
            let input = market.and_then(|m| Self::dearest_input(weak, factuals, m)).unwrap_or(good);
            let pick = if total <= 0.0 { 0 } else {
                self.plan.picks = self.plan.picks.saturating_add(1);
                let mut roll = if let Some(market) = market {
                    let mut rng = market.day_rng.lock().unwrap();
                    (rng.next_u64() as f64) / (u64::MAX as f64) * total
                } else {
                    0.0
                };
                let mut chosen = 0;
                for (i, weight) in w.iter().enumerate() {
                    roll -= weight;
                    if roll <= 0.0 { chosen = i; break; }
                }
                chosen
            };
            let step = match pick {
                0 => FirmGoal::SaveFor { days: if self.settling { factuals.config.firm.settle_save_days } else { 15.0 } },
                1 => FirmGoal::AddLine { process },
                2 => FirmGoal::DropLine { process: weak },
                3 => FirmGoal::Gather { good, target: 10.0 },
                4 => FirmGoal::PriceTarget { good, target: market.map(|m| m.price(good)).unwrap_or(1.0) },
                5 => {
                    let base = self.property.get(&good).and_then(|r| r.sold_trend).unwrap_or(1.0);
                    let lift = 0.05 + 0.45 * self.personality.aggression.max(0.0);
                    FirmGoal::SalesTarget { good, per_day: (base * (1.0 + lift)).max(1.0) }
                }
                6 => FirmGoal::ReduceCost { process: weak, input },
                7 => FirmGoal::Buyback,
                8 => FirmGoal::Reissue,
                10 => FirmGoal::Research,
                _ => {
                    let own = crate::game::share::share_id(self.id);
                    let target = market.and_then(|m| {
                        // The lowest share id on offer, so the pick is the same each run.
                        m.deal_asks.keys().map(|(_, g)| *g).filter(|g| {
                            *g > crate::game::good::SHARE_BASE && *g != own && self.holding(*g) < 5.0
                        }).min()
                    });
                    if let Some(good) = target {
                        FirmGoal::Acquire { firm: good.saturating_sub(crate::game::good::SHARE_BASE) }
                    } else {
                        FirmGoal::ReduceCost { process: weak, input }
                    }
                },
            };
            self.plan.last_kind = Some(step_kind(&step));
            self.plan.steps = vec![step];
            self.plan.current = 0;
            if !after_save {
                self.plan.fund = 0.0;
            }
            self.plan.elapsed = 0;
            self.plan.aim = 0.0;
            self.plan.base = 0.0;
            self.plan.held = 0;
            self.plan.check_in = check_interval(span, 0);
            self.start_goal(factuals, market);
        }
        self.fund_goal(market);
    }

    /// # Planning
    ///
    /// Sets each production line's target for tomorrow.
    ///
    /// `factuals` supplies the processes and the `firm` config, and `market`
    /// the prices and demand; no market buys nothing. A dead firm, or one
    /// with no first line or a missing first process, plans nothing. A firm
    /// that cannot fund one run of its first line dies. The research budget
    /// is held or shrunk after the profit is noted, see
    /// [`Self::hold_research_budget`], starving days included. The firm's goal is
    /// reviewed and worked first, see [`Self::review_plan`] and
    /// [`Self::execute_plan`]. The first line steps by its strategy and day
    /// marks. Growth outside a goal is
    /// reserved and general, on any line: the first steps up only on three
    /// marks, see [`Self::step_toward`], and a later line steps up at most
    /// one run a day, only while [`Self::may_grow_at`] passes. A capital-only line steps toward
    /// the capital it holds, held to `firm.rent_offer_share` of what buyers
    /// sought. Any other line is held to its demand, see
    /// [`Self::demand_target`], which counts what the firm's later lines
    /// spend of its output; a later line steps toward that demand, or up
    /// one run while its good is short and pays, and a short good's line
    /// that made or sold nothing does not step down. A losing firm whose good
    /// is not short gives up a run on each such line. A line whose recipe
    /// does not clear its inputs at market prices, for a good that is not
    /// short, gives up a run too, and its good goes in [`Self::below_cost`].
    /// With a market, the
    /// lines are held to what the purse buys, suppliers first, see
    /// [`Self::cap_to_purse`]; a line still new, see [`Self::is_new_line`],
    /// is held to the profit surplus instead. When no line is left at
    /// `firm.min_line_target`, the first open line is set to it. Last, idle
    /// or money-losing later lines are dropped, see [`Self::drop_weak_lines`].
    /// The goal is the focused driver: the line it works on moves toward its
    /// aim from where the day started, after the line steps and before the
    /// purse cap, see [`Self::apply_goal_target`], so those steps do not undo
    /// it.
    pub fn planning(&mut self, factuals: &Factuals, market: Option<&Market>) {
        if self.is_dead() {
            return;
        }
        self.write_auction_intent(factuals, market);
        self.age = self.age.saturating_add(1);
        self.calm_days = if self.chronic_inputs().is_empty() {
            self.calm_days.saturating_add(1)
        } else {
            0
        };
        let Some(process_id) = self.production_line.first().map(|line| line.process) else {
            return;
        };
        let Some(process) = factuals.get_process(process_id) else {
            return;
        };
        // A line planning under one run need only fund that fraction of a run.
        let funded = self.production_line[0].target.map_or(1.0, |target| target.clamp(FIRM_MIN_TARGET, 1.0));
        if !can_fund_one(self, process, market, factuals, funded) {
            self.starve_days = self.starve_days.saturating_add(1);
            self.hold_research_budget();
            if self.starve_days >= STARVE_DAYS {
                self.dead = true;
                self.death = Some(self.death_record(process, market, factuals));
            }
            return;
        }
        self.starve_days = 0;
        self.update_settling(market, factuals);
        // Each line's target as planning begins, so growth it cannot fund is
        // taken back at the end, see [`Self::hold_unfunded_growth`].
        let before: Vec<(usize, f64)> = self
            .production_line
            .iter()
            .map(|line| (line.process, line.target.unwrap_or(line.attempted)))
            .collect();
        if let Some(market) = market {
            self.note_unmet(process, market, factuals.config.firm.growth_window_days);
        }
        for age in self.line_age.values_mut() {
            *age = age.saturating_add(1);
        }
        self.note_base_profit(factuals, market);
        self.hold_research_budget();
        // A batch line between runs earned no marks today, and is held
        // as it is, not stepped down for a day it was meant to idle.
        let resting = self.is_resting(0);
        let marks = self.day_marks();
        let current = match self.production_line[0].target {
            Some(n) => {
                debug_assert!(n.is_finite() && n >= 0.0);
                n
            }
            None => self.production_line[0].attempted,
        };
        debug_assert!(current.is_finite() && current >= 0.0);
        // Review seeds lines and sets mode/aim from marks so Strategy drives.
        let window = factuals.config.firm.growth_window_days as u32;
        if !resting {
            self.review_strategy(window, factuals.config.firm.growth_runway_days, marks, current, process, market, factuals);
        }
        self.review_plan(factuals, market);
        self.execute_plan(factuals, market);
        // Where each line starts the day, for the goal's step at the end.
        let start: Vec<f64> = self.production_line.iter().map(|line| line.target.unwrap_or(line.attempted)).collect();
        // A line of capital alone steps toward its own aim below, so the
        // marks do not step it here too.
        let next = if self.capital_runs(process).is_some() || resting {
            current
        } else if let Some(aim) = self.strategy_aim(process_id) {
            self.step_toward(aim, current, marks, process, market, factuals)
        } else if marks == 3 && self.may_grow(process, current, market, factuals) {
            current + run_step(current, true)
        } else if marks == 0 {
            (current - run_step(current, false)).max(FIRM_MIN_TARGET)
        } else {
            current
        };
        // A short first output that made or sold nothing today holds its
        // size: such a day earns no marks, and buyers still want more than
        // is offered.
        let next = if output_short(process, market) && self.line_stalled(0, process) { next.max(current) } else { next };
        self.production_line[0].target = Some(next);
        let headroom = factuals.config.firm.demand_headroom;
        let profitable = self.made_a_profit();
        // Lines free to run: their process is there.
        let mut open = Vec::new();
        for at in 0..self.production_line.len() {
            let Some(process) = factuals.get_process(self.production_line[at].process) else {
                continue;
            };
            // A run of capital alone costs nothing, so the aim is the capital
            // runs, held to a share of what buyers sought. It steps toward
            // that aim like any other line. Setting it straight to the
            // holdings made a landowner bid for every optional input, such
            // as craftsman labor, on the same day.
            if let Some(mut runs) = self.capital_runs(process) {
                let share = factuals.config.firm.rent_offer_share;
                let row = market
                    .zip(process.outputs.first())
                    .and_then(|(market, output)| market.goods.get(&output.good));
                let sought = row.map_or(0.0, |row| row.sought);
                if share > 0.0 && sought > 0.0 {
                    let made = self.realized_per_run(at, process, market);
                    if made > 1e-9 {
                        runs = runs.min(share * sought / made);
                    }
                }
                // Optional labor staffs the line. The aim cannot outrun what
                // that labor market offered, or a landowner climbs to its
                // full holdings over ~100 days and bids thousands of labor
                // the pops cannot grow.
                if let Some(market) = market {
                    for input in process.inputs.iter().filter(|input| input.is_optional() && input.amount > 0.0) {
                        let offered = market.goods.get(&input.good).map_or(0.0, |row| row.offered);
                        runs = runs.min((offered / input.amount) + 1.0);
                    }
                }
                let current = self.production_line[at].target
                    .unwrap_or(self.production_line[at].attempted)
                    .max(FIRM_MIN_TARGET);
                let falling = row.is_some_and(|row| row.price_trend < -0.005);
                let per_run = self.realized_per_run(at, process, market);
                let unmet = (sought - row.map_or(0.0, |row| row.volume)).max(0.0);
                let thin = unmet + 1e-9 < per_run * 0.5;
                let next = if falling || thin {
                    self.gap_step(current, runs.min(current), FIRM_GAP_STEP).max(FIRM_MIN_TARGET)
                } else {
                    let step = if runs > current { self.ramp_step(at, process, market, factuals) } else { FIRM_GAP_STEP };
                    self.gap_step(current, runs, step).max(FIRM_MIN_TARGET)
                };
                self.production_line[at].target = Some(next);
                open.push(at);
                continue;
            }
            let short = market.is_some_and(|market| {
                process
                    .outputs
                    .first()
                    .and_then(|output| market.goods.get(&output.good))
                    .is_some_and(|row| row.short_days > 0)
            });
            // A profitable firm whose good buyers want more of plans past its
            // sales. Short output sells, so today's runs at market value count.
            // But a falling price or thin unmet means the shortage is gone or
            // already covered. Hold to demand in that case so the line does not
            // keep climbing into buyers that are not there.
            let price_trend = output_price_trend(process, market);
            let per_run = self.realized_per_run(at, process, market);
            // A later line chases what buyers sought of its own good past
            // what was offered or sold, and what the firm's own lines spend
            // of it, not the first line's unmet demand. Its share of that gap
            // is split with the other firms that make the good, and held to
            // what the line sells, see [`Self::chase_gap`].
            let own_want = self.own_want(factuals, at);
            let market_gap = if at > 0 { self.chase_gap(at, process, market, factuals) } else { 0.0 };
            let unmet = if at > 0 { market_gap + own_want } else { self.unmet_trend.unwrap_or(0.0) };
            let thin = unmet + 1e-9 < per_run * 0.5;
            let falling = price_trend < -0.005;
            // A line that made or sold nothing has no sales or output value
            // to show a profit, so a short good whose recipe clears its
            // inputs at market prices also pulls it.
            let stalled = short && self.line_stalled(at, process);
            let pays = profitable || self.output_paid() || (stalled && recipe_pays(process, market, factuals));
            // A margin push holds a line off its demand cap too, since its
            // own sales are what the push grows past.
            let pushed = at == 0 && self.strategy.pushed;
            let pulled = if pushed { !thin && !falling } else { short && pays && !thin && !falling };
            let demand = if pulled {
                None
            } else {
                let made = self.realized_per_run(at, process, market);
                let config = &factuals.config.firm;
                let days = buffer_days(
                    process.outputs.first().and_then(|output| factuals.get_good(output.good)).map_or(1.0, |good| good.decay_rate),
                    config.stock_keep_share,
                    config.growth_window_days,
                );
                self.demand_target(
                    process, made, headroom, config.unsold_stock_days, days, own_want, market_gap,
                    at > 0 && own_want + market_gap > 1e-9,
                )
            };
            let rested = self.is_resting(at);
            // A short good with no pile of it in the firm's hands sells what
            // the line makes, even when the trends are too thin to show it.
            let held = process
                .outputs
                .first()
                .and_then(|output| self.property.get(&output.good))
                .map_or(0.0, |row| row.quantity);
            let sells = self.sells_through(process, factuals) || (short && held <= per_run.max(1.0) + 1e-9);
            // Organic growth on a later line is reserved as on the first: at
            // most one run a day, and only while [`Self::may_grow_at`] passes.
            let now = self.production_line[at].target.unwrap_or(self.production_line[at].attempted);
            let may_grow = at > 0 && self.may_grow_at(at, process, now, market, factuals);
            let ramp = self.ramp_step(at, process, market, factuals);
            let line = &mut self.production_line[at];
            // A firm losing money on a good buyers have enough of gives up a run.
            if !profitable && !short && !pushed && market.is_some() && !rested {
                if let Some(target) = line.target {
                    line.target = Some((target - run_step(target, false)).max(FIRM_MIN_TARGET));
                }
            }
            line.target = match (line.target, demand) {
                // A later line has no strategy of its own, so it steps
                // toward its demand, or up one run while pulled.
                (Some(target), demand) if at > 0 => {
                    // A pulled line steps up only while it sells what it
                    // makes, as the first line does in [`Self::may_grow`].
                    // A short good that made or sold nothing does not step
                    // down toward demand: held stock and a day without sales
                    // are not a glut while buyers want more than is offered.
                    let aim = match demand {
                        Some(demand) if stalled => demand.max(target),
                        Some(demand) => demand,
                        None if pulled && sells => target + run_step(target, true),
                        None => target,
                    };
                    let step = if aim > target { ramp } else { FIRM_GAP_STEP };
                    let next = gap_toward(target, aim, step).max(FIRM_MIN_TARGET);
                    let next = match next > target + 1e-9 {
                        true if may_grow => next.min(target.max(now) + run_step(now, true)),
                        true => target,
                        false => next,
                    };
                    Some(next)
                }
                (Some(target), Some(_)) if stalled => Some(target),
                (Some(target), Some(demand)) => Some(target.min(demand)),
                (None, demand) => demand,
                (target, None) => target,
            };
            // The first line also steps up toward what the lines after it
            // spend of its output, since sales marks alone would not grow it
            // for them.
            if at == 0 && own_want > 1e-9 && per_run > 1e-9 {
                let runs = own_want / per_run;
                if let Some(target) = line.target.filter(|&target| target < runs) {
                    line.target = Some(gap_toward(target, runs, FIRM_GAP_STEP));
                }
            }
            open.push(at);
        }
        self.apply_goal_target(&start, factuals, market);
        self.hold_unfunded_growth(&before, factuals, market);
        self.hold_settling_growth(&before);
        // A line whose good sells below what a run costs, while buyers are
        // not short of it, gives up a run and its firm holds its stock back.
        self.below_cost.clear();
        if let Some(market) = market {
            for &at in &open {
                let Some(process) = factuals.get_process(self.production_line[at].process) else {
                    continue;
                };
                let Some(good) = process.outputs.first().map(|output| output.good) else {
                    continue;
                };
                let short = market.goods.get(&good).is_some_and(|row| row.short_days > 0);
                if short || self.capital_runs(process).is_some() || recipe_pays(process, Some(market), factuals) {
                    continue;
                }
                self.below_cost.insert(good);
                if let Some(target) = self.production_line[at].target {
                    self.production_line[at].target = Some((target - run_step(target, false)).max(FIRM_MIN_TARGET));
                }
            }
        }
        self.margin_cut(&open, factuals);
        if let Some(market) = market {
            // Suppliers are held first, so a later line's own supply is
            // what the purse left them.
            let order = self.line_order(factuals);
            open.sort_by_key(|at| order.iter().position(|line| line == at));
            self.cap_to_purse(factuals, market, &open);
        }
        // A firm whose first good is short keeps its starting size, since a
        // line planned smaller than that gets no marks and cannot grow into
        // the demand it is missing.
        let first_short = open.first().is_some_and(|&at| {
            market.is_some_and(|market| {
                factuals
                    .get_process(self.production_line[at].process)
                    .and_then(|process| process.outputs.first())
                    .and_then(|output| market.goods.get(&output.good))
                    .is_some_and(|row| row.short_days > 0)
            })
        });
        let floor = if first_short {
            factuals.config.firm.min_line_target.max(factuals.config.firm.found_target)
        } else {
            factuals.config.firm.min_line_target
        };
        let working = open.iter().any(|&at| {
            self.production_line[at]
                .target
                .is_none_or(|target| target + 1e-9 >= floor)
        });
        if let (false, Some(&first)) = (working, open.iter().min()) {
            self.production_line[first].target = Some(floor);
        }
        self.drop_weak_lines(factuals, market);
        self.plan_batches(factuals, market);
    }

    /// # Margin Cut
    ///
    /// Steps down each line whose good has sold under its break-even, at
    /// the firm's own realized prices, for `deal.margin_window_days` days in
    /// a row.
    ///
    /// `open` are the lines free to run. The count is
    /// [`crate::game::deal::DealBook::under_cost_days`], which the market's
    /// deal settling writes. A line at the window gives up one run step, see
    /// [`run_step`], at least `FIRM_MIN_TARGET`, and its count starts over, so
    /// a loss that lasts cuts once a window. A line of capital alone, a line
    /// the below-cost check already stepped down today, and the line an add
    /// or sales goal grows, see [`Self::goal_line_at`], are left for this day.
    /// A drop goal only takes its line lower, so this does not fight it.
    /// `factuals` supplies the processes and the window.
    fn margin_cut(&mut self, open: &[usize], factuals: &Factuals) {
        use crate::game::personality::FirmGoal;
        let window = factuals.config.deal.margin_window_days;
        let growing = match self.plan.active() {
            Some(FirmGoal::AddLine { .. } | FirmGoal::SalesTarget { .. }) => self.goal_line_at(factuals),
            _ => None,
        };
        for &at in open {
            if growing == Some(at) {
                continue;
            }
            let Some(process) = factuals.get_process(self.production_line[at].process) else {
                continue;
            };
            let Some(good) = process.outputs.first().map(|output| output.good) else {
                continue;
            };
            if self.capital_runs(process).is_some() || self.below_cost.contains(&good) {
                continue;
            }
            if self.deal.under_cost_days.get(&good).is_none_or(|&days| days < window) {
                continue;
            }
            self.deal.under_cost_days.insert(good, 0);
            if let Some(target) = self.production_line[at].target {
                self.production_line[at].target = Some((target - run_step(target, false)).max(FIRM_MIN_TARGET));
            }
        }
    }

    /// # Death Record
    ///
    /// Writes down the state a dying firm was in.
    ///
    /// `process` is the first line's process. The purse and the cost of one
    /// run, [`purchase_cost`], are at `market` prices and 0 without a market.
    /// The budget terms are the day's, and `later_bought` sums what
    /// [`Self::line_books`] holds as bought for the lines after the first.
    /// Returns the record.
    fn death_record(&self, process: &Process, market: Option<&Market>, factuals: &Factuals) -> DeathRecord {
        let (purse, need) = market.map_or((0.0, 0.0), |market| {
            (firm_purse(self, market, factuals), purchase_cost(self, process, market, factuals, 1.0))
        });
        let later_bought = self
            .production_line
            .iter()
            .skip(1)
            .filter_map(|line| self.line_books.get(&line.process))
            .map(|book| book.bought)
            .sum();
        DeathRecord {
            lines: self.production_line.len(),
            lines_added: self.lines_added,
            purse,
            need,
            sold_value: self.budget.sold_value,
            input_cost: self.budget.input_cost,
            wage: self.budget.wage,
            dividend: self.budget.dividend,
            later_bought,
        }
    }

    /// # Last Supplier
    ///
    /// Whether this firm is the last supplier of `process`'s first output.
    ///
    /// True when `market` lists no other live firm that makes the good,
    /// [`crate::game::market::MarketGood::makers`] at most 1, or when the
    /// good's firm production on `market` came from this firm alone. No
    /// market or no output is not the last supplier. Returns that.
    pub fn last_supplier(&self, process: &Process, market: Option<&Market>) -> bool {
        let Some((row, good)) = market
            .zip(process.outputs.first())
            .and_then(|(market, output)| market.goods.get(&output.good).map(|row| (row, output.good)))
        else {
            return false;
        };
        let own = self.property.get(&good).map_or(0.0, |row| row.produced.max(row.made));
        row.makers <= 1 || row.firm_production <= own + 1e-9
    }

    /// # May Hold
    ///
    /// Whether a later line running `process` that reached its drop count
    /// is held at the least target instead of dropped.
    ///
    /// It is held when `firm.last_supplier_hold_days` is above 0, the firm
    /// is the last supplier of the good, see [`Self::last_supplier`], it has
    /// been held fewer days than that, and the coin it lost while held plus
    /// `lost` today stays within `firm.last_supplier_burn_share` of the
    /// firm's purse at `market` prices. `factuals` supplies the keys.
    /// Returns that.
    fn may_hold(&self, process: &Process, market: Option<&Market>, factuals: &Factuals, lost: f64) -> bool {
        let config = &factuals.config.firm;
        if config.last_supplier_hold_days == 0 || !self.last_supplier(process, market) {
            return false;
        }
        let Some(market) = market else {
            return false;
        };
        let held = self.held_lines.get(&process.id).copied().unwrap_or_default();
        let purse = firm_purse(self, market, factuals);
        held.days < config.last_supplier_hold_days
            && held.burned + lost <= config.last_supplier_burn_share * purse + 1e-9
    }

    /// # Drop Weak Lines
    ///
    /// Removes the lines after the first that stayed idle or lost money too
    /// long.
    ///
    /// `factuals` supplies the processes and `firm.line_drop_days`, and
    /// `market` prices a run, see [`can_fund_one`]. A line after the first
    /// is idle on a day it cannot fund one run, or its target is at most
    /// [`FIRM_MIN_TARGET`] and it earned nothing (see below). It does not pay for itself on a day its
    /// revenue is below its cost. Revenue is the units of its outputs the
    /// firm sold today at `market` prices (shared evenly by the lines that
    /// put out the same good), plus the value of its output that a later
    /// line spent the same day, [`LineBook::internal`]. Goods made and not
    /// sold or used do not count. Cost is the inputs it bought, an equal
    /// share of the day's owner wage ([`FirmBudget::wage`]) over the firm's
    /// lines, and `firm.unrelated_line_cost` when the line ties to none of
    /// the firm's other lines, see [`crate::playstate::line_relation`]. A
    /// line with no book for the day bought nothing and used nothing. Each count, in
    /// [`Self::line_idle_days`] and [`Self::line_loss_days`], rises by one
    /// on a day that condition holds and is cleared on any other. A line
    /// whose idle count, or else whose loss count, reaches
    /// `firm.line_drop_days` is removed with its counts, and
    /// [`Self::yields`] is moved down to the new line indexes, and the batch
    /// orders and tallies, see [`Self::plan_batches`], start over. A day a
    /// line idles between batch runs, see [`Self::is_resting`], leaves its
    /// counts as they were. The reason
    /// is added to [`Self::lines_dropped_idle`] or
    /// [`Self::lines_dropped_loss`]. A missing process is idle. 0 days never
    /// drops a line. A line that reached its count while it could still
    /// fund a run, and that [`Self::may_hold`] keeps as the last supplier
    /// of its good, is set to the least target and kept in
    /// [`Self::held_lines`] instead. A held line has a day added to its
    /// hold, and that day's loss added to its burn, on a resting day too,
    /// and is dropped once [`Self::may_hold`] no longer keeps it. The first
    /// line is left to the firm's own death check.
    fn drop_weak_lines(&mut self, factuals: &Factuals, market: Option<&Market>) {
        let limit = factuals.config.firm.line_drop_days;
        if limit == 0 {
            return;
        }
        let lines = self.production_line.len().max(1) as f64;
        let wage_share = self.budget.wage / lines;
        let mut at = 1;
        while at < self.production_line.len() {
            let process_id = self.production_line[at].process;
            let target = self.production_line[at].target;
            let completed = self.production_line[at].completed;
            if let Some(held) = self.held_lines.get_mut(&process_id) {
                held.quiet_days = if completed > 1e-9 { 0 } else { held.quiet_days + 1 };
            }
            // A day a batch line idles between runs is no idle or losing day:
            // its counts stay as they were. A held line's hold days and burn
            // still count on such a day.
            let resting = self.is_resting(at);
            if resting && !self.held_lines.contains_key(&process_id) {
                at += 1;
                continue;
            }
            let process = factuals.get_process(process_id);
            let at_least = target.is_some_and(|target| target <= FIRM_MIN_TARGET + 1e-9);
            let (revenue, cost) = self.line_take(at, wage_share, factuals, market);
            let loses = revenue + 1e-9 < cost;
            // A line held at the least target is idle only when it earned
            // nothing; one that sells, or feeds a later line, is doing its
            // work at that size.
            let unfunded = process.is_none_or(|process| {
                // A plan under one run need only fund that part of a run.
                let funded = target.map_or(1.0, |target| target.clamp(FIRM_MIN_TARGET, 1.0));
                !can_fund_one(self, process, market, factuals, funded)
            });
            let idle = (at_least && revenue <= 1e-9) || unfunded;
            let (idle_days, loss_days) = if resting {
                (
                    self.line_idle_days.get(&process_id).copied().unwrap_or(0),
                    self.line_loss_days.get(&process_id).copied().unwrap_or(0),
                )
            } else {
                (
                    bump(&mut self.line_idle_days, process_id, idle),
                    bump(&mut self.line_loss_days, process_id, loses),
                )
            };
            let reason = if idle_days >= limit {
                Some(true)
            } else if loss_days >= limit {
                Some(false)
            } else {
                None
            };
            // A held line stays at its drop count on a resting day, so its
            // hold goes on being counted.
            let reason = if resting && reason.is_none() {
                Some(loss_days >= idle_days)
            } else {
                reason
            };
            let Some(idle_reason) = reason else {
                self.held_lines.remove(&process_id);
                at += 1;
                continue;
            };
            // The last supplier of a good steps down to the least target and
            // holds, while the firm can fund it, for a limited time and coin.
            // A held line the firm can no longer fund is dropped on any day.
            let lost = (cost - revenue).max(0.0);
            if !unfunded && process.is_some_and(|process| self.may_hold(process, market, factuals, lost)) {
                let held = self.held_lines.entry(process_id).or_default();
                held.days += 1;
                held.burned += lost;
                if !resting {
                    self.production_line[at].target = Some(FIRM_MIN_TARGET);
                }
                at += 1;
                continue;
            }
            self.held_lines.remove(&process_id);
            self.remove_line(at, idle_reason, idle_days, loss_days);
        }
    }

    /// # Run Target
    ///
    /// The iterations line `at` is ordered to run today.
    ///
    /// A line that batches has its day's order in [`Self::batch_runs`],
    /// which is 0 on a day it idles. Any other line has its
    /// [`ProductionLine::target`]. Shopping, reserving and
    /// [`Self::produce`] read this, so they agree on the day. Returns that
    /// order, or `None` for a line with no target and no batch.
    pub fn run_target(&self, at: usize) -> Option<f64> {
        self.batch_runs.get(&at).copied().or(self.production_line[at].target)
    }

    /// # Is Resting
    ///
    /// Whether line `at` idles today because its batch cycle is between
    /// runs. Returns that, true only for an order of 0 in
    /// [`Self::batch_runs`].
    pub fn is_resting(&self, at: usize) -> bool {
        self.batch_runs.get(&at).is_some_and(|runs| *runs <= 0.0)
    }

    /// # Plan Batches
    ///
    /// Turns each line's plan under one run a day into tomorrow's order.
    ///
    /// Inputs are bought in whole units, so a plan of a fraction of a run is
    /// run in batches. `factuals` supplies the processes and the `firm.*`
    /// keys. For each open line whose target is above 0 and under 1, and that
    /// is not a line of capital alone, with `firm.batch_days` above 0, and
    /// that needs no required input that rots in a day, see
    /// [`needs_daily_input`]:
    ///
    /// 1. The target adds to the line's tally in [`Self::batch_tally`],
    ///    which holds at most 2.
    /// 2. The span is [`buffer_days`] of the first output's rot at
    ///    `firm.stock_keep_share`, at most `firm.batch_days` and at least
    ///    1 day. The batch is the tally that covers `target * span`
    ///    days of runs, at most 1 run, so a good that keeps runs one whole
    ///    run once the tally reaches it, and a good that rots runs a part of
    ///    a run every `span` days.
    /// 3. The line runs when the tally reaches the batch and the firm's
    ///    stock of the first output is no more than `span` days of
    ///    [`FirmPRow::sold_avg`]. A firm with no sales record has no cover to
    ///    judge and runs when the tally reaches the batch. A first output
    ///    that is short on `market`, [`crate::game::market::MarketGood::short_days`] above 0,
    ///    skips the cover test, so the line keeps running and bidding for
    ///    its inputs while buyers want more than is offered. Its order is
    ///    the whole runs in the tally from 1 up, otherwise the tally, and
    ///    that comes off the tally.
    /// 4. Otherwise the order is 0 and the line idles today.
    ///
    /// A line at 1 or more, with no target, or with batching off has no
    /// order, and its tally is cleared.
    ///
    /// A line that needs an input that rots in a day, such as labor, cannot
    /// be stocked for a batch, so a daily line, one with a target above 0 and
    /// under 1 that is not a line of capital alone, runs its fractional
    /// target every day on what it can get. Two rules keep that steady:
    ///
    /// 1. The same stock cover test as step 3 holds it. When the firm's stock
    ///    of the first output is over `span` days of its sales, and the output
    ///    is not short, the day's order is 0 and the line idles, with nothing
    ///    carried.
    /// 2. Otherwise the part of today's order it did not finish, the
    ///    iterations `attempted` less `completed`, rolls into its backlog in
    ///    [`Self::catch_up`], which keeps up to `firm.backlog_days` days of its
    ///    target. Tomorrow's order is the target plus up to
    ///    `firm.catch_up_days` days of the target out of the backlog. A run
    ///    missed on a day the input could not be bought is made up when it
    ///    can, as a batch tally carries a rate. A backlog at its cap marks the
    ///    line chronically short, see [`Self::chronic`].
    ///
    /// A daily line with nothing carried and cover has no entry in
    /// [`Self::batch_runs`] and runs its target.
    /// Writes [`Self::batch_runs`].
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
                crate::game::actor::Actor::Firm(self.id), good, price, daily, horizon, held, coin, can_pay, last_bid, last_ask, tick, selling == Some(good),
            ) {
                if let Some(b) = intent.bid { self.auction_notes.entry(good).or_default().bid = b; }
                if let Some(a) = intent.reasonable_ask { self.auction_notes.entry(good).or_default().ask = a; }
                self.auction_intent.push(intent);
            }
        }
    }

    pub fn plan_batches(&mut self, factuals: &Factuals, market: Option<&Market>) {
        let config = &factuals.config.firm;
        self.batch_runs.clear();
        for at in 0..self.production_line.len() {
            let rate = self.production_line[at].target.unwrap_or(0.0);
            let process = factuals.get_process(self.production_line[at].process);
            let fractional = rate > 1e-9 && rate < 1.0 - 1e-9;
            let stockless = process.is_some_and(|process| self.capital_runs(process).is_none());
            let daily = stockless && fractional && process.is_some_and(|process| needs_daily_input(process, factuals));
            if let (true, Some(process)) = (daily, process) {
                self.batch_tally.remove(&at);
                self.plan_daily(at, rate, process, factuals, market);
                continue;
            }
            self.catch_up.remove(&at);
            self.catch_up_order.remove(&at);
            self.chronic.remove(&at);
            let batching = stockless && config.batch_days > 0.0 && fractional;
            let Some(process) = process.filter(|_| batching) else {
                self.batch_tally.remove(&at);
                continue;
            };
            let (span, cover_ok) = self.output_cover(process, factuals, market);
            let tally = (self.batch_tally.get(&at).copied().unwrap_or(0.0) + rate).min(2.0);
            let batch = (rate * span).min(1.0);
            let runs = if tally + 1e-9 >= batch && cover_ok {
                if tally >= 1.0 { tally.floor() } else { tally }
            } else {
                0.0
            };
            self.batch_tally.insert(at, tally - runs);
            self.batch_runs.insert(at, runs);
        }
    }

    /// # Output Cover
    ///
    /// Whether the firm's stock of `process`'s first output leaves room to
    /// run it, and the span of days that stock is judged over.
    ///
    /// The span is [`buffer_days`] of the output's rot at
    /// `firm.stock_keep_share`, at most `firm.batch_days` and at least 1.
    /// The stock covers when it is no more than `span` days of
    /// [`FirmPRow::sold_avg`]; a firm with no sales record has no cover to
    /// judge. An output that is short on `market` always has room. Returns the
    /// span and whether there is room.
    fn output_cover(&self, process: &Process, factuals: &Factuals, market: Option<&Market>) -> (f64, bool) {
        let config = &factuals.config.firm;
        let output = process.outputs.first().map(|output| output.good);
        let rot = output.and_then(|good| factuals.get_good(good)).map_or(0.0, |good| good.decay_rate);
        let span = buffer_days(rot, config.stock_keep_share, config.batch_days).max(1.0);
        let row = output.and_then(|good| self.property.get(&good));
        let stock = row.map_or(0.0, |row| row.quantity);
        let short = output
            .and_then(|good| market.and_then(|market| market.goods.get(&good)))
            .is_some_and(|row| row.short_days > 0);
        let room = short
            || match row.and_then(|row| row.sold_avg) {
                Some(sold) => stock <= sold * span + 1e-9,
                None => true,
            };
        (span, room)
    }

    /// # Plan Daily
    ///
    /// Writes tomorrow's order for line `at`, a daily line planned at `rate`
    /// runs a day, see [`Self::plan_batches`].
    ///
    /// With no room by [`Self::output_cover`] the order is 0 and the backlog
    /// and any chronic flag are dropped, since the firm holds enough of the
    /// output. Otherwise the backlog, [`Self::catch_up`], takes off the runs
    /// it added to today's order, [`Self::catch_up_order`], and adds the
    /// line's `attempted` less its `completed` today, held to
    /// `firm.backlog_days` times `rate`. Tomorrow's catch-up is the backlog
    /// held to `firm.catch_up_days` times `rate`, and an order of `rate` plus
    /// the catch-up goes in [`Self::batch_runs`]. With no backlog the line has
    /// no order and runs its target.
    ///
    /// A backlog at its cap marks the line chronically short, see
    /// [`Self::chronic`]: its required inputs with a shortfall of a tenth or
    /// more, see [`Self::input_shortfall`], or all its required inputs when
    /// none has. The mark clears when the backlog falls under half the cap.
    fn plan_daily(&mut self, at: usize, rate: f64, process: &Process, factuals: &Factuals, market: Option<&Market>) {
        let (_, room) = self.output_cover(process, factuals, market);
        if !room {
            self.catch_up.remove(&at);
            self.catch_up_order.remove(&at);
            self.chronic.remove(&at);
            self.batch_runs.insert(at, 0.0);
            return;
        }
        let config = &factuals.config.firm;
        let line = &self.production_line[at];
        let missed = (line.attempted - line.completed).max(0.0);
        let cap = config.backlog_days.max(0.0) * rate.max(0.0);
        let owed = self.catch_up.get(&at).copied().unwrap_or(0.0);
        let served = self.catch_up_order.get(&at).copied().unwrap_or(0.0);
        let backlog = ((owed - served).max(0.0) + missed).min(cap);
        let carry = backlog.min(config.catch_up_days.max(0.0) * rate.max(0.0));
        if backlog > 1e-9 {
            self.catch_up.insert(at, backlog);
        } else {
            self.catch_up.remove(&at);
        }
        if carry > 1e-9 {
            self.catch_up_order.insert(at, carry);
            self.batch_runs.insert(at, rate + carry);
        } else {
            self.catch_up_order.remove(&at);
        }
        if cap > 1e-9 && backlog + 1e-9 >= cap {
            let required: Vec<usize> = process
                .inputs
                .iter()
                .filter(|input| !input.is_optional() && input.good != TIME)
                .map(|input| input.good)
                .collect();
            let short: Vec<usize> = required.iter().copied().filter(|&good| self.input_shortfall(good) >= 0.1).collect();
            self.chronic.insert(at, if short.is_empty() { required } else { short });
        } else if cap <= 1e-9 || backlog < cap / 2.0 {
            self.chronic.remove(&at);
        }
    }

    /// # Chase Gap
    ///
    /// Units a day of unmet market demand line `at`, running `process`,
    /// plans to supply.
    ///
    /// The gap is the good's demand gap on `market`, see
    /// [`Market::demand_gap`]. The line takes `firm.line_chase_share` of it,
    /// split evenly with the other live firms that make the good,
    /// [`crate::game::market::MarketGood::makers`] less this one. That is
    /// held to `firm.line_chase_sales` times what the line sells a day, the
    /// good's [`FirmPRow::sold_avg`], or one run's output when that is
    /// more, so a line grows toward the gap only as it sells. A line whose
    /// gap ratio, see [`Self::gap_ratio`], is over `firm.line_ramp_gap_ratio`
    /// may chase `firm.line_ramp_gap_share` of its part of the gap whatever
    /// it sells, so a big gap is filled faster. `factuals` supplies the keys.
    /// No market or no output chases nothing. Returns that.
    fn chase_gap(&self, at: usize, process: &Process, market: Option<&Market>, factuals: &Factuals) -> f64 {
        let config = &factuals.config.firm;
        let Some(split) = self.gap_split(process, market, factuals) else {
            return 0.0;
        };
        let split = config.line_chase_share * split;
        let Some(good) = process.outputs.first().map(|output| output.good) else {
            return 0.0;
        };
        let sold = self.property.get(&good).and_then(|row| row.sold_avg).unwrap_or(0.0);
        let per_run = self.realized_per_run(at, process, market);
        let mut cap = config.line_chase_sales * sold.max(per_run);
        if self.gap_ratio(at, process, market, factuals) > config.line_ramp_gap_ratio {
            cap = cap.max(config.line_ramp_gap_share.clamp(0.0, 1.0) * split);
        }
        split.min(cap)
    }

    /// # Gap Split
    ///
    /// This firm's part of the demand gap for `process`'s first output: the
    /// good's demand gap on `market`, see [`Market::demand_gap`], split evenly
    /// with the other live firms that make it. Returns that, or `None` with no
    /// market or no output.
    fn gap_split(&self, process: &Process, market: Option<&Market>, factuals: &Factuals) -> Option<f64> {
        let market = market?;
        let good = process.outputs.first()?.good;
        let gap = market.demand_gap(good, factuals.config.firm.select_want_weight);
        let others = market.goods.get(&good).map_or(0, |row| row.makers.saturating_sub(1)) as f64;
        Some(gap / (1.0 + others))
    }

    /// # Gap Ratio
    ///
    /// How big line `at`'s part of its good's gap is next to what it makes:
    /// [`Self::gap_split`] over the line's target runs, at least
    /// [`FIRM_MIN_TARGET`], times its output a run, see
    /// [`Self::realized_per_run`]. Returns that, or 0 with no gap.
    pub fn gap_ratio(&self, at: usize, process: &Process, market: Option<&Market>, factuals: &Factuals) -> f64 {
        let Some(split) = self.gap_split(process, market, factuals) else {
            return 0.0;
        };
        let Some(line) = self.production_line.get(at) else {
            return 0.0;
        };
        let runs = line.target.unwrap_or(line.attempted).max(FIRM_MIN_TARGET);
        let output = runs * self.realized_per_run(at, process, market);
        if output > 1e-9 { split / output } else if split > 1e-9 { f64::INFINITY } else { 0.0 }
    }

    /// # Ramp Step
    ///
    /// The fraction of the gap to its aim line `at` closes when it steps up:
    /// `firm.gap_step_fast` when its gap ratio, see [`Self::gap_ratio`], is
    /// over `firm.line_ramp_gap_ratio`, or [`FIRM_GAP_STEP`] otherwise, never
    /// less than that. Returns that fraction.
    fn ramp_step(&self, at: usize, process: &Process, market: Option<&Market>, factuals: &Factuals) -> f64 {
        let config = &factuals.config.firm;
        if self.gap_ratio(at, process, market, factuals) > config.line_ramp_gap_ratio {
            config.gap_step_fast.max(FIRM_GAP_STEP)
        } else {
            FIRM_GAP_STEP
        }
    }

    /// # Sells Through
    ///
    /// Whether this firm sells what `process`'s first output makes.
    ///
    /// True when that good's [`FirmPRow::sold_trend`] is at least
    /// `firm.growth_sell_share` of its [`FirmPRow::made_trend`], and when
    /// either trend is missing or nothing was made. `factuals` supplies the
    /// key. Returns that.
    fn sells_through(&self, process: &Process, factuals: &Factuals) -> bool {
        let Some(output) = process.outputs.first() else {
            return true;
        };
        match self.property.get(&output.good).map(|row| (row.sold_trend, row.made_trend)) {
            Some((Some(sold), Some(made))) if made > 1e-9 => {
                sold + 1e-9 >= factuals.config.firm.growth_sell_share * made
            }
            _ => true,
        }
    }

    /// # Note Unmet
    ///
    /// Moves [`Self::unmet_trend`] toward today's unmet demand.
    ///
    /// Unmet demand is the units of `process`'s first output that buyers
    /// sought on `market` past what was offered, at least 0. It moves the
    /// trend one part in `window`. The first day sets it. A process with no
    /// output, or a good the market has no row for, counts as 0.
    fn note_unmet(&mut self, process: &Process, market: &Market, window: f64) {
        let unmet = process
            .outputs
            .first()
            .and_then(|output| market.goods.get(&output.good))
            .map_or(0.0, |row| (row.sought - row.offered).max(0.0));
        self.unmet_trend = Some(trend_step(self.unmet_trend, unmet, window));
    }

    /// # May Grow
    ///
    /// Whether the first line, at `current` runs of `process`, may add one.
    ///
    /// Three checks, each passed when it has nothing to read:
    ///
    /// - **Steady sales.** The first output's [`FirmPRow::sold_trend`] is at
    ///   least `firm.growth_sell_share` of its [`FirmPRow::made_trend`], so
    ///   the firm has been selling what it makes over the growth window. A
    ///   line growing by the margin push, see [`Self::margin_push`], skips it.
    /// - **Lasting shortage.** When that good is short on `market`,
    ///   [`Self::unmet_trend`] is at least one run's output as its runs
    ///   have been making it, see [`Self::realized_per_run`], so a one-day spike in demand doesn't
    ///   add a run. A good that is not short is held to its sales by
    ///   [`Self::demand_target`] instead.
    /// - **Cash runway.** With `market` and a positive
    ///   `firm.growth_runway_days`, the firm's purse covers that many days
    ///   of [`Self::running_cost`] at `current + 1` runs.
    ///
    /// `factuals` supplies the `firm.*` keys. Returns whether all pass.
    fn may_grow(&self, process: &Process, current: f64, market: Option<&Market>, factuals: &Factuals) -> bool {
        self.may_grow_at(0, process, current, market, factuals)
    }

    /// # May Grow At
    ///
    /// Whether line `at`, at `current` runs of `process`, may add a run.
    ///
    /// The checks of [`Self::may_grow`], read for line `at`: its own
    /// realized runs, see [`Self::realized_per_run`], and for a line after
    /// the first, a lasting shortage of its `unmet` demand as what it chases
    /// of the market gap, see [`Self::chase_gap`], plus what the firm's own
    /// lines spend of its output, see [`Self::own_want`]. The margin push
    /// skips the sales check on the first line only. Returns whether all
    /// pass.
    fn may_grow_at(&self, at: usize, process: &Process, current: f64, market: Option<&Market>, factuals: &Factuals) -> bool {
        let config = &factuals.config.firm;
        let Some(output) = process.outputs.first() else {
            return true;
        };
        // A margin push does not wait on the firm's own sales.
        if let Some(row) = self.property.get(&output.good).filter(|_| at > 0 || !self.strategy.pushed) {
            if let (Some(sold), Some(made)) = (row.sold_trend, row.made_trend) {
                if made > 1e-9 && sold + 1e-9 < config.growth_sell_share * made {
                    return false;
                }
            }
        }
        let Some(market) = market else {
            return true;
        };
        let short = market.goods.get(&output.good).is_some_and(|row| row.short_days > 0);
        if short {
            let unmet = if at == 0 {
                self.unmet_trend
            } else {
                Some(self.chase_gap(at, process, Some(market), factuals) + self.own_want(factuals, at))
            };
            if let Some(unmet) = unmet {
                if unmet + 1e-9 < self.realized_per_run(at, process, Some(market)) {
                    return false;
                }
            }
        }
        let days = if self.strategy.cash_target_days > 0.0 {
            self.strategy.cash_target_days
        } else {
            config.growth_runway_days
        };
        if days <= 0.0 {
            return true;
        }
        firm_purse(self, market, factuals) + 1e-9 >= days * self.running_cost(process, current + 1.0, market, factuals)
    }

    /// # Running Cost
    ///
    /// One day of `runs` runs of `process` at `market` prices, before what
    /// the firm holds.
    ///
    /// Each required input that is not capital costs `runs` times its
    /// amount. A factor costs its amount once `runs` is positive. Capital
    /// costs its wear: `runs` times its amount times its wear a run,
    /// [`crate::game::deal::wear_rate`] of its good's working decay, its
    /// use wear, at least `deal.min_wear`, as deal settling and selection
    /// charge it, so capital that doesn't rot still wears. Time
    /// and optional inputs are left out, and a missing or non-positive
    /// price adds nothing. The owner wage, [`FirmBudget::wage`], is added.
    /// `factuals` supplies the goods. Returns that cost.
    fn running_cost(&self, process: &Process, runs: f64, market: &Market, factuals: &Factuals) -> f64 {
        let mut cost = self.budget.wage.max(0.0);
        for input in &process.inputs {
            if input.is_optional() || input.good == TIME {
                continue;
            }
            let price = market.price(input.good);
            if !(price.is_finite() && price > 0.0) {
                continue;
            }
            let units = match input.input_type {
                InputType::Factor => {
                    if runs > 0.0 { input.amount } else { 0.0 }
                }
                InputType::Capital => {
                    let decay = factuals.get_good(input.good).map_or(0.0, |spec| spec.working_decay());
                    runs * input.amount * crate::game::deal::wear_rate(decay, factuals.config.deal.min_wear)
                }
                _ => runs * input.amount,
            };
            cost += units * price;
        }
        cost
    }

    /// # Expansion Funded
    ///
    /// Whether this firm may grow its line of `process` from `from` to `to`
    /// runs.
    ///
    /// Growth is funded expansion only. Every input the runs spend or keep
    /// must be had, see [`inputs_obtainable`], and the firm's coin above its
    /// [`Self::reserve_target`] must cover `firm.expand_fund_days` days of
    /// the coin the added runs spend, the inputs they use up at market
    /// prices, plus the capital the `to` runs need that it does not hold.
    /// So the reserve is funded before any line grows, whatever moved it: a
    /// ramp, organic growth or a goal. No growth always passes, and so does
    /// growth with no market. `factuals` supplies the keys. Returns that.
    pub fn expansion_funded(&self, process: &Process, from: f64, to: f64, market: Option<&Market>, factuals: &Factuals) -> bool {
        if to <= from + 1e-9 {
            return true;
        }
        let Some(market) = market else {
            return true;
        };
        if !inputs_obtainable(process, to, Some(self), market, None, factuals) {
            return false;
        }
        let days = factuals.config.firm.expand_fund_days;
        if days <= 0.0 {
            return true;
        }
        // The coin the added runs spend a day: what they use up, and a
        // factor on a line's first run. Wear on held capital is a cost but
        // no coin out today; the capital they still lack is bought below.
        let added: f64 = process
            .inputs
            .iter()
            .filter(|input| !input.is_optional() && input.good != TIME)
            .map(|input| {
                let units = match input.input_type {
                    InputType::Destroyed | InputType::Consumed => (to - from) * input.amount,
                    InputType::Factor if from <= 0.0 => input.amount,
                    _ => 0.0,
                };
                units * market.price(input.good).max(0.0)
            })
            .sum();
        let capital: f64 = process
            .inputs
            .iter()
            .filter(|input| !input.is_optional() && input.good != TIME && matches!(input.input_type, InputType::Capital))
            .map(|input| {
                let held = input.units_by(|good| self.holding(good));
                (to * input.amount - held).max(0.0) * market.price(input.good).max(0.0)
            })
            .sum();
        let spare = firm_purse(self, market, factuals) - self.reserve_target;
        spare + 1e-9 >= days * added + capital
    }

    /// # Hold Unfunded Growth
    ///
    /// Takes back today's growth of any line that is not funded, see
    /// [`Self::expansion_funded`].
    ///
    /// `before` holds each line's process and its target when planning
    /// began. A line now above that keeps its growth when it is funded, else
    /// one run step of it when that much is, else none. A line not in
    /// `before` is left as it is. `factuals` supplies the processes.
    fn hold_unfunded_growth(&mut self, before: &[(usize, f64)], factuals: &Factuals, market: Option<&Market>) {
        for at in 0..self.production_line.len() {
            let process_id = self.production_line[at].process;
            let Some(&(_, from)) = before.iter().find(|(process, _)| *process == process_id) else {
                continue;
            };
            let to = self.production_line[at].target.unwrap_or(self.production_line[at].attempted);
            if to <= from + 1e-9 {
                continue;
            }
            let Some(process) = factuals.get_process(process_id) else {
                continue;
            };
            if self.expansion_funded(process, from, to, market, factuals) {
                continue;
            }
            let step = from + run_step(from, true);
            let held = if step < to - 1e-9 && self.expansion_funded(process, from, step, market, factuals) { step } else { from };
            self.production_line[at].target = Some(held);
        }
    }

    /// # Realized Per Run
    ///
    /// Units of its first output one run of line `at`, running `process`,
    /// is planned to make.
    ///
    /// The line's entry in [`Self::yields`], what its runs have made, when
    /// it has one. Otherwise [`Self::planned_per_run`], what a run with
    /// the line's listed optional inputs makes. Returns that.
    fn realized_per_run(&self, at: usize, process: &Process, market: Option<&Market>) -> f64 {
        match self.yields.get(&at) {
            Some(&made) => made,
            None => self.planned_per_run(at, process, market),
        }
    }

    /// # Planned Per Run
    ///
    /// Units of its first output one run of line `at`, running `process`,
    /// makes with the optional inputs the line lists.
    ///
    /// Each optional slot of `process` the line lists that keeps its value at
    /// `market` prices, see [`optional_keeps_value_by`], adds its
    /// [`InputEffect::Output`] share to the recipe's amount, as a run that
    /// gets them all would. The share is scaled by the efficiency of the
    /// slot's lead member among the members the firm holds, as a run
    /// scales it, see [`crate::game::process::ProcessInput::lead_by`]. A
    /// listed bucket draws every member held, listed or not. With none
    /// held it is the slot's current good. A fixed output takes no share.
    /// The firm may not buy them all, so it can make less than this, but
    /// not more. Returns that, or 1 for a process with no output.
    fn planned_per_run(&self, at: usize, process: &Process, market: Option<&Market>) -> f64 {
        let Some(output) = process.outputs.first() else {
            return 1.0;
        };
        if output.fixed {
            return output.amount;
        }
        let mut mult = 1.0;
        let listed = &self.production_line[at].inputs;
        for input in process.listed_optionals(listed) {
            // The lead member among the members the firm holds, as the run draws it.
            let member = input.lead_by(|good| self.holding(good));
            if !optional_keeps_value_by(process, input, member, market) {
                continue;
            }
            for effect in input.optional_effects().into_iter().flatten() {
                if let InputEffect::Output(share) = effect {
                    mult += share * input.effect_scale(member);
                }
            }
        }
        output.amount * mult
    }

    /// # Capital Runs
    ///
    /// Runs of `process` the capital this firm holds covers, when that
    /// capital is all the process needs.
    ///
    /// Every required input must be [`InputType::Capital`], and there must
    /// be at least one. Each gives the units [`Self::holding`] over its
    /// amount. Returns the fewest of those, or `None` when the process needs
    /// anything else.
    pub fn capital_runs(&self, process: &Process) -> Option<f64> {
        let mut runs: Option<f64> = None;
        for input in process.inputs.iter().filter(|input| !input.is_optional()) {
            if !matches!(input.input_type, InputType::Capital) || input.amount <= 0.0 {
                return None;
            }
            let covered = input.units_by(|good| self.holding(good)) / input.amount;
            runs = Some(runs.map_or(covered, |least: f64| least.min(covered)));
        }
        runs
    }

    /// # Cap To Purse
    ///
    /// Holds the lines at `open` to the runs this firm can buy inputs for.
    ///
    /// The firm plans its lines together from one budget, and coin given to
    /// one line is not left for another. The budget is the firm's purse at
    /// `market` prices, less `firm.wage_reserve_days` days of its last owner
    /// wage ([`FirmBudget::wage`]) from `factuals`. The first line is held
    /// first, and the [`purchase_cost`] of its runs comes off the budget
    /// before any other line is taken. The other lines that are not new, see
    /// [`Self::is_new_line`], follow in the order of `open`, each taking its
    /// cost off the budget for the next. A line with a target keeps the most
    /// runs of it, up to that target, whose inputs its share can buy, see
    /// [`affordable_runs`]. A line with no target or a missing process is
    /// left as it is.
    ///
    /// The new lines come last, in the order of `open`, and are held to the
    /// profit surplus, see [`Self::profit_surplus`]. Their pool is the least
    /// of that surplus and what the budget has left above
    /// [`Self::reserve_target`], at least 0, plus [`Self::line_fund`] up to
    /// what the budget has left. Each new line takes its
    /// [`purchase_cost`] off that pool and off the budget, so together they
    /// spend no more than the pool, and nothing they take is left for the
    /// lines that came first. A firm that grows only while it can still pay
    /// for its inputs and its wage does not plan itself into a day it cannot
    /// buy for.
    fn cap_to_purse(&mut self, factuals: &Factuals, market: &Market, open: &[usize]) {
        let reserve = factuals.config.firm.wage_reserve_days * self.budget.wage;
        let ramp = factuals.config.firm.line_ramp_days;
        let mut budget = firm_purse(self, market, factuals) - reserve;
        self.purse_cut = 0.0;
        // The first line is held first, from the whole budget, and its cost
        // comes off before any later line, so a later line never starves it.
        let mut first_done = false;
        if open.contains(&0) {
            let line = &self.production_line[0];
            if let (Some(target), Some(process)) = (line.target, factuals.get_process(line.process)) {
                let runs = affordable_runs(self, process, market, factuals, budget, target);
                self.purse_cut += (target - runs).max(0.0);
                budget -= purchase_cost(self, process, market, factuals, runs);
                self.production_line[0].target = Some(runs);
                first_done = true;
            }
        }
        let is_new = |firm: &Self, at: usize| at != 0 && firm.is_new_line(firm.production_line[at].process, ramp);
        for &at in open {
            if (at == 0 && first_done) || is_new(self, at) {
                continue;
            }
            let Some(target) = self.production_line[at].target else {
                continue;
            };
            let Some(process) = factuals.get_process(self.production_line[at].process) else {
                continue;
            };
            let runs = affordable_runs(self, process, market, factuals, budget, target);
            self.purse_cut += (target - runs).max(0.0);
            budget -= purchase_cost(self, process, market, factuals, runs);
            self.production_line[at].target = Some(runs);
        }
        // New lines draw on the profit surplus, above the reserve, and on
        // what an owner paid in for them.
        let mut pool = self.profit_surplus().min((budget - self.reserve_target).max(0.0))
            + self.line_fund.min(budget.max(0.0));
        for &at in open {
            if !is_new(self, at) {
                continue;
            }
            let Some(target) = self.production_line[at].target else {
                continue;
            };
            let Some(process) = factuals.get_process(self.production_line[at].process) else {
                continue;
            };
            let runs = affordable_runs(self, process, market, factuals, pool.min(budget), target);
            self.purse_cut += (target - runs).max(0.0);
            let cost = purchase_cost(self, process, market, factuals, runs);
            budget -= cost;
            pool = (pool - cost).max(0.0);
            self.production_line[at].target = Some(runs);
        }
    }

    /// # Demand Target
    ///
    /// Iterations of `process` that would cover recent sales.
    ///
    /// The process's first output is the good it is planned for. Its
    /// [`FirmPRow::sold_avg`] is raised by `headroom` so the line can grow
    /// into new demand. The buffer is `buffer_days` of that average. The
    /// stock of that good the firm still holds past the buffer, spread over
    /// `stock_days` days, comes off, so unsold stock is sold down before
    /// more is made, and a stock under the buffer adds its gap the same
    /// way. `own_want` units a day that the firm's later lines spend, see
    /// [`Self::own_want`], and `market_gap` units a day of demand buyers
    /// showed past what sold, are added. What is left, at least 0, is divided
    /// by `made`, the units of that output a run makes, see
    /// [`Self::realized_per_run`]. A good with no sales record counts as
    /// sold 0 and its held stock when `unsold` is true (the caller sets it for
    /// a later line with own use or a market gap to plan for), so a new line
    /// can plan for them before it has sold anything.
    /// Returns `None` when the process has no output or the good has no
    /// sales record yet, and 0 when a run makes nothing.
    fn demand_target(
        &self, process: &Process, made: f64, headroom: f64, stock_days: f64, buffer_days: f64,
        own_want: f64, market_gap: f64, unsold: bool,
    ) -> Option<f64> {
        let output = process.outputs.first()?;
        let row = self.property.get(&output.good);
        let (sold, held) = match (row.and_then(|row| row.sold_avg), row) {
            (Some(sold), Some(row)) => (sold, row.quantity),
            _ if unsold => (0.0, row.map_or(0.0, |row| row.quantity)),
            _ => return None,
        };
        let extra = held - sold * buffer_days;
        let want = (sold * (1.0 + headroom) + own_want + market_gap - extra / stock_days).max(0.0);
        if made <= 1e-9 {
            return Some(0.0);
        }
        Some(want / made)
    }

    /// # Made A Profit
    ///
    /// Whether today's sales paid for today's inputs, rot, depreciation, and
    /// the owner wage.
    ///
    /// [`FirmBudget::sold_value`] less [`FirmBudget::input_cost`],
    /// [`FirmBudget::rot_cost`], [`FirmBudget::depreciation`] and
    /// [`FirmBudget::wage`] is above 0. Returns that.
    pub(crate) fn made_a_profit(&self) -> bool {
        let budget = &self.budget;
        budget.sold_value - budget.input_cost - budget.rot_cost - budget.depreciation - budget.wage
            > 1e-9
    }

    /// # Output Paid
    ///
    /// Whether today's runs, at market value, paid for today's inputs, rot,
    /// depreciation, and the owner wage.
    ///
    /// Like [`Self::made_a_profit`], with [`FirmBudget::output_value`] in
    /// place of [`FirmBudget::sold_value`]. A run's output sells on a later
    /// market day, so a firm that just stepped up sells yesterday's smaller
    /// output against today's larger cost, and its sales alone would read as
    /// a loss. Returns that check.
    pub(crate) fn output_paid(&self) -> bool {
        let budget = &self.budget;
        budget.output_value - budget.input_cost - budget.rot_cost - budget.depreciation - budget.wage
            > 1e-9
    }

    /// # Is Depreciated
    ///
    /// Whether this firm spreads the cost of `good` over its life instead
    /// of booking its rot.
    ///
    /// `factuals` supplies the processes and goods. That is a good one of
    /// its lines takes as required [`InputType::Capital`], that none of its
    /// lines puts out, and that rots, see [`capital_life_days`]. Capital the
    /// firm makes itself is split from its stock on the books instead, see
    /// [`Self::is_own_capital`]. Returns that check.
    pub fn is_depreciated(&self, factuals: &Factuals, good: usize) -> bool {
        let rots = factuals
            .get_good(good)
            .and_then(|spec| capital_life_days(spec.working_decay()))
            .is_some();
        if !rots {
            return false;
        }
        let mut capital = false;
        for line in &self.production_line {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            if process.outputs.iter().any(|row| row.good == good) {
                return false;
            }
            capital |= process.inputs.iter().any(|input| {
                input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
            });
        }
        capital
    }

    /// # Is Own Capital
    ///
    /// Whether `good` is capital this firm makes for itself.
    ///
    /// `factuals` supplies the processes and goods. That is a good one of
    /// its lines takes as required [`InputType::Capital`], that one of its
    /// lines puts out, and that rots, see [`capital_life_days`]. Returns
    /// that check.
    pub fn is_own_capital(&self, factuals: &Factuals, good: usize) -> bool {
        let rots = factuals
            .get_good(good)
            .and_then(|spec| capital_life_days(spec.working_decay()))
            .is_some();
        let mut makes = false;
        let mut capital = false;
        for line in &self.production_line {
            let Some(process) = factuals.get_process(line.process) else {
                continue;
            };
            makes |= process.outputs.iter().any(|row| row.good == good);
            capital |= process.inputs.iter().any(|input| {
                input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
            });
        }
        rots && makes && capital
    }

    /// # Capital Need
    ///
    /// Units of `good` this firm's lines keep as capital.
    ///
    /// `factuals` supplies the processes. Each line whose process takes
    /// `good` as required [`InputType::Capital`] needs its runs, its target
    /// or what it attempted when it has none, times that amount. A bucket
    /// slot's need is all on its current good, and a member after it needs
    /// only what the members before it in
    /// [`crate::game::process::ProcessInput::draw_order`] do not hold, so the
    /// slot is not counted once for each member. Returns the sum.
    pub fn capital_need(&self, factuals: &Factuals, good: usize) -> f64 {
        self.production_line
            .iter()
            .filter_map(|line| {
                let process = factuals.get_process(line.process)?;
                let runs = line.target.unwrap_or(line.attempted);
                let need: f64 = process
                    .inputs
                    .iter()
                    .filter(|input| {
                        input.holds_good(good) && !input.is_optional() && matches!(input.input_type, InputType::Capital)
                    })
                    .map(|input| self.member_need(input, good, runs * input.amount))
                    .sum();
                Some(need)
            })
            .sum()
    }

    /// # Member Need
    ///
    /// The part of `need` units of the slot `input` that falls on its member
    /// `good`.
    ///
    /// A one-good slot, or the slot's current good, takes all of it. Any
    /// other member takes what is left after the members before it in
    /// [`crate::game::process::ProcessInput::draw_order`] cover it from their
    /// holdings. Returns those units.
    fn member_need(&self, input: &crate::game::process::ProcessInput, good: usize, need: f64) -> f64 {
        if !input.is_bucket() || good == input.good {
            return need;
        }
        let mut left = need;
        for member in input.draw_order() {
            if member == good {
                break;
            }
            left -= self.holding(member).min(left);
        }
        left.max(0.0)
    }

    /// # Note Capital
    ///
    /// Puts `units` of `good` that cost `cost` on [`Self::capital_costs`].
    ///
    /// `factuals` supplies the goods and processes. Only a good
    /// [`Self::is_depreciated`] takes, with a positive cost and units, is
    /// noted. The cost is spread evenly over [`capital_life_days`] of the
    /// good's decay rate.
    pub fn note_capital(&mut self, factuals: &Factuals, good: usize, units: f64, cost: f64) {
        if !(units > 0.0 && cost > 0.0) || !self.is_depreciated(factuals, good) {
            return;
        }
        let Some(days) = factuals.get_good(good).and_then(|spec| capital_life_days(spec.working_decay())) else {
            return;
        };
        self.capital_costs.push(CapitalCost { good, units, per_day: cost / days as f64, days_left: days });
    }

    /// # Book Rot
    ///
    /// Books tonight's rot and the day's depreciation.
    ///
    /// Run after [`Self::decay_goods`]. `market` prices the goods, every
    /// good at 1 without one, and `factuals` supplies the goods and
    /// processes. Each good's [`FirmPRow::lost`] at that price is added to
    /// [`FirmBudget::rot_cost`], except a good [`Self::is_depreciated`]
    /// takes. A good [`Self::is_own_capital`] takes is split on the books:
    /// its [`Self::own_capital`] units lose their share of the night's rot,
    /// up to their units times [`crate::game::good::Good::working_decay`], and that share is
    /// not booked.
    /// The rest of the rot is the stock's and is booked. Then the own units,
    /// at most the row's quantity, are topped up from stock to
    /// [`Self::capital_need`], and the units moved are put on
    /// [`Self::capital_costs`] at that price over [`capital_life_days`].
    /// The first night, the capital the firm holds beyond the units
    /// already noted is put on [`Self::capital_costs`] at that price with
    /// [`Self::note_capital`], so capital it started with is depreciated
    /// too. Then each capital cost adds its `per_day` to
    /// [`FirmBudget::depreciation`] and loses a day, and a cost with no days
    /// left is dropped.
    pub fn book_rot(&mut self, market: Option<&Market>, factuals: &Factuals) {
        let mut goods: Vec<usize> = self.property.keys().copied().collect();
        goods.sort_unstable();
        let mut rot = 0.0;
        for good in goods {
            if self.is_depreciated(factuals, good) {
                continue;
            }
            let price = market_price(market, good);
            let (lost, quantity) = {
                let row = &self.property[&good];
                (row.lost, row.quantity)
            };
            if !self.is_own_capital(factuals, good) {
                rot += lost * price;
                continue;
            }
            let Some(days) = factuals.get_good(good).and_then(|spec| capital_life_days(spec.working_decay())) else {
                rot += lost * price;
                continue;
            };
            let rate = factuals.get_good(good).map_or(0.0, |spec| spec.working_decay());
            let own = self.own_capital.get(&good).copied().unwrap_or(0.0);
            // The own tools' share of tonight's rot is depreciated, not booked.
            let own_lost = lost.min(own * rate);
            rot += (lost - own_lost) * price;
            let kept = (own - own_lost).min(quantity).max(0.0);
            let moved = (self.capital_need(factuals, good).min(quantity) - kept).max(0.0);
            if moved > 0.0 && price > 0.0 {
                let cost = moved * price;
                self.capital_costs.push(CapitalCost { good, units: moved, per_day: cost / days as f64, days_left: days });
            }
            self.own_capital.insert(good, kept + moved);
        }
        debug_assert!(rot.is_finite() && rot >= 0.0);
        self.budget.rot_cost += rot;
        if !self.capital_seeded {
            self.capital_seeded = true;
            let mut held: Vec<(usize, f64)> =
                self.property.iter().map(|(&good, row)| (good, row.quantity)).collect();
            held.sort_by_key(|&(good, _)| good);
            for (good, quantity) in held {
                let noted: f64 =
                    self.capital_costs.iter().filter(|cost| cost.good == good).map(|cost| cost.units).sum();
                let units = quantity - noted;
                self.note_capital(factuals, good, units, units * market_price(market, good));
            }
        }
        let mut depreciation = 0.0;
        for cost in &mut self.capital_costs {
            depreciation += cost.per_day;
            cost.days_left -= 1;
        }
        self.capital_costs.retain(|cost| cost.days_left > 0);
        debug_assert!(depreciation.is_finite() && depreciation >= 0.0);
        self.budget.depreciation += depreciation;
    }

    /// # Day Marks
    ///
    /// How many of this day's three planning marks the first line earned.
    ///
    /// Profitable is a positive [`FirmBudget::output_value`] at least
    /// [`FIRM_MIN_MARGIN`] above [`FirmBudget::input_cost`]. Finished is
    /// [`ProductionLine::completed`] covering the ask past
    /// [`FIRM_FINISH_GRACE`] when that ask is positive. Selling is
    /// [`FirmBudget::sold_value`] covering the higher of the input cost and
    /// [`FIRM_SELL_SHARE`] of the output value. On a day the line runs a
    /// batch larger than its plan, see [`Self::plan_batches`], that bar is
    /// scaled by the plan over the batch, the day's share of it. A day with
    /// neither bar earns no selling mark. A firm with no line earns none. Returns that count,
    /// from 0 to 3.
    fn day_marks(&self) -> u8 {
        let Some(line) = self.production_line.first() else {
            return 0;
        };
        let mut marks = 0;
        let cost = self.budget.input_cost;
        let output = self.budget.output_value;
        if output > 0.0 && output + 1e-9 >= cost * (1.0 + FIRM_MIN_MARGIN) {
            marks += 1;
        }
        if line.attempted > 0.0
            && line.completed + 1e-9 >= line.attempted * (1.0 - FIRM_FINISH_GRACE)
        {
            marks += 1;
        }
        // A batch's cost falls on its run day, and its sales over the days
        // to the next, so the bar is the day's share of the batch.
        let share = match (self.batch_runs.get(&0), line.target) {
            (Some(&runs), Some(target)) if runs > target + 1e-9 => target / runs,
            _ => 1.0,
        };
        let bar = cost.max(output * FIRM_SELL_SHARE) * share;
        if bar > 1e-9 && self.budget.sold_value + 1e-9 >= bar {
            marks += 1;
        }
        marks
    }
}

impl FirmPRow {
    /// # New
    ///
    /// A zero ledger. Same value as [`Self::default`].
    pub fn new() -> Self {
        Self::default()
    }

    /// # Holding
    ///
    /// Units held in this row: `quantity` plus capital tied up in `used`.
    /// Returns that sum.
    pub fn holding(&self) -> f64 {
        self.quantity + self.used
    }

    /// # Available
    ///
    /// On-hand units not earmarked.
    ///
    /// `quantity` and `reserve` are finite, and `quantity` is at least
    /// `reserve`. A deficit under `1e-6` is treated as nothing left.
    pub fn available(&self) -> f64 {
        debug_assert!(self.quantity.is_finite() && self.reserve.is_finite());
        let left = self.quantity - self.reserve;
        if left < 0.0 {
            debug_assert!(
                left > -1e-6,
                "quantity {} reserve {}",
                self.quantity,
                self.reserve
            );
            return 0.0;
        }
        left
    }

    /// # Spend Aged First
    ///
    /// Removes `units` from the pile, spending old stock before fresh.
    ///
    /// A zero amount changes nothing. `fresh` is a portion of `quantity`,
    /// and `units` is no greater than `quantity`.
    pub fn spend_aged_first(&mut self, units: f64) {
        debug_assert!(units.is_finite() && units >= 0.0);
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite());
        self.keep_fresh_inside();
        debug_assert!(self.fresh >= 0.0);
        debug_assert!(self.fresh <= self.quantity);
        debug_assert!(units <= self.quantity);
        if units == 0.0 {
            return;
        }
        let aged = self.quantity - self.fresh;
        let from_fresh = (units - aged).max(0.0);
        self.fresh -= from_fresh;
        self.keep_fresh_inside();
    }

    /// # Keep Fresh Inside
    ///
    /// Pulls `fresh` back into `0..=quantity` when it sits a scrap outside.
    ///
    /// A spend can leave `fresh` just under 0, or just over `quantity` once
    /// the units have left the pile. A gap of `1e-6` or more is left in
    /// place. A smaller gap is stored on the bound it crossed.
    pub fn keep_fresh_inside(&mut self) {
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite());
        if self.fresh < 0.0 {
            debug_assert!(
                self.fresh > -1e-6,
                "fresh {} quantity {}",
                self.fresh,
                self.quantity
            );
            self.fresh = 0.0;
        } else if self.fresh > self.quantity {
            debug_assert!(
                self.fresh - self.quantity < 1e-6,
                "fresh {} quantity {}",
                self.fresh,
                self.quantity
            );
            self.fresh = self.quantity;
        }
    }

    /// # With Quantity
    ///
    /// Sets quantity. Must be `>= 0.0`.
    pub fn with_quantity(mut self, quantity: f64) -> Self {
        debug_assert!(quantity >= 0.0, "quantity must be >= 0.0");
        self.quantity = quantity;
        self
    }

    /// # With Reserve
    ///
    /// Sets the reserve. Must be `>= 0.0`.
    pub fn with_reserve(mut self, reserve: f64) -> Self {
        debug_assert!(reserve >= 0.0, "reserve must be >= 0.0");
        self.reserve = reserve;
        self
    }

    /// # Fresh Share
    ///
    /// Fraction of `quantity` that is fresh.
    ///
    /// `fresh` is a portion of `quantity`. Returns `0` when `quantity` is `0`.
    pub fn fresh_share(&self) -> f64 {
        debug_assert!(self.quantity.is_finite() && self.quantity >= 0.0);
        debug_assert!(self.fresh.is_finite() && self.fresh >= 0.0);
        debug_assert!(self.fresh <= self.quantity);
        if self.quantity == 0.0 {
            return 0.0;
        }
        self.fresh / self.quantity
    }
}


/// # Held Line
///
/// A later line kept at the least target as the last supplier of its good.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HeldLine {
    /// Days in a row the line has been held.
    pub days: u32,
    /// Coin the line has lost while held: each day's cost past its revenue.
    pub burned: f64,
    /// Days in a row the held line completed no run.
    pub quiet_days: u32,
}

/// # Bump
///
/// Counts one more day in `days` for `key` when `holds`, else clears it.
/// Returns the count after.
fn bump(days: &mut HashMap<usize, u32>, key: usize, holds: bool) -> u32 {
    if !holds {
        days.remove(&key);
        return 0;
    }
    let count = days.entry(key).or_insert(0);
    *count += 1;
    *count
}

/// # Splits By Runs
///
/// Whether `input` is a required good a line uses up in proportion to its
/// runs: destroyed or consumed, not optional, and not time. Returns that.
fn splits_by_runs(input: &crate::game::process::ProcessInput) -> bool {
    !input.is_optional()
        && input.good != TIME
        && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
}

/// # Shared Needs
///
/// Units each shared good is needed today by the lines with a set run.
///
/// `lines` holds each line's process, the day's run target and its listed
/// optionals. `factuals` supplies the processes. A line with a target
/// above 0 needs its target times the amount of each input that
/// [`splits_by_runs`]. Only goods two or more such lines need are kept.
/// Returns the summed need of each kept good.
fn shared_needs(lines: &[(usize, Option<f64>, Vec<usize>)], factuals: &Factuals) -> HashMap<usize, f64> {
    let mut need: HashMap<usize, (f64, u32)> = HashMap::new();
    for (process_id, target, _) in lines {
        let (Some(process), Some(n)) = (factuals.get_process(*process_id), *target) else {
            continue;
        };
        if n <= 0.0 {
            continue;
        }
        for input in process.inputs.iter().filter(|input| splits_by_runs(input)) {
            let entry = need.entry(input.good).or_insert((0.0, 0));
            entry.0 += n * input.amount;
            entry.1 += 1;
        }
    }
    need.into_iter().filter(|(_, (_, users))| *users >= 2).map(|(good, (units, _))| (good, units)).collect()
}

/// # Gap Toward
///
/// Moves `fraction` of the way from `current` to `aim`, at least one
/// [`run_step`] in that direction, and never past `aim`. Returns the new
/// value.
/// # Output Short
///
/// Whether `process`'s first output is short on `market`.
///
/// Short is [`crate::game::market::MarketGood::short_days`] above 0: buyers
/// sought more than was offered on the last market day. It clears the
/// first day offers cover the bids. No market, no output, or no row for
/// the good is not short. Returns that.
fn output_short(process: &Process, market: Option<&Market>) -> bool {
    process
        .outputs
        .first()
        .and_then(|output| market?.goods.get(&output.good))
        .is_some_and(|row| row.short_days > 0)
}

/// # Recipe Pays
///
/// Whether one run of `process` is worth more than the inputs it spends,
/// at `market` prices.
///
/// The worth and the spend are [`line_value`]'s output and cost. No
/// market prices every good at 1. Returns that.
fn recipe_pays(process: &Process, market: Option<&Market>, factuals: &Factuals) -> bool {
    let value = line_value(process, market, factuals);
    value.output > value.cost + 1e-12
}

fn gap_toward(current: f64, aim: f64, fraction: f64) -> f64 {
    let gap = aim - current;
    if gap.abs() < 1e-9 {
        return current;
    }
    let raw = (gap.abs() * fraction).max(run_step(current, gap > 0.0)).min(gap.abs());
    if gap > 0.0 { current + raw } else { current - raw }
}

/// # Made Goods
///
/// The goods `process` puts out, time aside. Returns them.
fn made_goods(process: &Process) -> HashSet<usize> {
    process
        .outputs
        .iter()
        .filter(|output| output.good != TIME)
        .map(|output| output.good)
        .collect()
}

/// # Spent Goods
///
/// The goods `process` spends as required destroyed or consumed inputs,
/// time aside. Returns them.
fn spent_goods(process: &Process) -> HashSet<usize> {
    process
        .inputs
        .iter()
        .filter(|input| {
            input.good != TIME
                && !input.is_optional()
                && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
        })
        .map(|input| input.good)
        .collect()
}

/// # Output Price Trend
///
/// The smoothed daily price change of `process`'s first output on `market`.
///
/// No market, or a good the market does not list, is 0. Positive is rising.
fn output_price_trend(process: &Process, market: Option<&Market>) -> f64 {
    let Some(market) = market else { return 0.0 };
    let Some(output) = process.outputs.first() else { return 0.0 };
    market.goods.get(&output.good).map(|row| row.price_trend).unwrap_or(0.0)
}


#[cfg(test)]
mod day_should {
    use std::collections::{HashMap, HashSet};

    use super::{Firm, FirmPRow, ProductionLine};
    use crate::game::market::Market;
    use crate::game::factuals::Factuals;
    use crate::game::good::{Good, GoodTag};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
    
    const INPUT: usize = 2;
    const OUTPUT: usize = 3;
    const COIN: usize = 1;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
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

    fn mill(output: f64) -> Process {
        Process::new(1, "mill", 0)
            .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(OUTPUT, output, true))
    }

    fn firm_with(target: Option<f64>, input: f64) -> (Firm, Factuals) {
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        factuals.processes.insert(1, mill(3.0));
        let mut firm = Firm::new(1, "mill".into());
        if input > 0.0 {
            firm.property.insert(INPUT, FirmPRow::new().with_quantity(input));
        }
        firm.production_line.push(ProductionLine {
            process: 1,
            target,
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        (firm, factuals)
    }

    #[test]
    fn spread_capital_over_its_life() {
        use super::capital_life_days;
        assert_eq!(capital_life_days(0.1), Some(10));
        assert_eq!(capital_life_days(0.3), Some(4));
        assert_eq!(capital_life_days(2.0), Some(1));
        assert_eq!(capital_life_days(0.0), None);
    }

    #[test]
    fn depreciate_bought_and_held_capital_instead_of_its_rot() {
        // Tools rot at a tenth a day, so each cost spreads over 10 nights.
        // One tool was bought for 5 and the firm holds two, so the other is
        // seeded at the price of 1. The tool's rot is not booked. The input's
        // rot is.
        const TOOL: usize = 4;
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.5));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        factuals.goods.insert(TOOL, good(TOOL, 0.1));
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let mut tools = FirmPRow::new().with_quantity(2.0);
        tools.lost = 0.2;
        firm.property.insert(TOOL, tools);
        let mut input = FirmPRow::new().with_quantity(1.0);
        input.lost = 3.0;
        firm.property.insert(INPUT, input);
        assert!(firm.is_depreciated(&factuals, TOOL));
        assert!(!firm.is_depreciated(&factuals, INPUT));
        firm.note_capital(&factuals, TOOL, 1.0, 5.0);
        firm.book_rot(None, &factuals);
        near(firm.budget.rot_cost, 3.0);
        near(firm.budget.depreciation, 0.6);
        for row in firm.property.values_mut() {
            row.lost = 0.0;
        }
        for _ in 0..9 {
            firm.book_rot(None, &factuals);
        }
        near(firm.budget.depreciation, 6.0);
        assert!(firm.capital_costs.is_empty());
        firm.book_rot(None, &factuals);
        near(firm.budget.depreciation, 6.0);
    }

    #[test]
    fn split_own_tools_from_stock_and_depreciate_them() {
        // The mill puts out the good it keeps as capital, and its one run
        // keeps one. The first night all 0.2 of rot is stock's, and one unit
        // moves to its own tools at 1, spread over 10 nights. The next night
        // the own tool's 0.1 of the 0.18 rotted is depreciated, the other
        // 0.08 is booked, and 0.1 more moves over.
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        let rots = Good {
            id: OUTPUT,
            name: "bread".into(),
            class: None,
            decay_rate: 0.1,
            wear_rate: 0.0,
            decay_result: std::collections::HashMap::new(),
            mass: 1.0,
            volume: 1.0,
            tags: std::collections::HashSet::new(),
            categories: vec![],
        };
        factuals.goods.insert(OUTPUT, rots);
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(OUTPUT, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        assert!(firm.is_own_capital(&factuals, OUTPUT));
        assert!(!firm.is_depreciated(&factuals, OUTPUT));
        let mut stock = FirmPRow::new().with_quantity(2.0);
        stock.lost = 0.2;
        firm.property.insert(OUTPUT, stock);
        firm.book_rot(None, &factuals);
        near(firm.budget.rot_cost, 0.2);
        near(firm.budget.depreciation, 0.1);
        near(firm.own_capital[&OUTPUT], 1.0);
        let row = firm.property.get_mut(&OUTPUT).unwrap();
        row.quantity = 1.8;
        row.lost = 0.18;
        firm.book_rot(None, &factuals);
        near(firm.budget.rot_cost, 0.28);
        near(firm.budget.depreciation, 0.21);
        near(firm.own_capital[&OUTPUT], 1.0);
    }

    #[test]
    fn not_run_a_line_neither_the_firm_nor_its_market_has_unlocked() {
        // The mill is locked behind tech 7. Known by neither, it does not run.
        let (mut firm, mut factuals) = firm_with(Some(1.0), 5.0);
        crate::game::techtree::lock_behind(&mut factuals, 7, &[1], &[]);
        let mut market = Market::new(1);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line[0].completed, 0.0);
        near(firm.property[&INPUT].quantity, 5.0);
        // The firm's own tech opens it.
        firm.tech.unlocked.insert(7);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line[0].completed, 1.0);
        // So does its market's.
        let (mut other, _) = firm_with(Some(1.0), 5.0);
        market.tech.unlocked.insert(7);
        other.produce(&factuals, Some(&market));
        near(other.production_line[0].completed, 1.0);
    }

    #[test]
    fn a_target_under_one_runs_that_fraction_of_the_process() {
        // A target of a quarter takes a quarter of the one input and makes a
        // quarter of the 3 output, and the line finishes the whole ask.
        let (mut firm, factuals) = firm_with(Some(0.25), 5.0);
        firm.produce(&factuals, None);
        let line = &firm.production_line[0];
        near(line.attempted, 0.25);
        near(line.completed, 0.25);
        near(firm.property[&INPUT].consumed, 0.25);
        near(firm.property[&OUTPUT].produced, 0.75);
    }

    #[test]
    fn a_target_records_the_ask_and_the_finish() {
        let (mut firm, factuals) = firm_with(Some(2.0), 5.0);
        firm.produce(&factuals, None);
        let line = &firm.production_line[0];
        near(line.attempted, 2.0);
        near(line.completed, 2.0);
        near(firm.property[&INPUT].quantity, 3.0);
        near(firm.property[&INPUT].consumed, 2.0);
        near(firm.property[&OUTPUT].quantity, 6.0);
        near(firm.property[&OUTPUT].produced, 6.0);
        near(firm.property[&OUTPUT].fresh, 6.0);
    }

    #[test]
    fn a_short_stock_still_records_the_ask() {
        let (mut firm, factuals) = firm_with(Some(4.0), 1.0);
        firm.produce(&factuals, None);
        near(firm.production_line[0].attempted, 4.0);
        near(firm.production_line[0].completed, 1.0);
        near(firm.property[&INPUT].consumed, 1.0);
        near(firm.property[&OUTPUT].produced, 3.0);
    }

    #[test]
    fn an_open_line_runs_the_stock() {
        let (mut firm, factuals) = firm_with(None, 3.5);
        firm.produce(&factuals, None);
        near(firm.production_line[0].attempted, 3.5);
        near(firm.production_line[0].completed, 3.5);
        near(firm.property[&OUTPUT].quantity, 10.5);
    }

    #[test]
    fn a_zero_target_and_a_missing_process_record_nothing() {
        let (mut firm, factuals) = firm_with(Some(0.0), 5.0);
        firm.production_line.push(ProductionLine {
            process: 99,
            target: Some(3.0),
            inputs: vec![],
            attempted: 4.0,
            completed: 4.0,
        });
        firm.produce(&factuals, None);
        near(firm.production_line[0].attempted, 0.0);
        near(firm.production_line[0].completed, 0.0);
        near(firm.property[&INPUT].quantity, 5.0);
        near(firm.property[&INPUT].consumed, 0.0);
        near(firm.production_line[1].attempted, 0.0);
        near(firm.production_line[1].completed, 0.0);
        assert!(firm.property.get(&OUTPUT).is_none());
    }

    #[test]
    fn a_tool_at_work_wears_faster_than_an_idle_one() {
        // Two tools at 2% decay and 10% wear: one runs the mill, one sits.
        // The working tool loses 0.1 to wear and does not rot; the idle one
        // decays 2%: 0.9 and 0.98, so 1.88 stay and 0.12 are lost.
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        const TOOL: usize = 9;
        factuals.goods.insert(TOOL, good(TOOL, 0.02).with_wear_rate(0.10));
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
        firm.property.insert(TOOL, FirmPRow::new().with_quantity(2.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.produce(&factuals, None);
        near(firm.property[&TOOL].used, 1.0);
        firm.decay_goods(&factuals);
        near(firm.property[&TOOL].quantity, 1.88);
        near(firm.property[&TOOL].lost, 0.12);
        assert_eq!(super::capital_life_days(factuals.goods[&TOOL].working_decay()), Some(10));
    }

    #[test]
    fn a_used_good_with_no_wear_wears_at_its_decay_rate() {
        // A tool with 5% decay and no wear: the working one wears 5% and
        // the idle one rots 5%, 0.95 each, so 1.9 stay and 0.1 are lost.
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        const TOOL: usize = 9;
        factuals.goods.insert(TOOL, good(TOOL, 0.05));
        near(factuals.goods[&TOOL].working_decay(), 0.05);
        // Wear below decay is used as it is.
        near(good(TOOL, 0.10).with_wear_rate(0.07).working_decay(), 0.07);
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
        firm.property.insert(TOOL, FirmPRow::new().with_quantity(2.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(1.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.produce(&factuals, None);
        near(firm.property[&TOOL].used, 1.0);
        firm.decay_goods(&factuals);
        near(firm.property[&TOOL].quantity, 1.9);
        near(firm.property[&TOOL].lost, 0.1);
    }

    #[test]
    fn a_used_exposure_good_with_no_wear_does_not_wear() {
        // An exposure good does not decay while owned, so a use does not
        // wear it unless it names a wear rate.
        for (wear, kept, lost) in [(0.0, 2.0, 0.0), (0.10, 1.9, 0.1)] {
            let mut factuals = Factuals::new();
            factuals.goods.insert(INPUT, good(INPUT, 0.0));
            factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
            const TOOL: usize = 9;
            let mut tool = good(TOOL, 0.05).with_wear_rate(wear);
            tool.tags.insert(crate::game::good::GoodTag::Exposure);
            factuals.goods.insert(TOOL, tool);
            factuals.processes.insert(
                1,
                mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
            );
            let mut firm = Firm::new(1, "mill".into());
            firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
            firm.property.insert(TOOL, FirmPRow::new().with_quantity(2.0));
            firm.production_line.push(ProductionLine {
                process: 1,
                target: Some(1.0),
                inputs: vec![],
                attempted: 0.0,
                completed: 0.0,
            });
            firm.produce(&factuals, None);
            near(firm.property[&TOOL].used, 1.0);
            firm.decay_goods(&factuals);
            near(firm.property[&TOOL].quantity, kept);
            near(firm.property[&TOOL].lost, lost);
            near(factuals.goods[&TOOL].working_decay(), wear);
        }
    }

    #[test]
    fn capital_leaves_the_pile_until_decay() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        const TOOL: usize = 9;
        factuals.goods.insert(TOOL, good(TOOL, 0.0));
        factuals.processes.insert(
            1,
            mill(3.0).with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
        firm.property.insert(TOOL, FirmPRow::new().with_quantity(1.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: None,
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.produce(&factuals, None);
        near(firm.production_line[0].completed, 1.0);
        near(firm.property[&TOOL].quantity, 0.0);
        near(firm.property[&TOOL].used, 1.0);
        firm.decay_goods(&factuals);
        near(firm.property[&TOOL].quantity, 1.0);
        near(firm.property[&TOOL].used, 0.0);
        near(firm.property[&TOOL].lost, 0.0);
    }

    #[test]
    fn aging_stock_rots_and_fresh_stays() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, good(1, 0.25));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(
            1,
            FirmPRow {
                quantity: 10.0,
                fresh: 6.0,
                consumed: 3.0,
                reserve: 2.0,
                ..FirmPRow::default()
            },
        );
        firm.decay_goods(&factuals);
        let row = &firm.property[&1];
        near(row.quantity, 9.0);
        near(row.fresh, 6.0);
        near(row.lost, 1.0);
        near(row.consumed, 3.0);
        near(row.reserve, 2.0);
    }

    #[test]
    fn an_owned_exposure_good_stays_whole() {
        let mut kind = good(1, 1.0);
        kind.tags.insert(GoodTag::Exposure);
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, kind);
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(1, FirmPRow::new().with_quantity(10.0));
        firm.decay_goods(&factuals);
        near(firm.property[&1].quantity, 10.0);
        near(firm.property[&1].lost, 0.0);
    }

    #[test]
    fn rot_credits_the_decay_result_without_marking_it_fresh() {
        let mut kind = good(1, 1.0);
        kind.decay_result.insert(2, 0.5);
        let mut factuals = Factuals::new();
        factuals.goods.insert(1, kind);
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(1, FirmPRow::new().with_quantity(4.0));
        firm.decay_goods(&factuals);
        near(firm.property[&1].quantity, 0.0);
        near(firm.property[&1].lost, 4.0);
        near(firm.property[&2].quantity, 2.0);
        near(firm.property[&2].fresh, 0.0);
        near(firm.property[&2].produced, 0.0);
    }

    #[test]
    fn offers_reserve_inputs_and_list_only_output() {
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        factuals.goods.insert(COIN, good(COIN, 0.0));
        factuals.processes.insert(1, mill(3.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(4.0));
        firm.property.insert(OUTPUT, FirmPRow::new().with_quantity(5.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(2.0));
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(2.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let offers = firm.post_sale_offers(&factuals);
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].seller, crate::game::actor::Actor::Firm(1));
        assert_eq!(offers[0].good, OUTPUT);
        // Nothing was made yesterday, so a tenth of the 5 held is 0.5, which
        // is under a whole unit, so one unit is offered.
        near(offers[0].amount, 1.0);
        near(firm.property[&INPUT].reserve, 2.0);
        near(firm.property[&OUTPUT].reserve, 0.0);
        near(firm.property[&COIN].reserve, 0.0);

        firm.dead = true;
        assert!(firm.post_sale_offers(&factuals).is_empty());
    }

    #[test]
    fn offers_the_last_output_and_a_share_of_held_stock() {
        // Three made yesterday are offered, and a tenth of the other two.
        let mut factuals = Factuals::new();
        factuals.goods.insert(INPUT, good(INPUT, 0.0));
        factuals.goods.insert(OUTPUT, good(OUTPUT, 0.0));
        factuals.processes.insert(1, mill(3.0));
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(
            OUTPUT,
            FirmPRow {
                quantity: 5.0,
                made: 3.0,
                ..FirmPRow::default()
            },
        );
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(0.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        let offers = firm.post_sale_offers(&factuals);
        assert_eq!(offers.len(), 1);
        near(offers[0].amount, 3.2);

        // More made than is on hand offers only what is on hand.
        firm.property.get_mut(&OUTPUT).unwrap().made = 9.0;
        near(firm.post_sale_offers(&factuals)[0].amount, 5.0);

        // A day that made nothing still offers the usual sales of 2 from stock.
        let row = firm.property.get_mut(&OUTPUT).unwrap();
        row.made = 0.0;
        row.sold_avg = Some(2.0);
        near(firm.post_sale_offers(&factuals)[0].amount, 2.0);
        // A day with a run keeps the share rule: 1 made and a tenth of the other 4.
        firm.property.get_mut(&OUTPUT).unwrap().made = 1.0;
        near(firm.post_sale_offers(&factuals)[0].amount, 1.4);
        // A fraction made on a stock of 5 lists one whole unit, not 0.2 plus a tenth.
        firm.property.get_mut(&OUTPUT).unwrap().made = 0.2;
        near(firm.post_sale_offers(&factuals)[0].amount, 1.0);
        // Under a whole unit on hand, nothing a buyer could take is listed beyond it.
        let row = firm.property.get_mut(&OUTPUT).unwrap();
        row.quantity = 0.6;
        row.made = 0.6;
        near(firm.post_sale_offers(&factuals)[0].amount, 0.6);
    }

    #[test]
    fn spend_the_line_fund_on_new_lines_and_clear_it_after() {
        let line = |process| ProductionLine { process, target: None, inputs: vec![], attempted: 0.0, completed: 0.0 };
        let mut firm = Firm::new(1, "mill".into());
        firm.production_line.push(line(1));
        firm.production_line.push(line(2));
        firm.line_age.insert(2, 0);
        firm.line_fund = 5.0;
        firm.line_books.insert(1, super::LineBook { bought: 4.0, ..Default::default() });
        firm.line_books.insert(2, super::LineBook { bought: 2.0, ..Default::default() });
        let factuals = Factuals::new();
        // Only the new line's purchases come off the fund.
        firm.record_keeping(&factuals);
        assert!((firm.line_fund - 3.0).abs() < 1e-9, "{}", firm.line_fund);
        // Once no line is new, what is left goes back to the purse.
        firm.line_age.insert(2, factuals.config.firm.line_ramp_days);
        firm.record_keeping(&factuals);
        assert_eq!(firm.line_fund, 0.0);
    }

    #[test]
    fn record_keeping_keeps_the_days_output_as_made() {
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(
            OUTPUT,
            FirmPRow {
                quantity: 5.0,
                produced: 3.0,
                made: 1.0,
                ..FirmPRow::default()
            },
        );
        firm.record_keeping(&Factuals::new());
        near(firm.property[&OUTPUT].made, 3.0);
        near(firm.property[&OUTPUT].produced, 0.0);
    }

    #[test]
    fn a_dead_firm_records_no_run() {
        let (mut firm, factuals) = firm_with(Some(2.0), 5.0);
        firm.production_line[0].attempted = 2.0;
        firm.production_line[0].completed = 2.0;
        firm.dead = true;
        firm.produce(&factuals, None);
        near(firm.production_line[0].attempted, 0.0);
        near(firm.production_line[0].completed, 0.0);
        near(firm.property[&INPUT].quantity, 5.0);
    }

    #[test]
    fn record_keeping_clears_the_day_and_leaves_stock_and_sold() {
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(
            1,
            FirmPRow {
                quantity: 4.0,
                reserve: 1.0,
                fresh: 2.0,
                lost: 0.5,
                consumed: 1.0,
                spent: 0.25,
                sold: 3.0,
                produced: 6.0,
                ..FirmPRow::default()
            },
        );
        firm.budget.input_cost = 4.0;
        firm.budget.sold_value = 9.0;
        firm.record_keeping(&Factuals::new());
        let row = &firm.property[&1];
        near(row.quantity, 4.0);
        near(row.sold, 3.0);
        near(row.reserve, 0.0);
        near(row.fresh, 0.0);
        near(row.lost, 0.0);
        near(row.consumed, 0.0);
        near(row.spent, 0.0);
        near(row.produced, 0.0);
        near(firm.budget.input_cost, 4.0);
        near(firm.budget.sold_value, 9.0);
    }

    #[test]
    fn a_run_prices_its_inputs_and_its_output() {
        let (mut firm, factuals) = firm_with(Some(2.0), 5.0);
        let mut market = Market::new(1);
        market.set_amv(INPUT, 4.0);
        market.set_amv(OUTPUT, 3.0);
        firm.produce(&factuals, Some(&market));
        near(firm.budget.input_cost, 8.0);
        near(firm.budget.output_value, 18.0);
    }
}

#[cfg(test)]
mod plan_should {
    
    use super::{buffer_days, run_step, Firm, FirmPRow, ProductionLine};
    use crate::game::config::{FIRM_MIN_LINE_TARGET, FIRM_SHRINK_AIM};
    use crate::game::good::Good;
    use crate::game::factuals::Factuals;
    use crate::game::market::{Market, MarketGood};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    const INPUT: usize = 2;
    const OUTPUT: usize = 3;
    const OTHER: usize = 4;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn line(target: Option<f64>) -> ProductionLine {
        ProductionLine {
            process: 1,
            target,
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        }
    }

    fn workshop(output: f64, input_amount: f64, target: Option<f64>) -> (Firm, Factuals) {
        let mut factuals = Factuals::new();
        // The cash runway is tested on its own, so these plans skip it.
        factuals.config.firm.growth_runway_days = 0.0;
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, input_amount, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, output, true)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property
            .insert(INPUT, FirmPRow::new().with_quantity(input_amount));
        firm.production_line.push(line(target));
        // Organic planning is tested on its own: a placeholder goal moves no
        // line and draws no other.
        firm.plan.steps = vec![crate::game::personality::FirmGoal::HorizontalIntegrate];
        (firm, factuals)
    }

    /// # Lasting
    ///
    /// Gives `firm` lasting unmet demand for its first good, ten units a
    /// day, past one run's output. Strategy grows a line only on lasting
    /// unmet demand, see [`Firm::review_strategy`], so a test of the day
    /// marks sets it first.
    fn lasting(firm: &mut Firm) {
        firm.unmet_trend = Some(10.0);
    }

    fn ran(firm: &mut Firm, attempted: f64, completed: f64, input: f64, output: f64, sold: f64) {
        let line = &mut firm.production_line[0];
        line.attempted = attempted;
        line.completed = completed;
        firm.budget.input_cost = input;
        firm.budget.output_value = output;
        firm.budget.sold_value = sold;
    }

    /// A workshop at 4 runs of 2 output whose good is short, with 100 coin
    /// and a market that prices input and output at 1, working the goal.
    fn goal_workshop(goal: crate::game::personality::FirmGoal) -> (Firm, Factuals, Market) {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(INPUT, 1.0);
        market.set_amv(OUTPUT, 1.0);
        market.goods.insert(OUTPUT, MarketGood::new());
        market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
        // The input is on offer, so growth can buy it.
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.plan.steps = vec![goal];
        firm.plan.elapsed = 1;
        firm.plan.check_in = 5;
        (firm, factuals, market)
    }

    /// The goal workshop with a second line: 2 runs of a recipe that turns 1
    /// input into 2 of another good, priced at `other_price`.
    fn two_line_workshop(goal: crate::game::personality::FirmGoal, other_price: f64) -> (Firm, Factuals, Market) {
        let (mut firm, mut factuals, mut market) = goal_workshop(goal);
        factuals.processes.insert(
            2,
            Process::new(2, "loom", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OTHER, 2.0, true)),
        );
        market.set_amv(OTHER, other_price);
        market.goods.insert(OTHER, MarketGood::new());
        firm.production_line.push(ProductionLine { process: 2, target: Some(2.0), inputs: vec![], attempted: 2.0, completed: 2.0 });
        (firm, factuals, market)
    }

    #[test]
    fn start_with_no_research_budget_grow_it_only_on_a_research_goal_and_hold_it() {
        use crate::game::personality::{FirmGoal, RESEARCH_GOAL_SHARE};
        let (mut firm, factuals, market) = goal_workshop(FirmGoal::Research);
        assert_eq!(Firm::new(9, "new".into()).research_budget, 0.0);
        assert_eq!(firm.research_budget, 0.0);
        assert_eq!(firm.research_focus, 1);
        // A research goal adds a fifth of the average profit, and is met at once.
        firm.profit_avg = Some(50.0);
        firm.start_goal(&factuals, Some(&market));
        near(firm.research_budget, RESEARCH_GOAL_SHARE * 50.0);
        near(firm.research_budget, 10.0);
        assert!(firm.goal_met());
        // Held from day to day while the firm can carry it.
        for _ in 0..5 {
            firm.hold_research_budget();
        }
        near(firm.research_budget, 10.0);
        // Another goal grows nothing.
        firm.plan.steps = vec![FirmGoal::SaveFor { days: 15.0 }];
        firm.start_goal(&factuals, Some(&market));
        near(firm.research_budget, 10.0);
        // Each research pick adds another fifth of the profit then.
        firm.plan.steps = vec![FirmGoal::Research];
        firm.profit_avg = Some(40.0);
        firm.start_goal(&factuals, Some(&market));
        near(firm.research_budget, 18.0);
        // No profit adds nothing.
        firm.profit_avg = Some(-3.0);
        near(firm.grow_research_budget(), 0.0);
        firm.profit_avg = None;
        near(firm.grow_research_budget(), 0.0);
        // A loss cuts it by the loss, and starving halves it.
        firm.profit_avg = Some(-3.0);
        firm.hold_research_budget();
        near(firm.research_budget, 15.0);
        firm.starve_days = 1;
        firm.hold_research_budget();
        near(firm.research_budget, 7.5);
        // A loss larger than the budget clears it.
        firm.starve_days = 0;
        firm.profit_avg = Some(-100.0);
        firm.hold_research_budget();
        assert_eq!(firm.research_budget, 0.0);
    }

    #[test]
    fn spend_research_as_a_cost_in_the_day_s_profit_and_running_cost() {
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::Research);
        firm.budget = super::FirmBudget { sold_value: 10.0, research: 4.0, ..Default::default() };
        firm.note_base_profit(&factuals, Some(&market));
        near(firm.profit_avg.expect("noted"), 6.0);
        firm.record_cost(5);
        near(*firm.costs.last().expect("recorded"), 4.0);
    }

    #[test]
    fn a_drop_goal_picks_the_least_efficient_line() {
        // The first line returns 2 per coin of input; the second 0.8.
        let (firm, factuals, market) = two_line_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate, 0.4);
        assert_eq!(firm.goal_line(&factuals, Some(&market), false), 1);
        assert_eq!(firm.goal_line(&factuals, Some(&market), true), 0);
        // The second returns 6 per coin, so the first is now the weaker.
        let (firm, factuals, market) = two_line_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate, 3.0);
        assert_eq!(firm.goal_line(&factuals, Some(&market), false), 0);
        assert_eq!(firm.goal_line(&factuals, Some(&market), true), 1);
    }

    #[test]
    fn a_drop_goal_closes_a_really_unprofitable_or_inconsistent_line_and_trims_a_weak_one() {
        use crate::game::personality::FirmGoal;
        // A return of 0.4 is under half its cost: the line closes.
        let (mut firm, mut factuals, market) = two_line_workshop(FirmGoal::DropLine { process: 2 }, 0.2);
        factuals.config.firm.line_drop_days = 10;
        firm.start_goal(&factuals, Some(&market));
        assert_eq!(firm.production_line.len(), 1);
        assert_eq!(firm.production_line[0].process, 1);
        assert_eq!((firm.plan.stats.closes, firm.plan.stats.trims), (1, 0));
        assert!(firm.goal_met());
        // A return of 0.8 is weak but not that: the line is trimmed to 1 run.
        let (mut firm, mut factuals, market) = two_line_workshop(FirmGoal::DropLine { process: 2 }, 0.4);
        factuals.config.firm.line_drop_days = 10;
        firm.start_goal(&factuals, Some(&market));
        assert_eq!(firm.production_line.len(), 2);
        near(firm.plan.aim, 1.0);
        assert_eq!((firm.plan.stats.closes, firm.plan.stats.trims), (0, 1));
        // The same weak line, losing 5 of the 10 days that drop it, is
        // inconsistent and closes.
        let (mut firm, mut factuals, market) = two_line_workshop(FirmGoal::DropLine { process: 2 }, 0.4);
        factuals.config.firm.line_drop_days = 10;
        firm.line_loss_days.insert(2, 5);
        firm.start_goal(&factuals, Some(&market));
        assert_eq!(firm.production_line.len(), 1);
        assert_eq!(firm.lines_dropped_loss, 1);
        // The first line is never closed, however poor: it is trimmed.
        let (mut firm, mut factuals, mut market) = two_line_workshop(FirmGoal::DropLine { process: 1 }, 3.0);
        factuals.config.firm.line_drop_days = 10;
        market.set_amv(OUTPUT, 0.1);
        firm.start_goal(&factuals, Some(&market));
        assert_eq!(firm.production_line.len(), 2);
        assert_eq!(firm.plan.stats.trims, 1);
    }

    #[test]
    fn organic_growth_steps_a_later_line_one_run_only_while_it_may_grow() {
        // A short, paying second line steps up one run outside any goal.
        let (mut firm, factuals, mut market) = two_line_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate, 3.0);
        let row = market.goods.get_mut(&OTHER).expect("row");
        row.short_days = 1;
        row.unmet = 20.0;
        row.sought = 20.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[1].target.unwrap(), 3.0);
        // Without the cash to keep a bigger line running, it holds.
        let (mut firm, mut factuals, mut market) = two_line_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate, 3.0);
        factuals.config.firm.growth_runway_days = 10_000.0;
        let row = market.goods.get_mut(&OTHER).expect("row");
        row.short_days = 1;
        row.unmet = 20.0;
        row.sought = 20.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[1].target.unwrap(), 2.0);
    }

    #[test]
    fn open_a_new_firm_settling_with_a_save_goal() {
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.settle_save_days = 10.0;
        assert!(!firm.settling);
        firm.open_settling(&factuals);
        assert!(firm.settling);
        assert!(matches!(firm.plan.active(), Some(crate::game::personality::FirmGoal::SaveFor { days }) if (*days - 10.0).abs() < 1e-9));
        // A max age of 0 turns the phase off.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.settle_max_days = 0;
        firm.open_settling(&factuals);
        assert!(!firm.settling);
    }

    #[test]
    fn hold_a_settling_firm_s_line_where_a_settled_firm_grows() {
        // The short good that frees the line to 5 in the test above.
        let build = |settling: bool| {
            let mut market = Market::new(1);
            market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
            market.goods.insert(OUTPUT, MarketGood::new());
            market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
            market.goods.get_mut(&OUTPUT).expect("row").sought = 10.0;
            market.currencies.push(1);
            let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
            firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
            firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), sold: 4.0, ..FirmPRow::new() });
            ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
            firm.settling = settling;
            (firm, factuals, market)
        };
        let (mut firm, factuals, market) = build(false);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 5.0);
        let (mut firm, factuals, market) = build(true);
        firm.planning(&factuals, Some(&market));
        assert!(firm.settling);
        near(firm.production_line[0].target.unwrap(), 4.0);
        // It still shrinks: a day of no sales steps it down.
        let (mut firm, factuals, market) = build(true);
        ran(&mut firm, 4.0, 4.0, 10.0, 0.0, 0.0);
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), sold: 0.0, sold_trend: Some(0.0), made_trend: Some(8.0), ..FirmPRow::new() });
        firm.planning(&factuals, Some(&market));
        assert!(firm.production_line[0].target.unwrap() <= 4.0 + 1e-9);
    }

    #[test]
    fn hold_a_settling_firm_s_add_goal_and_margin_push_off() {
        // An AddLine goal that grows a settled firm from 4 to 5 leaves a
        // settling one at 4.
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::AddLine { process: 1 });
        firm.settling = true;
        firm.plan.base = 4.0;
        firm.plan.aim = 6.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 4.0);
        // A review never turns a settling firm to Grow or pushes it.
        let (mut firm, factuals, market) = pushing(10.0, 3.0);
        firm.settling = true;
        review(&mut firm, &factuals, &market);
        assert_eq!(firm.strategy.mode, super::StrategyMode::Hold);
        assert!(!firm.strategy.pushed);
        let _ = market;
    }

    #[test]
    fn draw_only_save_drop_price_and_reduce_cost_while_settling() {
        use crate::game::personality::{step_kind, Personality};
        let mut settling_kinds = std::collections::HashSet::new();
        let mut free_kinds = std::collections::HashSet::new();
        for settling in [true, false] {
            let mut market = Market::new(7);
            market.currencies.push(1);
            market.set_amv(INPUT, 1.0);
            market.set_amv(OUTPUT, 1.0);
            for _ in 0..300 {
                let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
                factuals.config.firm.settle_save_days = 10.0;
                firm.personality = Personality { aggression: 0.8, novelty: 0.8, ..Personality::default() };
                firm.settling = settling;
                firm.plan.steps.clear();
                // A finished save would limit a free firm to expansion.
                firm.review_plan(&factuals, Some(&market));
                let kind = step_kind(firm.plan.active().expect("a goal"));
                if settling { settling_kinds.insert(kind) } else { free_kinds.insert(kind) };
            }
        }
        assert!(settling_kinds.iter().all(|kind| matches!(kind, 0 | 2 | 4 | 6)), "{settling_kinds:?}");
        assert!(free_kinds.iter().any(|kind| !matches!(kind, 0 | 2 | 4 | 6)), "{free_kinds:?}");
        // A save drawn while settling is the settling save.
        assert!(settling_kinds.contains(&0));
    }

    #[test]
    fn draw_research_only_for_a_leaning_firm_with_a_target_and_never_while_settling() {
        use crate::game::personality::{step_kind, Personality};
        use crate::game::tech::Technology;
        let draws = |personality: Personality, settling: bool, with_tech: bool| -> (usize, f64) {
            let mut market = Market::new(7);
            market.currencies.push(1);
            market.set_amv(INPUT, 1.0);
            market.set_amv(OUTPUT, 1.0);
            let mut research = 0;
            let mut budget = 0.0;
            for _ in 0..300 {
                let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
                factuals.config.firm.settle_save_days = 10.0;
                if with_tech {
                    let process = firm.production_line[0].process;
                    factuals.processes.get_mut(&process).expect("process").categories = vec!["test".into()];
                    let tech = Technology::new(7, "tech 7", 10.0, &["test"]);
                    factuals.tech_tree.insert_techs(std::collections::BTreeMap::from([(7, tech)])).expect("tree");
                }
                firm.personality = personality;
                firm.settling = settling;
                firm.profit_avg = Some(50.0);
                firm.plan.steps.clear();
                firm.review_plan(&factuals, Some(&market));
                if step_kind(firm.plan.active().expect("a goal")) == 10 {
                    research += 1;
                    budget = firm.research_budget;
                }
            }
            (research, budget)
        };
        let keen = Personality { aggression: 1.0, novelty: 1.0 };
        let (count, budget) = draws(keen, false, true);
        assert!(count > 0, "a keen firm draws research now and then");
        assert!(count < 150, "research stays rare beside the floored goals: {count}");
        near(budget, 10.0);
        // Never while settling, with nothing to research, or with no lean.
        assert_eq!(draws(keen, true, true).0, 0);
        assert_eq!(draws(keen, false, false).0, 0);
        assert_eq!(draws(Personality { aggression: -1.0, novelty: -1.0 }, false, true).0, 0);
    }

    #[test]
    fn count_calm_days_without_chronic_input_shortages_whether_or_not_starving() {
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.settle_calm_days = 3;
        // A firm that cannot fund a run starves, and still counts calm days.
        firm.property.remove(&INPUT);
        let mut market = Market::new(1);
        market.currencies.push(1);
        for _ in 0..3 {
            firm.planning(&factuals, Some(&market));
        }
        assert!(firm.starve_days > 0);
        assert_eq!(firm.calm_days, 3);
        // A chronic input shortage starts the count over.
        firm.chronic.insert(0, vec![INPUT]);
        firm.planning(&factuals, Some(&market));
        assert_eq!(firm.calm_days, 0);
    }

    #[test]
    fn settle_in_only_when_old_calm_earning_selling_and_funded() {
        let ready = || {
            let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
            firm.age = 30;
            firm.calm_days = 10;
            firm.margins = vec![1.0, 2.0];
            firm.settling = true;
            (firm, factuals)
        };
        let (firm, factuals) = ready();
        assert!(firm.settled(None, &factuals));
        let (mut firm, factuals) = ready();
        firm.age = 29;
        assert!(!firm.settled(None, &factuals));
        let (mut firm, factuals) = ready();
        firm.calm_days = 9;
        assert!(!firm.settled(None, &factuals));
        let (mut firm, factuals) = ready();
        firm.margins = vec![-1.0, 0.5];
        assert!(!firm.settled(None, &factuals));
        let (mut firm, factuals) = ready();
        firm.margins.clear();
        assert!(!firm.settled(None, &factuals));
        // Sold trend under the share of the made trend.
        let (mut firm, factuals) = ready();
        firm.property.insert(OUTPUT, FirmPRow { sold_trend: Some(1.0), made_trend: Some(10.0), ..FirmPRow::new() });
        assert!(!firm.settled(None, &factuals));
        // Coin short of the reserve and the fund.
        let (mut firm, factuals) = ready();
        let mut market = Market::new(1);
        market.currencies.push(1);
        market.set_amv(INPUT, 1.0);
        market.set_amv(OUTPUT, 1.0);
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.remove(&INPUT);
        firm.reserve_target = 60.0;
        firm.plan.fund = 40.0;
        assert!(firm.settled(Some(&market), &factuals));
        firm.plan.fund = 41.0;
        assert!(!firm.settled(Some(&market), &factuals));
    }

    #[test]
    fn end_settling_at_the_max_age_even_for_a_losing_firm_and_never_shield_it() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.settling = true;
        firm.margins = vec![-5.0];
        firm.age = factuals.config.firm.settle_max_days - 1;
        firm.update_settling(None, &factuals);
        assert!(firm.settling);
        firm.age += 1;
        firm.update_settling(None, &factuals);
        assert!(!firm.settling);
        // A settling firm that cannot fund a run still starves to death.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.remove(&INPUT);
        firm.settling = true;
        let mut market = Market::new(1);
        market.currencies.push(1);
        for _ in 0..super::STARVE_DAYS {
            firm.planning(&factuals, Some(&market));
        }
        assert!(firm.is_dead());
    }

    #[test]
    fn grow_a_line_only_with_coin_above_the_reserve_and_inputs_to_be_had() {
        // Four runs to five spend one more input a day at 1, so five days
        // need 5 coin above the reserve.
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::HorizontalIntegrate);
        let mill = factuals.processes[&1].clone();
        let purse = crate::game::pop::firm_purse(&firm, &market, &factuals);
        firm.reserve_target = purse - 5.0;
        assert!(firm.expansion_funded(&mill, 4.0, 5.0, Some(&market), &factuals));
        firm.reserve_target = purse - 4.9;
        assert!(!firm.expansion_funded(&mill, 4.0, 5.0, Some(&market), &factuals));
        // No growth always passes.
        assert!(firm.expansion_funded(&mill, 4.0, 4.0, Some(&market), &factuals));
        // An input nobody offers, makes or works blocks growth whatever the
        // coin, unless the firm already holds enough for the runs.
        firm.reserve_target = 0.0;
        let mut bare = market.clone();
        bare.goods.remove(&INPUT);
        assert!(!firm.expansion_funded(&mill, 4.0, 5.0, Some(&bare), &factuals));
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(5.0));
        assert!(firm.expansion_funded(&mill, 4.0, 5.0, Some(&bare), &factuals));
    }

    #[test]
    fn an_add_goal_does_not_grow_a_line_the_firm_cannot_fund() {
        // The add goal of the test below would plan 5, but every coin is
        // the reserve's, so the line holds at 4.
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::AddLine { process: 1 });
        firm.plan.base = 4.0;
        firm.plan.aim = 6.0;
        firm.reserve_target = 1000.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        assert!(firm.production_line[0].target.unwrap() <= 4.0 + 1e-9, "{:?}", firm.production_line[0].target);
    }

    #[test]
    fn an_add_goal_grows_its_line_and_the_day_s_steps_do_not_undo_it() {
        // Two marks hold an organic line at 4. The add goal aims at 6 and
        // steps one run from where the day started, so the line plans 5.
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::AddLine { process: 1 });
        firm.plan.base = 4.0;
        firm.plan.aim = 6.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 5.0);
        // A line whose recipe does not pay is not grown by the goal.
        let (mut firm, factuals, mut market) = goal_workshop(crate::game::personality::FirmGoal::AddLine { process: 1 });
        market.set_amv(OUTPUT, 0.1);
        firm.plan.base = 4.0;
        firm.plan.aim = 6.0;
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.planning(&factuals, Some(&market));
        assert!(firm.production_line[0].target.unwrap() <= 4.0 + 1e-9);
    }

    #[test]
    fn an_add_goal_works_the_line_with_the_best_margin() {
        let (mut firm, mut factuals, mut market) = goal_workshop(crate::game::personality::FirmGoal::Buyback);
        factuals.processes.insert(
            2,
            Process::new(2, "press", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OTHER, 2.0, true)),
        );
        market.set_amv(OTHER, 5.0);
        firm.production_line.push(ProductionLine { process: 2, target: Some(1.0), inputs: vec![], attempted: 0.0, completed: 0.0 });
        assert_eq!(firm.goal_line(&factuals, Some(&market), true), 1);
        assert_eq!(firm.goal_line(&factuals, Some(&market), false), 0);
    }

    #[test]
    fn a_drop_goal_steps_its_line_down_and_is_met_at_its_aim() {
        let (mut firm, factuals, market) = goal_workshop(crate::game::personality::FirmGoal::DropLine { process: 1 });
        firm.plan.base = 4.0;
        firm.plan.aim = 3.0;
        assert!(!firm.goal_met());
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 14.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 3.0);
        assert!(firm.goal_met());
    }

    #[test]
    fn a_save_goal_funds_only_from_coin_above_the_reserve() {
        // Fifteen days of a cost of 2 is 30, at a pace of 30/40 a day; 1.5
        // times that is 1.125. Coin of 60 over a reserve of 50 has room.
        let (mut firm, _, market) = goal_workshop(crate::game::personality::FirmGoal::SaveFor { days: 15.0 });
        firm.costs = vec![2.0];
        firm.reserve_target = 50.0;
        firm.property.insert(1, FirmPRow::new().with_quantity(60.0));
        firm.fund_goal(Some(&market));
        near(firm.plan.fund, 1.125);
        // Under the reserve nothing is added.
        firm.property.insert(1, FirmPRow::new().with_quantity(40.0));
        firm.fund_goal(Some(&market));
        near(firm.plan.fund, 1.125);
        // The fund is never more than the coin held.
        firm.property.insert(1, FirmPRow::new().with_quantity(0.5));
        firm.fund_goal(Some(&market));
        near(firm.plan.fund, 0.5);
    }

    #[test]
    fn a_goal_half_way_and_half_behind_pace_is_dropped_at_its_check_in() {
        // A save of 30 over 40 days expects 15 by day 20. A fund of 5 is
        // more than 50% behind, so a new goal is drawn and the clock resets.
        let (mut firm, factuals, _) = goal_workshop(crate::game::personality::FirmGoal::SaveFor { days: 15.0 });
        firm.costs = vec![2.0];
        firm.plan.elapsed = 19;
        firm.plan.check_in = 1;
        firm.plan.fund = 5.0;
        firm.review_plan(&factuals, None);
        assert_eq!(firm.plan.elapsed, 0);
        // A fund of 10 is on pace, so the goal is kept.
        let (mut firm, factuals, _) = goal_workshop(crate::game::personality::FirmGoal::SaveFor { days: 15.0 });
        firm.costs = vec![2.0];
        firm.plan.elapsed = 19;
        firm.plan.check_in = 1;
        firm.plan.fund = 10.0;
        firm.review_plan(&factuals, None);
        assert_eq!(firm.plan.elapsed, 20);
    }

    #[test]
    fn reduce_cost_is_met_when_return_on_cost_rises_and_cuts_its_bid_once() {
        let (mut firm, _, mut market) = goal_workshop(crate::game::personality::FirmGoal::ReduceCost { process: 1, input: INPUT });
        market.set_amv(INPUT, 2.0);
        firm.costs = vec![10.0];
        firm.budget.sold_value = 10.0;
        firm.start_goal(&Factuals::new(), Some(&market));
        near(firm.plan.base, 1.0);
        near(firm.deal.bid_abs[&INPUT], 1.94);
        assert!(!firm.goal_met());
        // The deal layer moves the bid after; the goal does not reset it.
        firm.deal.bid_abs.insert(INPUT, 2.1);
        firm.execute_plan(&Factuals::new(), Some(&market));
        near(firm.deal.bid_abs[&INPUT], 2.1);
        // Sales of 11 on the same cost lift return on cost 10%.
        firm.budget.sold_value = 11.0;
        assert!(firm.goal_met());
    }

    #[test]
    fn a_price_goal_is_met_only_on_a_sale_near_its_aim() {
        let (mut firm, _, market) = goal_workshop(crate::game::personality::FirmGoal::PriceTarget { good: OUTPUT, target: 2.0 });
        firm.start_goal(&Factuals::new(), Some(&market));
        near(firm.plan.aim, 2.1);
        near(firm.deal.ask_abs[&OUTPUT], 2.1);
        // The ask is at the aim, but nothing sold.
        assert!(!firm.goal_met());
        firm.property.insert(OUTPUT, FirmPRow { sold: 3.0, ..FirmPRow::new() });
        assert!(firm.goal_met());
        // A sale after the ask fell well under the aim does not count.
        firm.deal.ask_abs.insert(OUTPUT, 1.5);
        assert!(!firm.goal_met());
    }

    #[test]
    fn a_sales_goal_keeps_the_stock_reserve_and_eases_the_ask_once() {
        let (mut firm, _, market) = goal_workshop(crate::game::personality::FirmGoal::SalesTarget { good: OUTPUT, per_day: 10.0 });
        firm.property.insert(OUTPUT, FirmPRow { quantity: 8.0, reserve: 5.0, ..FirmPRow::new() });
        firm.start_goal(&Factuals::new(), Some(&market));
        near(firm.deal.ask_abs[&OUTPUT], 0.95);
        firm.deal.ask_abs.insert(OUTPUT, 1.2);
        for _ in 0..3 {
            firm.execute_plan(&Factuals::new(), Some(&market));
        }
        near(firm.property[&OUTPUT].reserve, 5.0);
        near(firm.deal.ask_abs[&OUTPUT], 1.2);
    }

    #[test]
    fn cost_the_planned_runs_at_market_prices() {
        // Four runs of the mill spend 3 input each at a price of 2: 24. With
        // no target the line plans what it attempted, at least the floor.
        let (mut firm, factuals) = workshop(2.0, 3.0, Some(4.0));
        let mut market = Market::new(1);
        market.set_amv(INPUT, 2.0);
        near(firm.planned_input_cost(&factuals, &market, 1.0), 24.0);
        firm.production_line[0].target = None;
        firm.production_line[0].attempted = 0.5;
        near(firm.planned_input_cost(&factuals, &market, 1.0), 6.0);
    }

    fn orders(firm: &mut Firm, factuals: &Factuals, days: usize) -> Vec<f64> {
        (0..days)
            .map(|_| {
                firm.plan_batches(factuals, None);
                firm.batch_runs[&0]
            })
            .collect()
    }

    #[test]
    fn a_quarter_run_plan_runs_one_whole_run_every_four_days() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.25));
        let runs = orders(&mut firm, &factuals, 8);
        assert_eq!(runs, vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        // Whole runs are ordered, and the line shops and runs the order.
        firm.batch_runs.insert(0, 1.0);
        near(firm.run_target(0).unwrap(), 1.0);
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(1.0));
        firm.produce(&factuals, None);
        near(firm.production_line[0].attempted, 1.0);
        near(firm.production_line[0].completed, 1.0);
    }

    #[test]
    fn a_resting_day_orders_no_run() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.25));
        firm.batch_runs.insert(0, 0.0);
        assert!(firm.is_resting(0));
        firm.produce(&factuals, None);
        near(firm.production_line[0].attempted, 0.0);
        near(firm.property[&INPUT].quantity, 1.0);
    }

    #[test]
    fn a_plan_too_small_for_a_run_a_span_makes_a_part_of_one() {
        // A tenth of a run a day is 0.4 of a run over the 4 day span.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.1));
        let runs = orders(&mut firm, &factuals, 4);
        near(runs[3], 0.4);
        assert!(runs[..3].iter().all(|&runs| runs == 0.0));
        near(firm.batch_tally[&0], 0.0);
    }

    #[test]
    fn a_rotting_good_runs_a_batch_every_day() {
        // At 10% rot a day the span is one day, so the quarter run plan makes
        // a quarter of a run daily and nothing sits for four days to rot.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        let rotting = Good {
            id: OUTPUT,
            name: "out".into(),
            class: None,
            decay_rate: 0.1,
            wear_rate: 0.0,
            decay_result: std::collections::HashMap::new(),
            mass: 1.0,
            volume: 1.0,
            tags: std::collections::HashSet::new(),
            categories: vec![],
        };
        factuals.goods.insert(OUTPUT, rotting);
        let runs = orders(&mut firm, &factuals, 3);
        for runs in runs {
            near(runs, 0.25);
        }
    }

    #[test]
    fn a_line_needing_an_input_that_rots_in_a_day_runs_its_part_every_day() {
        // Labor rots in a day, so it cannot be saved up for a batch: the
        // quarter run plan orders no batch and runs a quarter of a run daily
        // on what the firm can get.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        let labor = Good {
            id: INPUT,
            name: "labor".into(),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: std::collections::HashMap::new(),
            mass: 0.0,
            volume: 0.0,
            tags: std::collections::HashSet::new(),
            categories: vec![],
        };
        factuals.goods.insert(INPUT, labor);
        assert!(crate::game::firm::needs_daily_input(&factuals.processes[&1], &factuals));
        for _ in 0..3 {
            firm.plan_batches(&factuals, None);
            assert!(firm.batch_runs.get(&0).is_none());
            assert!(!firm.is_resting(0));
            near(firm.run_target(0).unwrap(), 0.25);
        }
        // An input that keeps still batches.
        factuals.goods.get_mut(&INPUT).unwrap().decay_rate = 0.5;
        assert!(!crate::game::firm::needs_daily_input(&factuals.processes[&1], &factuals));
        firm.plan_batches(&factuals, None);
        assert!(firm.batch_runs.contains_key(&0));
    }

    /// Makes the workshop's input rot in a day, as labor does.
    fn rot_input(factuals: &mut Factuals) {
        let labor = Good {
            id: INPUT,
            name: "labor".into(),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: std::collections::HashMap::new(),
            mass: 0.0,
            volume: 0.0,
            tags: std::collections::HashSet::new(),
            categories: vec![],
        };
        factuals.goods.insert(INPUT, labor);
    }

    #[test]
    fn carry_what_a_daily_line_missed_into_tomorrow_s_order() {
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        rot_input(&mut factuals);
        // Ordered a quarter run and finished none: tomorrow's order is the
        // quarter plus the quarter missed.
        ran(&mut firm, 0.25, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 0.25);
        near(firm.run_target(0).unwrap(), 0.5);
        assert!(!firm.is_resting(0));
        // It finished only part of that order: the part left carries.
        ran(&mut firm, 0.5, 0.3, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 0.2);
        near(firm.run_target(0).unwrap(), 0.45);
        // A line that finished its order carries nothing and has no order.
        ran(&mut firm, 0.45, 0.45, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        assert!(firm.catch_up.is_empty());
        assert!(firm.batch_runs.get(&0).is_none());
        near(firm.run_target(0).unwrap(), 0.25);
    }

    #[test]
    fn hold_the_backlog_of_a_daily_line_to_its_cap_and_mark_it_chronic() {
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        rot_input(&mut factuals);
        // Three runs missed against a quarter a day: the backlog holds 7 days,
        // 1.75, and one day's order adds 2.5 days, 0.625.
        ran(&mut firm, 3.0, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 1.75);
        near(firm.catch_up_order[&0], 0.625);
        near(firm.run_target(0).unwrap(), 0.875);
        // At its cap the line is chronically short of its input.
        assert_eq!(firm.chronic[&0], vec![INPUT]);
        assert!(firm.chronic_inputs().contains(&INPUT));
        // It finished the order: the backlog falls by the catch-up, still over
        // half the cap, so the mark stays.
        ran(&mut firm, 0.875, 0.875, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 1.125);
        assert!(firm.chronic.contains_key(&0));
        // Under half the cap the mark clears.
        ran(&mut firm, 0.875, 0.875, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        near(firm.catch_up[&0], 0.5);
        assert!(firm.chronic.is_empty());
        // A backlog of 0 days keeps none.
        factuals.config.firm.backlog_days = 0.0;
        ran(&mut firm, 3.0, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        assert!(firm.catch_up.is_empty());
        assert!(firm.chronic.is_empty());
        near(firm.run_target(0).unwrap(), 0.25);
    }

    #[test]
    fn idle_a_daily_line_whose_stock_covers_sales_and_carry_nothing() {
        // Ten loaves against sales of one a day is over the four-day span, so
        // the day's order is 0 and the missed run is not made up.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        rot_input(&mut factuals);
        let mut row = FirmPRow::new().with_quantity(10.0);
        row.sold_avg = Some(1.0);
        firm.property.insert(OUTPUT, row);
        ran(&mut firm, 0.25, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        assert!(firm.is_resting(0));
        near(firm.run_target(0).unwrap(), 0.0);
        assert!(firm.catch_up.is_empty());
        // Once the stock falls under the cover, the line runs again.
        firm.property.get_mut(&OUTPUT).unwrap().quantity = 3.0;
        ran(&mut firm, 0.0, 0.0, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, None);
        assert!(!firm.is_resting(0));
        near(firm.run_target(0).unwrap(), 0.25);
        // A short output runs past the cover, and carries.
        firm.property.get_mut(&OUTPUT).unwrap().quantity = 10.0;
        let mut market = Market::new(1);
        let mut short = MarketGood::new();
        short.short_days = 1;
        market.goods.insert(OUTPUT, short);
        ran(&mut firm, 0.25, 0.1, 0.0, 0.0, 0.0);
        firm.plan_batches(&factuals, Some(&market));
        near(firm.run_target(0).unwrap(), 0.4);
    }

    #[test]
    fn a_stock_past_the_span_of_sales_holds_the_batch() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.25));
        let mut row = FirmPRow::new().with_quantity(10.0);
        row.sold_avg = Some(1.0);
        firm.property.insert(OUTPUT, row);
        let runs = orders(&mut firm, &factuals, 6);
        assert!(runs.iter().all(|&runs| runs == 0.0));
        // The tally waits, held at 2.
        near(firm.batch_tally[&0], 1.5);
        firm.property.get_mut(&OUTPUT).unwrap().quantity = 3.0;
        firm.plan_batches(&factuals, None);
        near(firm.batch_runs[&0], 1.0);
    }

    #[test]
    fn a_short_output_runs_its_batch_past_the_stock_cover() {
        // The same stock of 10 against sales of 1 a day holds the batch,
        // until buyers want more than is offered.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.25));
        let mut row = FirmPRow::new().with_quantity(10.0);
        row.sold_avg = Some(1.0);
        firm.property.insert(OUTPUT, row);
        orders(&mut firm, &factuals, 6);
        let mut market = Market::new(1);
        let mut short = MarketGood::new();
        short.short_days = 1;
        market.goods.insert(OUTPUT, short);
        firm.plan_batches(&factuals, Some(&market));
        near(firm.batch_runs[&0], 1.0);
        // Once offers cover the bids, the cover test holds it again.
        market.goods.get_mut(&OUTPUT).unwrap().short_days = 0;
        firm.plan_batches(&factuals, Some(&market));
        near(firm.batch_runs[&0], 0.0);
    }

    #[test]
    fn a_short_first_output_holds_its_size_on_a_day_without_marks() {
        // Nothing made or sold halves a plan with no short, as in
        // a_day_a_batch_line_idles_counts_toward_no_drop.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.5));
        let mut market = Market::new(1);
        let mut short = MarketGood::new();
        short.short_days = 3;
        market.goods.insert(OUTPUT, short);
        assert!(super::output_short(&factuals.processes[&1], Some(&market)));
        firm.planning(&factuals, Some(&market));
        assert!(firm.production_line[0].target.unwrap() >= 0.5 - 1e-9, "{:?}", firm.production_line[0].target);
        market.goods.get_mut(&OUTPUT).unwrap().short_days = 0;
        assert!(!super::output_short(&factuals.processes[&1], Some(&market)));
    }

    #[test]
    fn count_the_days_a_firm_neither_makes_nor_sells_its_output() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(1.0));
        assert!(firm.supplies(&factuals, OUTPUT, 2));
        firm.record_keeping(&factuals);
        assert_eq!(firm.quiet_days[&OUTPUT], 1);
        assert!(firm.supplies(&factuals, OUTPUT, 2));
        firm.record_keeping(&factuals);
        assert_eq!(firm.quiet_days[&OUTPUT], 2);
        assert!(!firm.supplies(&factuals, OUTPUT, 2));
        // A sale starts the count over.
        firm.property.insert(OUTPUT, FirmPRow::new());
        firm.property.get_mut(&OUTPUT).unwrap().sold = 1.0;
        firm.record_keeping(&factuals);
        assert_eq!(firm.quiet_days[&OUTPUT], 0);
        assert!(firm.supplies(&factuals, OUTPUT, 2));
        assert!(!firm.supplies(&factuals, INPUT, 2));
    }

    #[test]
    fn a_recipe_worth_more_than_its_inputs_pays() {
        // Two output at 1 against one input at 1.5 clears; at 2.5 it does not.
        let (_, factuals) = workshop(2.0, 1.0, Some(1.0));
        let mut market = Market::new(1);
        market.set_amv(OUTPUT, 1.0);
        market.set_amv(INPUT, 1.5);
        assert!(super::recipe_pays(&factuals.processes[&1], Some(&market), &factuals));
        market.set_amv(INPUT, 2.5);
        assert!(!super::recipe_pays(&factuals.processes[&1], Some(&market), &factuals));
    }

    #[test]
    fn a_line_at_a_run_or_more_does_not_batch() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(1.0));
        firm.plan_batches(&factuals, None);
        assert!(firm.batch_runs.is_empty());
        near(firm.run_target(0).unwrap(), 1.0);
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.25));
        factuals.config.firm.batch_days = 0.0;
        firm.plan_batches(&factuals, None);
        assert!(firm.batch_runs.is_empty());
    }

    #[test]
    fn a_day_a_batch_line_idles_counts_toward_no_drop() {
        // Nothing sold or made, which earns no mark and would halve the plan
        // on a day the line was meant to run. A resting day holds it.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.5));
        firm.batch_runs.insert(0, 0.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 0.5);
        assert!(!firm.is_dead());
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.5));
        firm.planning(&factuals, None);
        assert!(firm.production_line[0].target.unwrap() < 0.5);
    }

    #[test]
    fn three_marks_add_one_and_two_marks_hold() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 5.0);
        assert!(!firm.is_dead());

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 0.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 0.5, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.4, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0);
    }

    #[test]
    fn hold_each_line_to_recent_sales() {
        // Three marks would make 5, but sales average 4 a day. With a tenth
        // of headroom that is 4.4 units, 2.2 runs of 2.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 2.2);

        // A line with no target takes the demand target.
        let (mut firm, factuals) = workshop(2.0, 1.0, None);
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), ..FirmPRow::new() });
        firm.production_line.push(line(None));
        firm.planning(&factuals, None);
        near(firm.production_line[1].target.unwrap(), 2.2);
    }

    #[test]
    fn a_profitable_firm_with_a_short_good_plans_past_its_sales() {
        // Sales of 4 would hold the line to 2.2 runs, but buyers sought more than
        // was offered and sales beat the inputs, so three marks make 5.
        let mut market = Market::new(1);
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.goods.insert(OUTPUT, MarketGood::new());
        market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
        market.goods.get_mut(&OUTPUT).expect("row").sought = 10.0;
        market.currencies.push(1);
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), sold: 4.0, ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 5.0);

        // Sales that do not cover the inputs and the owner wage keep the hold.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), sold: 4.0, ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.budget.wage = 1.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 2.2);

        // Sales of 8 miss the inputs and wage of 11, but the day's runs are
        // worth 14, so the short good still frees the line. Two marks hold 4.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), sold: 4.0, ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 14.0, 8.0);
        firm.budget.wage = 1.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 4.0);
    }

    #[test]
    fn unsold_stock_comes_off_the_demand_target() {
        // Sales of 4 with a tenth of headroom want 4.4 units. The three
        // units still held all come off: 1.4 units, 0.7 runs of 2.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.min_line_target = 0.0;
        let stock = FirmPRow { sold_avg: Some(4.0), quantity: 3.0, ..FirmPRow::new() };
        firm.property.insert(OUTPUT, stock.clone());
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 0.7);
        // Spread over three days, the stock takes 1 off: 1.7 runs.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.min_line_target = 0.0;
        factuals.config.firm.unsold_stock_days = 3.0;
        firm.property.insert(OUTPUT, stock);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 1.7);
    }

    #[test]
    fn a_decaying_output_keeps_a_buffer_of_sales() {
        // The output loses a tenth a day, so at the default keep share it
        // holds one day of sales: 4 units. The 3 held are 1 short of that,
        // so the line makes 4.4 plus 1, 2.7 runs of 2.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.min_line_target = 0.0;
        let rots = Good {
            id: OUTPUT,
            name: "bread".into(),
            class: None,
            decay_rate: 0.1,
            wear_rate: 0.0,
            decay_result: std::collections::HashMap::new(),
            mass: 1.0,
            volume: 1.0,
            tags: std::collections::HashSet::new(),
            categories: vec![],
        };
        factuals.goods.insert(OUTPUT, rots);
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(4.0), quantity: 3.0, ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 2.7);
    }

    #[test]
    fn buffer_days_follow_the_decay_rate() {
        near(buffer_days(0.1, 0.9, 7.0), 1.0);
        // Slower rot keeps more days, up to the cap.
        assert!(buffer_days(0.02, 0.9, 7.0) > 5.0);
        near(buffer_days(0.001, 0.9, 7.0), 7.0);
        near(buffer_days(0.0, 0.9, 7.0), 7.0);
        // A good gone by night, or a keep share of 1, holds none.
        near(buffer_days(1.0, 0.9, 7.0), 0.0);
        near(buffer_days(0.1, 1.0, 7.0), 0.0);
    }

    #[test]
    fn hold_runs_to_what_the_purse_buys_after_the_wage() {
        // Three marks make 5. Five coins less one day of a 2 coin wage
        // leave 3, and each run needs one input at a price of 1.
        let mut market = Market::new(1);
        market.currencies.push(1);
        // The input is on offer, so growth can buy it, see [`Firm::expansion_funded`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.remove(&INPUT);
        firm.property.insert(1, FirmPRow::new().with_quantity(5.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 15.0);
        firm.budget.wage = 2.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 3.0);

        // With no wage kept back the five coins buy all five runs.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.wage_reserve_days = 0.0;
        firm.property.remove(&INPUT);
        firm.property.insert(1, FirmPRow::new().with_quantity(5.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 15.0);
        firm.budget.wage = 2.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 5.0);
    }

    #[test]
    fn grow_only_after_selling_what_it_makes() {
        // Three marks would make 5. Sales averaging half of output hold 4;
        // sales of nine tenths of output let the line grow.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(
            OUTPUT,
            FirmPRow { sold_trend: Some(4.0), made_trend: Some(8.0), ..FirmPRow::new() },
        );
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, None);
        // Poor sell-through alone holds; shrink needs zero marks too.
        near(firm.production_line[0].target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.property.insert(
            OUTPUT,
            FirmPRow { sold_trend: Some(7.2), made_trend: Some(8.0), ..FirmPRow::new() },
        );
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 5.0);
    }

    #[test]
    fn a_falling_output_price_holds_a_firm_that_would_grow() {
        // Steady sales would grow. A falling output price holds instead.
        let mut market = Market::new(1);
        market.goods.insert(OUTPUT, MarketGood { price_trend: -0.02, ..MarketGood::new() });
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        let process = factuals.get_process(firm.production_line[0].process).unwrap().clone();
        firm.property.insert(
            OUTPUT,
            FirmPRow { sold_trend: Some(7.2), made_trend: Some(8.0), ..FirmPRow::new() },
        );
        firm.review_strategy(7, 14.0, 3, 4.0, &process, Some(&market), &factuals);
        assert_eq!(firm.strategy.mode, super::StrategyMode::Hold);
        near(firm.strategy.lines[0].target_runs, 4.0);
    }

    /// A workshop whose output sells at `price` against an input of 1, with
    /// sales trailing output and `unmet` units a day of lasting unmet demand.
    fn pushing(price: f64, unmet: f64) -> (Firm, Factuals, Market) {
        let mut market = Market::new(1);
        market.set_amv(INPUT, 1.0);
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.set_amv(OUTPUT, price);
        market.goods.insert(OUTPUT, MarketGood::new());
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        // The push is off by default, so these tests turn it on.
        factuals.config.firm.margin_push_max = 0.15;
        firm.property.insert(
            OUTPUT,
            FirmPRow { sold_trend: Some(4.0), made_trend: Some(8.0), ..FirmPRow::new() },
        );
        firm.unmet_trend = Some(unmet);
        (firm, factuals, market)
    }

    fn review(firm: &mut Firm, factuals: &Factuals, market: &Market) {
        let process = factuals.get_process(firm.production_line[0].process).unwrap().clone();
        firm.review_strategy(7, 14.0, 3, 4.0, &process, Some(market), factuals);
    }

    #[test]
    fn push_a_big_margin_line_with_lasting_unmet_demand_though_its_sales_trail() {
        // A run of 2 sells for 20 against an input of 1: a margin of 1900%,
        // past the 200% the push asks for.
        // Unmet demand of 3 a day is 1.5 runs of 2, so the push is 0.05 a
        // run, 0.075, and the line grows from 4 to 4.3 although it sold only
        // half of what it made.
        let (mut firm, factuals, market) = pushing(10.0, 3.0);
        review(&mut firm, &factuals, &market);
        assert_eq!(firm.strategy.mode, super::StrategyMode::Grow);
        near(firm.strategy.lines[0].target_runs, 4.3);
        assert!(firm.strategy.pushed);
        assert_eq!((firm.strategy.reviews, firm.strategy.pushes), (1, 1));
        // Without the push the same firm holds.
        let (mut firm, mut factuals, market) = pushing(10.0, 3.0);
        factuals.config.firm.margin_push_max = 0.0;
        review(&mut firm, &factuals, &market);
        assert_eq!(firm.strategy.mode, super::StrategyMode::Hold);
        near(firm.strategy.lines[0].target_runs, 4.0);
        assert!(!firm.strategy.pushed);
        assert_eq!((firm.strategy.reviews, firm.strategy.pushes), (1, 0));
    }

    #[test]
    fn leave_the_push_off_until_it_is_switched_on() {
        // The default `firm.margin_push_max` is 0: a line that would be pushed
        // with the push on gets nothing.
        let (firm, mut factuals, market) = pushing(10.0, 100.0);
        let process = factuals.get_process(1).unwrap().clone();
        near(firm.margin_push(&process, Some(&market), &factuals), 0.15);
        factuals.config.firm.margin_push_max = crate::game::config::FIRM_MARGIN_PUSH_MAX;
        near(crate::game::config::FIRM_MARGIN_PUSH_MAX, 0.0);
        near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        near(crate::game::config::FirmConfig::default().margin_push_max, 0.0);
    }

    #[test]
    fn hold_the_push_to_its_most_and_to_the_margin_and_the_unmet_trend() {
        // A trend of 100 would add 2.5 a run of weight, but the push stops at 0.15.
        let (firm, factuals, market) = pushing(10.0, 100.0);
        let process = factuals.get_process(1).unwrap().clone();
        near(firm.margin_push(&process, Some(&market), &factuals), 0.15);
        // No market gives nothing to price a margin with.
        near(firm.margin_push(&process, None, &factuals), 0.0);
        // A run worth 1.6 against 1 of input is a margin of 60%, under 200%.
        let (firm, factuals, market) = pushing(0.8, 3.0);
        near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        // Unmet demand of 1 a day is half a run, which is not lasting.
        let (firm, factuals, market) = pushing(10.0, 1.0);
        near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        // A falling output price is a glut, not a shortage.
        let (firm, factuals, mut market) = pushing(10.0, 3.0);
        market.goods.get_mut(&OUTPUT).unwrap().price_trend = -0.02;
        near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        // Each knob turns it off alone.
        for off in [|cfg: &mut Factuals| cfg.config.firm.margin_push_weight = 0.0, |cfg: &mut Factuals| cfg.config.firm.margin_push_max = 0.0] {
            let (firm, mut factuals, market) = pushing(10.0, 3.0);
            off(&mut factuals);
            near(firm.margin_push(&process, Some(&market), &factuals), 0.0);
        }
    }

    #[test]
    fn keep_a_pushed_line_off_its_demand_cap_and_its_loss_step_down() {
        // The firm sold little, so demand would pull its target back down.
        // The push grows it instead, and a day with no profit does not
        // take a run off it.
        let (mut firm, factuals, mut market) = pushing(10.0, 3.0);
        market.currencies.push(1);
        market.goods.get_mut(&OUTPUT).unwrap().sought = 30.0;
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        assert!(firm.strategy.pushed);
        near(firm.production_line[0].target.unwrap(), 4.6);
        // The same day with the push off is cut to what it sold.
        let (mut firm, mut factuals, mut market) = pushing(10.0, 3.0);
        factuals.config.firm.margin_push_max = 0.0;
        market.currencies.push(1);
        market.goods.get_mut(&OUTPUT).unwrap().sought = 30.0;
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        assert!(!firm.strategy.pushed);
        assert!(firm.production_line[0].target.unwrap() <= 4.0 + 1e-9);
    }

    #[test]
    fn grow_into_a_shortage_only_when_it_lasts() {
        // A short good frees the line, but one day's unmet demand of 3 moves
        // a trend of 0 to 3/7, under the 2 units a run makes, so it holds 4.
        let mut market = Market::new(1);
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.currencies.push(1);
        market.goods.insert(OUTPUT, MarketGood::new());
        market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
        market.goods.get_mut(&OUTPUT).expect("row").sought = 3.0;
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.unmet_trend = Some(0.0);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        near(firm.unmet_trend.unwrap(), 3.0 / 7.0);
        near(firm.production_line[0].target.unwrap(), 4.0);

        // Unmet demand that has averaged 3 a day grows the line.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.unmet_trend = Some(3.0);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 5.0);

        // Runs that have been making 4 each, not the recipe's 2, need 4
        // unmet a day, so the same 3 holds 4.
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        firm.unmet_trend = Some(3.0);
        firm.yields.insert(0, 4.0);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 4.0);
    }

    #[test]
    fn grow_only_with_coin_for_the_runway() {
        // Five runs need 5 input a day at a price of 1, plus a 1 coin wage:
        // 6 a day, 60 for ten days. 50 coins hold 4 runs; 70 grow to 5.
        let mut market = Market::new(1);
        market.currencies.push(1);
        // The input is on offer, so growth can buy it, see [`Firm::expansion_funded`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.set_amv(INPUT, 1.0);
        for (coin, runs) in [(50.0, 4.0), (70.0, 5.0)] {
            let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
            factuals.config.firm.growth_runway_days = 10.0;
            firm.property.remove(&INPUT);
            firm.property.insert(1, FirmPRow::new().with_quantity(coin));
            lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 4.0, 10.5, 10.5);
            firm.budget.wage = 1.0;
            firm.planning(&factuals, Some(&market));
            near(firm.production_line[0].target.unwrap(), runs);
        }
    }

    #[test]
    fn a_losing_firm_gives_up_a_run_unless_its_good_is_short() {
        // Three marks make 5, but sales of 10.5 do not cover inputs of 10
        // and a wage of 1, and buyers had enough, so the line drops to 4.
        let mut market = Market::new(1);
        market.currencies.push(1);
        // The input is on offer, so growth can buy it, see [`Firm::expansion_funded`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        market.goods.insert(OUTPUT, MarketGood::new());
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.budget.wage = 1.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 4.0);

        // A short good keeps the run.
        market.goods.get_mut(&OUTPUT).expect("row").short_days = 1;
        market.goods.get_mut(&OUTPUT).expect("row").sought = 10.0;
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(1, FirmPRow::new().with_quantity(100.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.5);
        firm.budget.wage = 1.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 5.0);
    }

    #[test]
    fn a_step_is_one_run_from_one_up_and_proportional_under_it() {
        // Above one run a step is 1. Under one a step up doubles the line and
        // a step down halves it, never under the minimum target.
        near(run_step(3.0, true), 1.0);
        near(run_step(3.0, false), 1.0);
        near(run_step(0.5, true), 0.5);
        near(run_step(0.5, false), 0.25);
        near(run_step(0.06, false), 0.05);
        near(run_step(0.0, true), 0.05);
    }

    #[test]
    fn a_short_good_keeps_a_firm_at_its_starting_size() {
        // Nothing sold, so the line would idle to the minimum. With the
        // output short on the market it holds at the founding target of 3.
        let mut market = Market::new(1);
        let mut row = MarketGood::new();
        row.short_days = 5;
        market.goods.insert(OUTPUT, row);
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.05));
        factuals.config.firm.found_target = 3.0;
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        ran(&mut firm, 0.05, 0.05, 0.1, 0.1, 0.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 3.0);
        // Not short, the same firm keeps the small plan.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(0.05));
        factuals.config.firm.found_target = 3.0;
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        ran(&mut firm, 0.05, 0.05, 0.1, 0.1, 0.0);
        firm.planning(&factuals, Some(&Market::new(1)));
        near(firm.production_line[0].target.unwrap(), FIRM_MIN_LINE_TARGET);
    }

    #[test]
    fn a_demand_under_one_run_plans_a_fraction() {
        // Sales of 1 with a tenth of headroom want 1.1 units, and a run
        // makes 4, so the line plans 0.275 runs, not the one it ran.
        let (mut firm, factuals) = workshop(4.0, 1.0, Some(1.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(1.0), ..FirmPRow::new() });
        ran(&mut firm, 1.0, 1.0, 2.0, 4.4, 4.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 0.275);
    }

    #[test]
    fn a_firm_that_funds_its_fraction_of_a_run_lives() {
        // A run takes 4 of the input. A firm planning a quarter run needs 1
        // and holds the coin for 1.5, so it lives. The same coin cannot pay
        // for the 4 a whole run takes, so a firm planning 2 runs dies.
        let mut market = Market::new(1);
        market.currencies.push(1);
        let price = market.price(INPUT);
        for (target, lives) in [(0.25, true), (2.0, false)] {
            let (mut firm, factuals) = workshop(2.0, 4.0, Some(target));
            firm.property.remove(&INPUT);
            firm.property.insert(1, FirmPRow::new().with_quantity(price * 1.5));
            // A firm that cannot fund a run dies after [`super::STARVE_DAYS`] such days.
            for _ in 0..super::STARVE_DAYS {
                firm.planning(&factuals, Some(&market));
            }
            assert_eq!(!firm.is_dead(), lives, "target {target}");
        }
    }

    #[test]
    fn keep_one_line_running_when_nothing_sells() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), FIRM_MIN_LINE_TARGET);

        // A firm-wide minimum of one run keeps that many.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.config.firm.min_line_target = 1.0;
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 1.0);

        // Another line still working lets the first one idle.
        let (mut firm, mut factuals) = workshop(2.0, 1.0, Some(4.0));
        factuals.processes.insert(
            2,
            Process::new(2, "kiln", 0).with_output(ProcessOutput::new(OTHER, 1.0, false)),
        );
        firm.property.insert(OUTPUT, FirmPRow { sold_avg: Some(0.0), ..FirmPRow::new() });
        firm.production_line.push(ProductionLine { process: 2, ..line(Some(3.0)) });
        ran(&mut firm, 4.0, 4.0, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 0.0);
        near(firm.production_line[1].target.unwrap(), 3.0);
    }

    #[test]
    fn average_sales_over_the_window() {
        let factuals = Factuals::new();
        let mut firm = Firm::new(1, "mill".into());
        firm.property.insert(OUTPUT, FirmPRow { sold: 6.0, ..FirmPRow::new() });
        firm.record_keeping(&factuals);
        near(firm.property[&OUTPUT].sold_avg.unwrap(), 6.0);
        firm.property.get_mut(&OUTPUT).unwrap().sold = 0.0;
        firm.record_keeping(&factuals);
        // One third of the way from 6 to 0.
        near(firm.property[&OUTPUT].sold_avg.unwrap(), 4.0);
    }

    #[test]
    fn no_marks_step_down_and_stop_at_the_least_target() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        ran(&mut firm, 4.0, 0.0, 0.0, 0.0, 0.0);
        firm.planning(&factuals, None);
        // No marks shrink the line to [`FIRM_SHRINK_AIM`] of its runs.
        near(firm.production_line[0].target.unwrap(), 4.0 * FIRM_SHRINK_AIM);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(1.0));
        ran(&mut firm, 1.0, 0.0, 0.0, 0.0, 0.0);
        firm.planning(&factuals, None);
        // A line may plan under one run, so one run shrinks too.
        near(firm.production_line[0].target.unwrap(), FIRM_SHRINK_AIM);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(0.0));
        ran(&mut firm, 0.0, 0.0, 0.0, 0.0, 0.0);
        firm.planning(&factuals, None);
        // An idle firm keeps its first line at the least target.
        near(firm.production_line[0].target.unwrap(), FIRM_MIN_LINE_TARGET);
    }

    #[test]
    fn a_near_finish_counts_and_a_short_one_does_not() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 3.6, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 5.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 3.5, 10.0, 10.5, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0);
    }

    #[test]
    fn a_sale_has_to_clear_the_higher_bar() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 4.0, 10.0, 8.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 5.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 4.0, 10.0, 7.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 12.0, 13.0, 12.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 5.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 12.0, 13.0, 11.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 0.0, 0.0, 0.0, 5.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0 * FIRM_SHRINK_AIM);
    }

    #[test]
    fn an_open_line_plans_from_the_ask() {
        let (mut firm, factuals) = workshop(2.0, 1.0, None);
        lasting(&mut firm);
        ran(&mut firm, 1.0, 1.0, 1.0, 2.0, 0.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 1.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, None);
        lasting(&mut firm);
        ran(&mut firm, 2.0, 2.0, 1.0, 2.0, 3.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 3.0);
    }

    #[test]
    fn run_all_its_land_when_capital_is_all_a_line_needs() {
        // Rent land holds 2 land a run. 7 land is 3.5 runs, whatever the day
        // sold, while buyers want more than it makes, and a mill that also spends input is planned as before.
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 2.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(7.0));
        firm.production_line.push(line(Some(1.0)));
        ran(&mut firm, 1.0, 1.0, 0.0, 2.0, 0.0);
        // Buyers seek far more than the land makes. With no unmet demand a
        // capital line holds where it is, see [`Firm::planning`].
        let mut market = Market::new(1);
        market.goods.insert(OUTPUT, MarketGood { sought: 100.0, ..MarketGood::new() });
        firm.planning(&factuals, Some(&market));
        // Current was 1. A 2.5 gap closes a tenth, at least 1, so it steps to 2.
        near(firm.production_line[0].target.unwrap(), 2.0);
        let (mill, factuals) = workshop(2.0, 1.0, Some(4.0));
        assert_eq!(mill.capital_runs(&factuals.processes[&1]), None);
    }

    #[test]
    fn plan_land_runs_at_what_kept_land_yields() {
        // Unkept land yields 0.25, and upkeep listed on the line adds 3
        // shares, so a kept run yields 1. Buyers sought 5, so 5 of the 7
        // land run, not the 20 unkept runs 5 would take.
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 1.0, true, InputType::Capital, false))
                .with_input(
                    ProcessInput::new(INPUT, 0.5, true, InputType::Destroyed, true)
                        .with_optional(crate::game::process::InputEffect::Output(3.0)),
                )
                .with_output(ProcessOutput::new(OUTPUT, 0.25, false)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(7.0));
        firm.production_line.push(ProductionLine { inputs: vec![INPUT], ..line(Some(1.0)) });
        let mut market = Market::new(1);
        let mut row = MarketGood::new();
        row.sought = 5.0;
        market.goods.insert(OUTPUT, row);
        market.set_amv(OUTPUT, 1.0);
        market.set_amv(INPUT, 0.1);
        // The upkeep is on offer. An optional input nobody offers holds the
        // aim to one run past what is offered, see [`Firm::planning`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        firm.planning(&factuals, Some(&market));
        // Current was 1, aim 5. A tenth of the gap is under 1, so it steps 1.
        near(firm.production_line[0].target.unwrap(), 2.0);
        // Upkeep that costs more than it adds is not counted. Aim is the 7
        // land. Current is now 2, and a gap over half the aim ramps at
        // `firm.gap_step_fast`, a quarter of the 5 gap, so it steps to 3.25.
        market.set_amv(INPUT, 10.0);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 2.0 + 5.0 * factuals.config.firm.gap_step_fast);
    }

    #[test]
    fn hold_back_the_land_buyers_did_not_seek() {
        // Buyers sought 5 land use, so the land runs 2.5 times for 5 of it,
        // and the rest of the 7 land is held back.
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 2.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(7.0));
        firm.production_line.push(line(Some(1.0)));
        let mut market = Market::new(1);
        let mut row = MarketGood::new();
        row.sought = 5.0;
        market.goods.insert(OUTPUT, row);
        firm.planning(&factuals, Some(&market));
        // Current was 1, aim 2.5. It steps 1.
        near(firm.production_line[0].target.unwrap(), 2.0);
        // Half that share offers half as much. Aim is 1.25, so it steps down.
        factuals.config.firm.rent_offer_share = 0.5;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 1.25);
        // A share of 0 sets no limit. Aim is the 3.5 land. Current is 1.25,
        // so it steps 1.
        factuals.config.firm.rent_offer_share = 0.0;
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 2.25);
    }

    #[test]
    fn plan_land_from_what_a_run_made() {
        // A run is listed to make 2 land use, but runs have been making 1,
        // so 2 runs offer the 2 buyers sought.
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 2.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(7.0));
        firm.production_line.push(line(Some(1.0)));
        firm.yields.insert(0, 1.0);
        let mut market = Market::new(1);
        let mut row = MarketGood::new();
        row.sought = 2.0;
        market.goods.insert(OUTPUT, row);
        firm.planning(&factuals, Some(&market));
        near(firm.production_line[0].target.unwrap(), 2.0);
    }

    #[test]
    fn a_run_moves_the_yield_toward_what_it_made() {
        // Each run makes 2. The first day sets the yield, and a later day
        // moves a window's share of the way from a yield of 1.
        let mut factuals = Factuals::new();
        factuals.config.firm.demand_window_days = 4.0;
        factuals.processes.insert(
            1,
            Process::new(1, "rent land", 0)
                .with_input(ProcessInput::new(OTHER, 2.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "landowner".into());
        firm.property
            .insert(OTHER, FirmPRow::new().with_quantity(8.0));
        firm.production_line.push(line(Some(2.0)));
        firm.produce(&factuals, None);
        near(firm.yields[&0], 2.0);
        firm.yields.insert(0, 1.0);
        firm.produce(&factuals, None);
        near(firm.yields[&0], 1.25);
    }

    #[test]
    fn one_mark_holds() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 0.0, 10.0, 10.0, 10.0);
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0);
    }

    #[test]
    fn a_worn_tool_still_funds_the_run_and_a_missing_one_does_not() {
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(0, 5.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(9, 1.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.property
            .insert(INPUT, FirmPRow::new().with_quantity(1.0));
        firm.property
            .insert(9, FirmPRow::new().with_quantity(0.5));
        firm.production_line.push(line(Some(3.0)));
        firm.planning(&factuals, None);
        assert!(!firm.is_dead());
        // With no unmet demand Strategy shrinks to [`FIRM_SHRINK_AIM`] of 3,
        // and a run step down is more than that gap, so it lands on 2.85.
        near(firm.production_line[0].target.unwrap(), 3.0 * FIRM_SHRINK_AIM);

        let mut broke = Firm::new(2, "broke".into());
        broke.property
            .insert(INPUT, FirmPRow::new().with_quantity(1.0));
        broke.production_line.push(line(Some(3.0)));
        for _ in 0..super::STARVE_DAYS {
            broke.planning(&factuals, None);
        }
        assert!(broke.is_dead());
        near(broke.production_line[0].target.unwrap(), 3.0);
    }

    #[test]
    fn a_tool_worn_to_a_trace_is_bought_again_while_the_purse_covers_it() {
        // A tool worn to a trace has a gap just under one step, so no whole tool fits it.
        // With coin, the firm buys a whole tool and lives. Without coin, it dies
        // once its grace runs out.
        let mut market = Market::new(1);
        market.currencies.push(1);
        let tool_price = market.price(9);
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_input(ProcessInput::new(9, 1.0, true, InputType::Capital, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let traced = |coin: f64| {
            let mut firm = Firm::new(1, "mill".into());
            firm.property.insert(INPUT, FirmPRow::new().with_quantity(1.0));
            firm.property.insert(9, FirmPRow::new().with_quantity(1e-12));
            firm.property.insert(1, FirmPRow::new().with_quantity(coin));
            firm.production_line.push(line(Some(1.0)));
            firm
        };
        let mut paid = traced(tool_price * 2.0);
        paid.planning(&factuals, Some(&market));
        assert!(!paid.is_dead());

        let mut broke = traced(tool_price * 0.5);
        // It dies after failing to fund a run [`super::STARVE_DAYS`] days in a row.
        for _ in 0..super::STARVE_DAYS {
            broke.planning(&factuals, Some(&market));
        }
        assert!(broke.is_dead());
    }

    #[test]
    fn coins_fund_one_run_and_a_short_purse_does_not() {
        let mut market = Market::new(1);
        market.currencies.push(1);
        // The input is on offer, so growth can buy it, see [`Firm::expansion_funded`].
        market.goods.insert(INPUT, MarketGood { offered: 100.0, ..MarketGood::new() });
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(2.0));
        firm.property.remove(&INPUT);
        firm.property
            .insert(1, FirmPRow::new().with_quantity(10.0));
        lasting(&mut firm);
        ran(&mut firm, 2.0, 2.0, 1.0, 2.0, 2.0);
        firm.planning(&factuals, Some(&market));
        assert!(!firm.is_dead());
        near(firm.production_line[0].target.unwrap(), 3.0);

        let (mut firm, factuals) = workshop(2.0, 1.0, Some(2.0));
        firm.property.remove(&INPUT);
        firm.property
            .insert(1, FirmPRow::new().with_quantity(0.4));
        // It dies after failing to fund a run [`super::STARVE_DAYS`] days in a row.
        for _ in 0..super::STARVE_DAYS {
            firm.planning(&factuals, Some(&market));
        }
        assert!(firm.is_dead());
        near(firm.production_line[0].target.unwrap(), 2.0);
    }

    #[test]
    fn a_dead_firm_and_a_missing_process_keep_their_targets() {
        let (mut firm, factuals) = workshop(2.0, 1.0, Some(4.0));
        lasting(&mut firm);
        ran(&mut firm, 4.0, 4.0, 1.0, 2.0, 2.0);
        firm.dead = true;
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 4.0);
        assert!(firm.is_dead());

        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(7.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.dead = false;
        firm.planning(&factuals, None);
        near(firm.production_line[0].target.unwrap(), 5.0);
        near(firm.production_line[1].target.unwrap(), 7.0);

        let mut idle = Firm::new(2, "idle".into());
        idle.production_line.push(ProductionLine {
            process: 99,
            target: Some(3.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        idle.planning(&factuals, None);
        near(idle.production_line[0].target.unwrap(), 3.0);
        assert!(!idle.is_dead());

        let mut empty = Firm::new(3, "empty".into());
        empty.planning(&factuals, None);
        assert!(empty.production_line.is_empty());
        assert!(!empty.is_dead());
    }

    #[test]
    fn no_stock_and_no_market_is_dead() {
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.production_line.push(line(Some(4.0)));
        // A firm dies after it fails to fund a run [`super::STARVE_DAYS`] days in a row.
        for _ in 0..super::STARVE_DAYS {
            firm.planning(&factuals, None);
        }
        assert!(firm.is_dead());
        near(firm.production_line[0].target.unwrap(), 4.0);
    }
}

#[cfg(test)]
pub(crate) mod lines_should {
    use std::collections::{HashMap, HashSet};

    use super::{Firm, FirmPRow, ProductionLine};
    use crate::game::factuals::Factuals;
    use crate::game::good::Good;
    use crate::game::market::Market;
    use crate::game::pop::{can_fund_one, purchase_cost};
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};

    pub(crate) const COIN: usize = 1;
    pub(crate) const GRAIN: usize = 2;
    pub(crate) const FLOUR: usize = 3;
    pub(crate) const BREAD: usize = 4;
    pub(crate) const MILL: usize = 5;
    pub(crate) const BAKE: usize = 6;
    const KILN: usize = 7;
    const CLAY: usize = 8;
    const BRICK: usize = 9;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn good(id: usize) -> Good {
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

    /// # Step
    ///
    /// An industrial process that turns one `input` into one `output`.
    pub(crate) fn step(id: usize, name: &str, input: usize, output: usize) -> Process {
        let mut process = Process::new(id, name, 0)
            .with_input(ProcessInput::new(input, 1.0, true, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(output, 1.0, true));
        process.process_tags.push(ProcessTag::Industrial);
        process
    }

    /// # Line
    ///
    /// A production line running `process` at `target` runs.
    pub(crate) fn line(process: usize, target: f64) -> ProductionLine {
        ProductionLine {
            process,
            target: Some(target),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        }
    }

    /// # Mill And Bakery
    ///
    /// A firm whose bakery line, listed first, bakes two loaves from two
    /// flour, and whose mill line grinds two flour from two grain. It holds
    /// 5 grain, no flour and no coin. Grain costs 1, flour 3 and bread 3.5
    /// on a market whose principal is the coin. Returns the firm, the
    /// factuals and the market.
    pub(crate) fn mill_and_bakery() -> (Firm, Factuals, Market) {
        let mut factuals = Factuals::new();
        for id in [COIN, GRAIN, FLOUR, BREAD] {
            factuals.goods.insert(id, good(id));
        }
        factuals.processes.insert(MILL, step(MILL, "mill", GRAIN, FLOUR));
        factuals.processes.insert(BAKE, step(BAKE, "bake", FLOUR, BREAD));
        let mut firm = Firm::new(1, "mill and bakery".into());
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(5.0));
        firm.production_line.push(line(BAKE, 2.0));
        firm.production_line.push(line(MILL, 2.0));
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        market.set_amv(GRAIN, 1.0);
        market.set_amv(FLOUR, 3.0);
        market.set_amv(BREAD, 3.5);
        (firm, factuals, market)
    }

    #[test]
    fn step_a_line_up_faster_when_its_part_of_the_gap_is_large() {
        let (firm, factuals, mut market) = mill_and_bakery();
        let bake = factuals.processes[&BAKE].clone();
        assert_eq!(firm.gap_ratio(0, &bake, Some(&market), &factuals), 0.0);
        let slow = firm.ramp_step(0, &bake, Some(&market), &factuals);
        near(slow, super::FIRM_GAP_STEP);
        // A gap of 4 loaves a day against 2 runs of 1 is twice the output.
        let mut row = crate::game::market::MarketGood::new();
        row.unmet = 4.0;
        row.makers = 1;
        market.goods.insert(BREAD, row);
        near(firm.gap_ratio(0, &bake, Some(&market), &factuals), 2.0);
        near(firm.ramp_step(0, &bake, Some(&market), &factuals), factuals.config.firm.gap_step_fast);
        // Shared with a second maker, the ratio halves.
        market.goods.get_mut(&BREAD).unwrap().makers = 2;
        near(firm.gap_ratio(0, &bake, Some(&market), &factuals), 1.0);
    }

    #[test]
    fn run_a_supplier_line_before_the_line_that_spends_its_output() {
        let (firm, factuals, _) = mill_and_bakery();
        assert_eq!(firm.line_order(&factuals), vec![1, 0]);
        // Lines that feed each other in a loop keep their own order.
        let mut looped = factuals.clone();
        looped.processes.insert(MILL, step(MILL, "mill", BREAD, FLOUR));
        assert_eq!(firm.line_order(&looped), vec![0, 1]);
    }

    #[test]
    fn bake_with_todays_flour_and_buy_none_of_it() {
        let (mut firm, factuals, market) = mill_and_bakery();
        // The mill's two flour cover the bakery, so its runs cost nothing
        // to buy and it can run with no flour on hand and no coin.
        near(firm.own_supply(&factuals)[&FLOUR], 2.0);
        near(purchase_cost(&firm, &factuals.processes[&BAKE], &market, &factuals, 2.0), 0.0);
        assert!(can_fund_one(&firm, &factuals.processes[&BAKE], Some(&market), &factuals, 1.0));
        firm.produce(&factuals, Some(&market));
        near(firm.property[&BREAD].quantity, 2.0);
        near(firm.property[&FLOUR].quantity, 0.0);
        near(firm.property[&GRAIN].quantity, 3.0);
        near(firm.production_line[0].completed, 2.0);
        near(firm.production_line[1].completed, 2.0);
    }

    #[test]
    fn leave_stock_free_to_sell_when_a_line_makes_the_input_today() {
        // Two flour in stock are not held for the bakery, since the mill
        // makes its two, so the firm still offers some of that stock.
        let (mut firm, factuals, _) = mill_and_bakery();
        firm.property.insert(FLOUR, FirmPRow::new().with_quantity(2.0));
        let offers = firm.post_sale_offers(&factuals);
        assert!(offers.iter().any(|offer| offer.good == FLOUR && offer.amount > 0.0), "{offers:?}");
        near(firm.property[&FLOUR].reserve, 0.0);
    }

    #[test]
    fn count_own_use_as_neither_a_cost_nor_a_sale() {
        let (mut firm, factuals, market) = mill_and_bakery();
        // Only the grain is bought: two runs at 1. Three days of it need 6
        // grain past the 5 held; the flour is the mill's own.
        near(firm.planned_input_cost(&factuals, &market, 1.0), 2.0);
        near(firm.input_reserve(&factuals, &market, 1.0, 3.0), 1.0);
        firm.produce(&factuals, Some(&market));
        near(firm.budget.input_cost, 2.0);
        near(firm.budget.internal_value, 6.0);
        near(firm.budget.output_value, 7.0);
        // Selling the bread for 7 clears the grain's 2. Costing the flour
        // too would be a loss of 1.
        firm.budget.sold_value = 7.0;
        assert!(firm.made_a_profit());
    }

    #[test]
    fn drop_a_later_line_that_stays_idle() {
        let (mut firm, mut factuals, _) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 2;
        factuals.goods.insert(CLAY, good(CLAY));
        factuals.goods.insert(BRICK, good(BRICK));
        factuals.processes.insert(KILN, step(KILN, "kiln", CLAY, BRICK));
        // The mill leads, the kiln has no clay, and the bakery holds flour.
        firm.production_line = vec![line(MILL, 2.0), line(KILN, 2.0), line(BAKE, 3.0)];
        firm.property.insert(FLOUR, FirmPRow::new().with_quantity(10.0));
        firm.yields = HashMap::from([(0, 1.0), (1, 2.0), (2, 5.0)]);
        firm.planning(&factuals, None);
        assert_eq!(firm.production_line.len(), 3);
        assert_eq!(firm.line_idle_days.get(&KILN), Some(&1));
        firm.planning(&factuals, None);
        let processes: Vec<usize> = firm.production_line.iter().map(|line| line.process).collect();
        assert_eq!(processes, vec![MILL, BAKE]);
        assert!(!firm.is_dead());
        // The kiln's counts went with it. The bakery, held at its least
        // target with nothing sold, keeps counting idle days of its own.
        assert!(!firm.line_idle_days.contains_key(&KILN));
        assert_eq!(firm.yields, HashMap::from([(0, 1.0), (1, 5.0)]));
    }

    #[test]
    fn drop_a_later_line_whose_goods_were_made_but_not_sold() {
        // The mill leads. The bakery's loaves, worth over 10 at market, are
        // made and left unsold, and its flour is the mill's own. Its share of
        // the wage is 5, so it does not pay. It is neither idle nor short of
        // funds, so only the loss counts.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 2;
        firm.production_line = vec![line(MILL, 6.0), line(BAKE, 6.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.yields = HashMap::from([(0, 1.0), (1, 1.0)]);
        for day in 1..=2 {
            firm.budget = super::FirmBudget::default();
            firm.budget.wage = 10.0;
            firm.produce(&factuals, Some(&market));
            let book = firm.line_books[&BAKE];
            assert!(book.made_value > 10.0 && book.bought == 0.0, "{book:?}");
            firm.planning(&factuals, Some(&market));
            if day == 1 {
                assert_eq!(firm.production_line.len(), 2);
                assert_eq!(firm.line_loss_days.get(&BAKE), Some(&1));
                assert!(firm.line_idle_days.is_empty());
            }
        }
        let processes: Vec<usize> = firm.production_line.iter().map(|line| line.process).collect();
        assert_eq!(processes, vec![MILL]);
        assert_eq!((firm.lines_dropped_loss, firm.lines_dropped_idle), (1, 0));
        assert_eq!(firm.yields, HashMap::from([(0, 1.0)]));
        assert!(!firm.is_dead());
        assert_eq!(firm.line_log.len(), 1);
        assert_eq!(firm.line_log[0].kind, super::LineEventKind::DroppedLoss);
    }

    /// The unsold bakery of
    /// [`drop_a_later_line_whose_goods_were_made_but_not_sold`] on a market
    /// whose bread row lists `makers` firms making bread, with
    /// `firm.line_drop_days` at 2, run for `days` days. Returns the firm.
    fn unsold_bakery(makers: u32, hold_days: u32, days: u32) -> Firm {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 2;
        factuals.config.firm.last_supplier_hold_days = hold_days;
        factuals.config.firm.last_supplier_burn_share = 0.10;
        firm.production_line = vec![line(MILL, 6.0), line(BAKE, 6.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(500.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.yields = HashMap::from([(0, 1.0), (1, 1.0)]);
        let row = crate::game::market::MarketGood { makers, firm_production: 100.0, ..crate::game::market::MarketGood::new() };
        market.goods.insert(BREAD, row);
        for _ in 0..days {
            firm.budget = super::FirmBudget::default();
            firm.budget.wage = 10.0;
            firm.produce(&factuals, Some(&market));
            firm.planning(&factuals, Some(&market));
        }
        firm
    }

    #[test]
    fn hold_the_last_supplier_at_the_least_target_instead_of_dropping_it() {
        // The bakery reaches its loss count on day 2, but no other firm
        // makes bread, so it steps down to the least target and stays.
        let firm = unsold_bakery(1, 90, 2);
        assert_eq!(firm.production_line.len(), 2);
        near(firm.production_line[1].target.unwrap(), crate::game::config::FIRM_MIN_TARGET);
        let held = firm.held_lines[&BAKE];
        assert_eq!(held.days, 1);
        // Its share of the wage, 5, went unpaid by sales.
        near(held.burned, 5.0);
        assert_eq!(firm.lines_dropped_loss, 0);
    }

    #[test]
    fn drop_a_held_line_once_it_burns_its_share_of_the_purse() {
        // Losing 5 a day against a burn limit of a tenth of a purse near
        // 100, it is held no more than two days and then dropped.
        let firm = unsold_bakery(1, 90, 12);
        let processes: Vec<usize> = firm.production_line.iter().map(|line| line.process).collect();
        assert_eq!(processes, vec![MILL]);
        // At the least target with nothing sold it also counts as idle.
        assert_eq!(firm.lines_dropped_loss + firm.lines_dropped_idle, 1);
        assert!(firm.held_lines.is_empty());
    }

    #[test]
    fn drop_a_losing_line_another_firm_also_supplies_or_with_holding_off() {
        // Another firm makes bread and made more of it than this one did.
        let shared = unsold_bakery(2, 90, 2);
        assert_eq!(shared.production_line.len(), 1);
        assert!(shared.held_lines.is_empty());
        // A hold of 0 days drops the last supplier as any other line.
        let off = unsold_bakery(1, 0, 2);
        assert_eq!(off.production_line.len(), 1);
    }

    #[test]
    fn release_a_resting_held_line_at_the_hold_limit() {
        // The bakery is held from day 2, as in
        // [`hold_the_last_supplier_at_the_least_target_instead_of_dropping_it`].
        // It then rests between batch runs every day, with no wage charged.
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 2;
        factuals.config.firm.last_supplier_hold_days = 5;
        factuals.config.firm.last_supplier_burn_share = 1.0;
        firm.production_line = vec![line(MILL, 6.0), line(BAKE, 6.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(500.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.yields = HashMap::from([(0, 1.0), (1, 1.0)]);
        let row = crate::game::market::MarketGood { makers: 1, firm_production: 100.0, ..crate::game::market::MarketGood::new() };
        market.goods.insert(BREAD, row);
        for _ in 0..2 {
            firm.budget = super::FirmBudget::default();
            firm.budget.wage = 10.0;
            firm.produce(&factuals, Some(&market));
            firm.planning(&factuals, Some(&market));
        }
        assert_eq!(firm.held_lines[&BAKE].days, 1);
        let mut days = 1;
        for _ in 0..10 {
            firm.batch_runs.insert(1, 0.0);
            assert!(firm.is_resting(1));
            firm.budget = super::FirmBudget::default();
            firm.planning(&factuals, Some(&market));
            if !firm.held_lines.contains_key(&BAKE) {
                break;
            }
            days += 1;
            assert_eq!(firm.held_lines[&BAKE].days, days);
        }
        // Held on 5 days in all, then dropped on the next resting day.
        assert_eq!(days, 5);
        let processes: Vec<usize> = firm.production_line.iter().map(|line| line.process).collect();
        assert_eq!(processes, vec![MILL]);
        assert_eq!(firm.lines_dropped_loss + firm.lines_dropped_idle, 1);
    }

    #[test]
    fn give_up_a_run_and_hold_stock_back_when_the_good_sells_below_cost() {
        // Bread at 2.5 is worth less than the 3 of flour a run spends.
        let (mut firm, factuals, mut market) = mill_and_bakery();
        market.set_amv(BREAD, 2.5);
        firm.production_line = vec![line(MILL, 6.0), line(BAKE, 6.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        let mut bread = FirmPRow::new().with_quantity(40.0);
        bread.sold_avg = Some(3.0);
        firm.property.insert(BREAD, bread);
        firm.planning(&factuals, Some(&market));
        assert!(firm.below_cost.contains(&BREAD));
        assert!(firm.production_line[1].target.unwrap() < 6.0);
        // It offers a day of its sales, 3, not a share of its 40 loaves.
        let offers = firm.post_sale_offers(&factuals);
        let bread = offers.iter().find(|offer| offer.good == BREAD).unwrap();
        near(bread.amount, 3.0);
        // A short good is not held back.
        let (mut firm, factuals, mut market) = mill_and_bakery();
        market.set_amv(BREAD, 2.5);
        market.goods.entry(BREAD).or_default().short_days = 3;
        firm.production_line = vec![line(MILL, 6.0), line(BAKE, 6.0)];
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.planning(&factuals, Some(&market));
        assert!(!firm.below_cost.contains(&BREAD));
    }

    #[test]
    fn keep_a_later_line_whose_goods_were_sold() {
        // The same bakery sells its six loaves at 3.5, so it earns 21 against
        // its share of the wage of 5 and stays.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 1;
        firm.production_line = vec![line(MILL, 6.0), line(BAKE, 6.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.budget.wage = 10.0;
        firm.produce(&factuals, Some(&market));
        firm.property.get_mut(&BREAD).unwrap().sold = 6.0;
        firm.planning(&factuals, Some(&market));
        assert_eq!(firm.production_line.len(), 2);
        assert_eq!(firm.lines_dropped_loss, 0);
    }

    #[test]
    fn count_goods_a_later_line_used_as_the_suppliers_revenue() {
        // The mill's six flour go to the bakery and none is sold, so the
        // mill earns their market value, 18, through own use. That beats
        // its grain and its share of the wage.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 1;
        firm.production_line = vec![line(BAKE, 6.0), line(MILL, 6.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.budget.wage = 4.0;
        firm.produce(&factuals, Some(&market));
        let book = firm.line_books[&MILL];
        near(book.internal, 18.0);
        near(book.bought, 6.0);
        firm.planning(&factuals, Some(&market));
        assert_eq!(firm.production_line.len(), 2);
        assert_eq!(firm.lines_dropped_loss, 0);
    }

    #[test]
    fn hold_the_first_lines_next_run_before_a_later_line_is_funded() {
        // Grain costs 1 and the purse holds 3, with no grain in stock. The
        // first line, the mill, wants 2 runs and takes 2 of the purse. The
        // later kiln line wants 4 runs but has only the 1 left.
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.config.firm.wage_reserve_days = 0.0;
        factuals.goods.insert(CLAY, good(CLAY));
        factuals.goods.insert(BRICK, good(BRICK));
        factuals.processes.insert(KILN, step(KILN, "kiln", CLAY, BRICK));
        market.set_amv(CLAY, 1.0);
        firm.property.clear();
        firm.property.insert(COIN, FirmPRow::new().with_quantity(3.0));
        firm.production_line = vec![line(MILL, 2.0), line(KILN, 4.0)];
        near(firm.first_line_cost(&factuals, &market), 2.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line[0].target.unwrap(), 2.0);
        near(firm.production_line[1].target.unwrap(), 1.0);
        // A purse of 1 cannot fund both: the first line keeps what it can.
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1.0));
        firm.production_line[0].target = Some(2.0);
        firm.production_line[1].target = Some(4.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line[0].target.unwrap(), 1.0);
        near(firm.production_line[1].target.unwrap(), 0.0);
    }

    #[test]
    fn track_what_the_firm_sought_and_did_not_get() {
        let (mut firm, _, _) = mill_and_bakery();
        firm.day_sought.insert(FLOUR, 10.0);
        firm.day_bought.insert(FLOUR, 2.0);
        firm.note_input_gap(4.0);
        near(firm.input_shortfall(FLOUR), 0.8);
        near(firm.input_gap_units(FLOUR), 8.0);
        // A day with no bid moves the smoothed figures a quarter toward 0.
        firm.day_sought.clear();
        firm.day_bought.clear();
        firm.note_input_gap(4.0);
        near(firm.input_gap.get(&FLOUR).unwrap().0, 7.5);
        near(firm.input_gap_units(FLOUR), 6.0);
        // A good never sought has no shortfall.
        near(firm.input_shortfall(GRAIN), 0.0);
        near(firm.input_gap_units(GRAIN), 0.0);
    }

    #[test]
    fn grow_a_supplier_line_toward_what_the_lines_after_it_spend() {
        // The bakery leads at 6 runs and spends 6 flour a day, but the mill
        // behind it, which has sold nothing, runs 2. It steps up toward 6.
        let (mut firm, factuals, _) = mill_and_bakery();
        firm.production_line = vec![line(BAKE, 6.0), line(MILL, 2.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.planning(&factuals, None);
        let mill = firm.production_line[1].target.unwrap();
        assert!(mill > 2.0 && mill <= 6.0, "{mill}");
    }

    #[test]
    fn grow_a_first_supplier_line_toward_what_the_lines_after_it_spend() {
        // The mill leads at 2 runs, the bakery spends 6 flour a day, so the
        // first line steps up too instead of waiting on sales marks.
        let (mut firm, factuals, _) = mill_and_bakery();
        firm.production_line = vec![line(MILL, 2.0), line(BAKE, 6.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.planning(&factuals, None);
        let mill = firm.production_line[0].target.unwrap();
        assert!(mill > 2.0 && mill <= 6.0, "{mill}");
    }

    /// A mill and a kiln that both spend grain, two runs each, with `grain`
    /// on hand and plenty of coin. Returns the firm, the factuals and the
    /// market.
    fn mill_and_kiln(grain: f64) -> (Firm, Factuals, Market) {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.goods.insert(BRICK, good(BRICK));
        factuals.processes.insert(KILN, step(KILN, "kiln", GRAIN, BRICK));
        market.set_amv(BRICK, 3.0);
        firm.production_line = vec![line(MILL, 2.0), line(KILN, 2.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(grain));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        (firm, factuals, market)
    }

    #[test]
    fn split_a_short_shared_input_evenly_between_the_lines() {
        // Both lines need 2 grain and only 2 is on hand, so each runs 1,
        // not the first line 2 and the second none.
        let (mut firm, factuals, market) = mill_and_kiln(2.0);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line[0].completed, 1.0);
        near(firm.production_line[1].completed, 1.0);
        near(firm.property[&FLOUR].quantity, 1.0);
        near(firm.property[&BRICK].quantity, 1.0);
        // With all 4 on hand both run in full.
        let (mut firm, factuals, market) = mill_and_kiln(4.0);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line[0].completed, 2.0);
        near(firm.production_line[1].completed, 2.0);
    }

    const WOOD_TOOL: usize = 10;
    const IRON_TOOL: usize = 11;

    /// # Tooled Mill
    ///
    /// The mill of [`mill_and_bakery`] alone at 2 runs, with a required
    /// tool slot of wood or iron tools, one a run, and grain and coin to
    /// spare. Wood is the slot's current good. Returns the firm, the
    /// factuals and the market.
    fn tooled_mill() -> (Firm, Factuals, Market) {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        for id in [WOOD_TOOL, IRON_TOOL] {
            factuals.goods.insert(id, good(id));
            market.set_amv(id, 1.0);
        }
        let tools = ProcessInput::new(WOOD_TOOL, 1.0, false, InputType::Capital, false)
            .with_bucket(vec![WOOD_TOOL, IRON_TOOL]);
        factuals.processes.insert(MILL, step(MILL, "mill", GRAIN, FLOUR).with_input(tools));
        firm.production_line = vec![line(MILL, 2.0)];
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        (firm, factuals, market)
    }

    #[test]
    fn seek_only_the_current_member_of_a_bucket_and_count_the_others_held() {
        use rand::SeedableRng;
        // With no tool the gap is two wood tools, and none of it lands on iron.
        let (mut firm, factuals, market) = tooled_mill();
        firm.reserve_inputs(&factuals);
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let book = firm.market_day(&market, &factuals, &mut Vec::new(), &mut Vec::new(), &mut [], &mut [], &mut rng);
        near(book.sought.get(&WOOD_TOOL).copied().unwrap_or(0.0), 2.0);
        assert!(!book.sought.contains_key(&IRON_TOOL), "{:?}", book.sought);
        // The firm's own input gap, read by its makers' demand, is on wood alone.
        near(firm.day_sought.get(&WOOD_TOOL).copied().unwrap_or(0.0), 2.0);
        assert!(!firm.day_sought.contains_key(&IRON_TOOL), "{:?}", firm.day_sought);
        firm.note_input_gap(1.0);
        near(firm.input_gap_units(WOOD_TOOL), 2.0);
        near(firm.input_gap_units(IRON_TOOL), 0.0);
        // Two iron tools held cover the slot, so no tool is sought, and the
        // mill runs both runs on them.
        let (mut firm, factuals, market) = tooled_mill();
        firm.property.insert(IRON_TOOL, FirmPRow::new().with_quantity(2.0));
        firm.reserve_inputs(&factuals);
        near(firm.property[&IRON_TOOL].reserve, 2.0);
        let book = firm.market_day(&market, &factuals, &mut Vec::new(), &mut Vec::new(), &mut [], &mut [], &mut rng);
        near(book.sought.get(&WOOD_TOOL).copied().unwrap_or(0.0), 0.0);
        assert!(!book.sought.contains_key(&IRON_TOOL), "{:?}", book.sought);
        firm.produce(&factuals, Some(&market));
        near(firm.production_line[0].completed, 2.0);
        near(firm.property[&IRON_TOOL].used, 2.0);
    }

    #[test]
    fn count_every_member_held_for_a_required_bucket_slot() {
        // Two iron tools held cover the mill's tool slot though wood is its
        // current good, so nothing is bought, funded or missing for them.
        let (mut firm, factuals, market) = tooled_mill();
        let mill = factuals.processes[&MILL].clone();
        assert!(!super::inputs_obtainable(&mill, 2.0, Some(&firm), &market, None, &factuals));
        near(purchase_cost(&firm, &mill, &market, &factuals, 2.0), 2.0);
        firm.property.insert(IRON_TOOL, FirmPRow::new().with_quantity(2.0));
        assert!(super::inputs_obtainable(&mill, 2.0, Some(&firm), &market, None, &factuals));
        near(purchase_cost(&firm, &mill, &market, &factuals, 2.0), 0.0);
        near(purchase_cost(&firm, &mill, &market, &factuals, 3.0), 1.0);
        assert!(can_fund_one(&firm, &mill, Some(&market), &factuals, 1.0));
        // With no coin the firm funds the run only because it holds the tool.
        firm.property.insert(COIN, FirmPRow::new().with_quantity(0.0));
        assert!(can_fund_one(&firm, &mill, Some(&market), &factuals, 1.0));
        assert!(can_fund_one(&firm, &mill, None, &factuals, 1.0));
        let (mut empty, _, _) = tooled_mill();
        empty.property.insert(COIN, FirmPRow::new().with_quantity(0.0));
        assert!(!can_fund_one(&empty, &mill, Some(&market), &factuals, 1.0));
        // A process of capital alone runs as many times as every member covers.
        let tools = ProcessInput::new(WOOD_TOOL, 1.0, false, InputType::Capital, false)
            .with_bucket(vec![WOOD_TOOL, IRON_TOOL]);
        let rental = Process::new(77, "rental", 0).with_input(tools).with_output(ProcessOutput::new(FLOUR, 1.0, true));
        firm.property.insert(WOOD_TOOL, FirmPRow::new().with_quantity(1.0));
        near(firm.capital_runs(&rental).expect("capital alone"), 3.0);
        assert!(firm.capital_runs(&factuals.processes[&MILL]).is_none());
    }

    #[test]
    fn keep_a_required_bucket_slot_depreciated_and_needed_by_member() {
        let (mut firm, mut factuals, _) = tooled_mill();
        for id in [WOOD_TOOL, IRON_TOOL] {
            factuals.goods.get_mut(&id).expect("tool").decay_rate = 0.1;
        }
        // Neither member is made here, and both are the slot's capital.
        assert!(firm.is_depreciated(&factuals, WOOD_TOOL));
        assert!(firm.is_depreciated(&factuals, IRON_TOOL));
        assert!(!firm.is_depreciated(&factuals, GRAIN));
        assert!(!firm.is_own_capital(&factuals, IRON_TOOL));
        // A line that makes iron tools makes them for itself, not to depreciate.
        let forge = step(88, "forge", GRAIN, IRON_TOOL);
        factuals.processes.insert(88, forge);
        firm.production_line.push(line(88, 1.0));
        assert!(!firm.is_depreciated(&factuals, IRON_TOOL));
        assert!(firm.is_own_capital(&factuals, IRON_TOOL));
        assert!(firm.is_depreciated(&factuals, WOOD_TOOL));
        // The slot's two runs fall on wood, and on iron only past the wood held.
        near(firm.capital_need(&factuals, WOOD_TOOL), 2.0);
        near(firm.capital_need(&factuals, IRON_TOOL), 2.0);
        firm.property.insert(WOOD_TOOL, FirmPRow::new().with_quantity(1.0));
        near(firm.capital_need(&factuals, IRON_TOOL), 1.0);
        firm.property.insert(WOOD_TOOL, FirmPRow::new().with_quantity(5.0));
        near(firm.capital_need(&factuals, IRON_TOOL), 0.0);
        near(firm.capital_need(&factuals, GRAIN), 0.0);
    }

    #[test]
    fn buy_the_summed_need_of_lines_that_share_an_input() {
        // Each line needs 2 grain, so the firm bids for 4, not 2.
        let (mut firm, factuals, market) = mill_and_kiln(0.0);
        use rand::SeedableRng;
        let mut seller = crate::game::pop::Pop::new(9);
        seller.property.insert(GRAIN, crate::game::pop::PopPRow::new(20.0));
        let mut pops = vec![seller];
        let mut offers = vec![crate::game::pop::SellOffer { seller: crate::game::actor::Actor::Pop(9), good: GRAIN, amount: 20.0 }];
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let book = firm.market_day(&market, &factuals, &mut offers, &mut pops, &mut [], &mut [], &mut rng);
        let sought = book.sought.get(&GRAIN).copied().unwrap_or(0.0);
        assert!(sought >= 4.0 - 1e-9, "{sought}");
        assert!(firm.property[&GRAIN].quantity >= 4.0 - 1e-9, "{:?}", firm.property[&GRAIN]);
    }

    /// The bakery at 1 run behind a mill, with 20 bread sought past what
    /// was offered, `sold` bread a day sold on average, and `makers` live
    /// firms making bread. Returns the bakery's planned target.
    fn chase_bread(sold: Option<f64>, makers: u32) -> f64 {
        let (mut firm, factuals, market) = bread_chaser(sold, makers);
        firm.planning(&factuals, Some(&market));
        firm.production_line[1].target.unwrap()
    }

    /// The bakery line of [`chase_bread`]: a mill and a bakery at 1 run
    /// with plenty of coin and grain, selling `sold` bread a day into a
    /// 20 bread gap shared by `makers` makers.
    fn bread_chaser(sold: Option<f64>, makers: u32) -> (Firm, Factuals, Market) {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.config.firm.line_chase_share = 0.5;
        firm.production_line = vec![line(MILL, 2.0), line(BAKE, 1.0)];
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(50.0));
        if let Some(sold) = sold {
            let mut bread = FirmPRow::new();
            bread.sold_avg = Some(sold);
            bread.sold_trend = Some(sold);
            bread.made_trend = Some(sold);
            firm.property.insert(BREAD, bread);
        }
        let mut bread = crate::game::market::MarketGood::new();
        bread.unmet = 20.0;
        bread.sought = 20.0;
        bread.makers = makers;
        market.goods.insert(BREAD, bread);
        market.currencies.push(COIN);
        (firm, factuals, market)
    }

    #[test]
    fn chase_the_markets_unmet_demand_only_as_far_as_the_line_sells() {
        // Half of the 20 bread gap is 10, but a line that has sold nothing
        // chases only one run's output, so it does not climb toward 10.
        let unsold = chase_bread(None, 1);
        assert!(unsold <= 1.0 + 1e-9, "{unsold}");
        // A line selling 4 bread a day chases up to 4 more, so it steps up.
        let selling = chase_bread(Some(4.0), 1);
        assert!(selling > 1.0 && selling <= 8.0, "{selling}");
    }

    #[test]
    fn split_the_chased_gap_with_the_other_makers_of_the_good() {
        // Selling 8 a day, alone it may chase 8 of its 10 share. With three
        // other bakers it chases 10 / 4 = 2.5. A day's step is at most one
        // run either way, so this reads the chase itself.
        let chased = |makers| {
            let (firm, factuals, market) = bread_chaser(Some(8.0), makers);
            firm.chase_gap(1, &factuals.processes[&BAKE], Some(&market), &factuals)
        };
        let (alone, crowded) = (chased(1), chased(4));
        assert!(crowded < alone, "{crowded} {alone}");
    }

    #[test]
    fn write_down_how_a_firm_died_and_whether_it_had_extra_lines() {
        let (mut firm, factuals, market) = mill_and_bakery();
        firm.production_line = vec![line(BAKE, 2.0)];
        firm.property.clear();
        firm.lines_added = 1;
        // It dies after failing to fund a run [`super::STARVE_DAYS`] days in a row.
        for _ in 0..super::STARVE_DAYS {
            firm.planning(&factuals, Some(&market));
        }
        assert!(firm.is_dead());
        let record = firm.death.unwrap();
        assert_eq!(record.lines, 1);
        assert_eq!(record.lines_added, 1);
        assert!(record.need > 0.0 && record.purse == 0.0, "{record:?}");
    }

    #[test]
    fn age_a_new_line_out_of_the_ramp() {
        let (mut firm, mut factuals, _) = mill_and_bakery();
        factuals.config.firm.line_ramp_days = 3;
        firm.line_age.insert(MILL, 0);
        assert!(firm.is_new_line(MILL, 3));
        assert!(!firm.is_new_line(BAKE, 3), "a line with no age is a normal one");
        firm.line_age.insert(MILL, 2);
        assert!(firm.is_new_line(MILL, 3));
        firm.line_age.insert(MILL, 3);
        assert!(!firm.is_new_line(MILL, 3));
        assert!(!firm.is_new_line(MILL, 0));
        // Planning adds a day.
        firm.line_age.insert(MILL, 0);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.planning(&factuals, None);
        assert_eq!(firm.line_age.get(&MILL), Some(&1));
    }

    #[test]
    fn take_the_new_lines_spend_and_sales_out_of_the_profit_average() {
        // The day made 10 of sales and bought 4 of inputs: a profit of 6.
        // The mill is new, bought 3 of that and sold 2 units at 3. Without
        // it the other lines cleared 6 + 3 - 6 = 3.
        let (mut firm, factuals, market) = mill_and_bakery();
        firm.line_age.insert(MILL, 0);
        firm.budget.sold_value = 10.0;
        firm.budget.input_cost = 4.0;
        firm.line_books.insert(MILL, super::LineBook { bought: 3.0, ..Default::default() });
        firm.property.insert(FLOUR, FirmPRow { sold: 2.0, ..FirmPRow::new() });
        firm.note_base_profit(&factuals, Some(&market));
        near(firm.profit_avg.unwrap(), 3.0);
        near(firm.profit_surplus(), 3.0);
        // The new line's spend today takes the same amount off the free part.
        near(firm.free_surplus(30), 0.0);
        near(firm.free_surplus(0), 3.0);
        // A loss leaves no surplus. The next day moves one window toward it.
        firm.budget.sold_value = 0.0;
        firm.line_books.clear();
        firm.property.get_mut(&FLOUR).unwrap().sold = 0.0;
        firm.note_base_profit(&factuals, Some(&market));
        let window = factuals.config.firm.growth_window_days;
        near(firm.profit_avg.unwrap(), 3.0 + (-4.0 - 3.0) / window);
    }

    #[test]
    fn hold_a_new_line_to_the_profit_surplus_and_fund_the_others_first() {
        // The bakery leads and the mill, behind it, is new. The purse is
        // ample, but the surplus is 1 coin a day: the mill's two runs of grain
        // cost 2, so it is held to one. With no surplus it is held to 0, and
        // the bakery keeps its runs either way. A mill that is not new
        // takes both runs from the purse.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_ramp_days = 30;
        firm.production_line = vec![line(BAKE, 2.0), line(MILL, 2.0)];
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(0.0));
        firm.reserve_target = 0.0;
        firm.line_age.insert(MILL, 0);
        firm.profit_avg = Some(1.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line[0].target.unwrap(), 2.0);
        near(firm.production_line[1].target.unwrap(), 1.0);
        firm.production_line[1].target = Some(2.0);
        firm.profit_avg = Some(0.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line[1].target.unwrap(), 0.0);
        firm.production_line[1].target = Some(2.0);
        firm.line_age.insert(MILL, 30);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        near(firm.production_line[1].target.unwrap(), 2.0);
    }

    #[test]
    fn give_the_new_lines_one_pool_and_leave_the_reserve() {
        // The surplus is 3 and would pay for both mill runs (cost 2), but
        // the reserve of 999 leaves 1 of the 1000 purse, so the pool is 1
        // and only one run is bought.
        let (mut firm, mut factuals, market) = mill_and_bakery();
        factuals.config.firm.line_ramp_days = 30;
        firm.production_line = vec![line(BAKE, 2.0), line(MILL, 2.0)];
        firm.property.insert(COIN, FirmPRow::new().with_quantity(1000.0));
        firm.property.insert(GRAIN, FirmPRow::new().with_quantity(0.0));
        firm.reserve_target = 999.0;
        firm.line_age.insert(MILL, 0);
        firm.profit_avg = Some(3.0);
        firm.cap_to_purse(&factuals, &market, &[1, 0]);
        let mill = firm.production_line[1].target.unwrap();
        assert!(mill <= 1.0 + 1e-9, "{mill}");
    }

    #[test]
    fn forget_the_age_of_a_dropped_line() {
        let (mut firm, mut factuals, _) = mill_and_bakery();
        factuals.config.firm.line_drop_days = 1;
        factuals.goods.insert(CLAY, good(CLAY));
        factuals.goods.insert(BRICK, good(BRICK));
        factuals.processes.insert(KILN, step(KILN, "kiln", CLAY, BRICK));
        firm.production_line = vec![line(MILL, 2.0), line(KILN, 2.0), line(BAKE, 3.0)];
        firm.property.insert(FLOUR, FirmPRow::new().with_quantity(10.0));
        firm.line_age.insert(KILN, 0);
        firm.planning(&factuals, None);
        assert_eq!(firm.production_line.len(), 2);
        assert!(!firm.line_age.contains_key(&KILN));
    }
}

#[cfg(test)]
mod margin_cut_should {
    use super::{Firm, ProductionLine};
    use crate::game::factuals::Factuals;
    use crate::game::personality::FirmGoal;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};

    const INPUT: usize = 2;
    const OUTPUT: usize = 3;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// A firm with one mill line at four runs, and the days its output has
    /// sold under break-even.
    fn mill(under: u32) -> (Firm, Factuals) {
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "mill", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, true, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(OUTPUT, 2.0, true)),
        );
        let mut firm = Firm::new(1, "mill".into());
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(4.0),
            inputs: vec![],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.deal.under_cost_days.insert(OUTPUT, under);
        (firm, factuals)
    }

    #[test]
    fn step_a_line_down_a_run_once_its_loss_fills_the_window() {
        let window = Factuals::new().config.deal.margin_window_days;
        let (mut firm, factuals) = mill(window - 1);
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line[0].target.unwrap(), 4.0);
        let (mut firm, factuals) = mill(window);
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line[0].target.unwrap(), 3.0);
        // The count starts over, so the next cut waits a whole window.
        assert_eq!(firm.deal.under_cost_days[&OUTPUT], 0);
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line[0].target.unwrap(), 3.0);
    }

    #[test]
    fn leave_a_line_an_add_goal_grows_and_one_the_below_cost_check_cut() {
        let window = Factuals::new().config.deal.margin_window_days;
        let (mut firm, factuals) = mill(window);
        firm.plan.steps = vec![FirmGoal::AddLine { process: 1 }];
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line[0].target.unwrap(), 4.0);
        // A drop goal only goes lower, so the cut still runs.
        firm.plan.steps = vec![FirmGoal::DropLine { process: 1 }];
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line[0].target.unwrap(), 3.0);
        let (mut firm, factuals) = mill(window);
        firm.below_cost.insert(OUTPUT);
        firm.margin_cut(&[0], &factuals);
        near(firm.production_line[0].target.unwrap(), 4.0);
    }
}

#[cfg(test)]
mod optional_efficiency_should {
    use super::{Firm, FirmPRow, ProductionLine};
    use crate::game::factuals::Factuals;
    use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};

    const STEEL: usize = 20;
    const MACHINE: usize = 21;
    const INPUT: usize = 2;
    const OUTPUT: usize = 3;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// One input makes two output. The optional slot is steel tools at
    /// efficiency 1 or machine tools at 1.5, with an output bonus of 0.5.
    fn world(kind: InputType, amount: f64) -> Factuals {
        let tools = ProcessInput::new(STEEL, amount, false, kind, true)
            .with_bucket(vec![STEEL, MACHINE])
            .with_efficiency(vec![1.0, 1.5])
            .with_optional(InputEffect::Output(0.5));
        let mut factuals = Factuals::new();
        factuals.processes.insert(
            1,
            Process::new(1, "make", 0)
                .with_input(ProcessInput::new(INPUT, 1.0, false, InputType::Destroyed, false))
                .with_input(tools)
                .with_output(ProcessOutput::new(OUTPUT, 2.0, false)),
        );
        factuals
    }

    fn firm_holding(held: Option<usize>) -> Firm {
        let mut firm = Firm::new(1, "maker".into());
        firm.production_line.push(ProductionLine {
            process: 1,
            target: Some(2.0),
            inputs: vec![STEEL, MACHINE],
            attempted: 0.0,
            completed: 0.0,
        });
        firm.property.insert(INPUT, FirmPRow::new().with_quantity(10.0));
        if let Some(good) = held {
            firm.property.insert(good, FirmPRow::new().with_quantity(10.0));
        }
        firm
    }

    #[test]
    fn plan_a_run_at_the_efficiency_of_the_lead_member_held() {
        // An output bonus of 0.5 counts 0.75 at efficiency 1.5: 2 a run
        // becomes 3.5 on machine tools and 3 on steel or none held.
        let factuals = world(InputType::Capital, 1.0);
        let process = &factuals.processes[&1];
        near(firm_holding(Some(MACHINE)).planned_per_run(0, process, None), 3.5);
        near(firm_holding(Some(STEEL)).planned_per_run(0, process, None), 3.0);
        near(firm_holding(None).planned_per_run(0, process, None), 3.0);
        // With both held, the current good, steel, leads.
        let mut both = firm_holding(Some(MACHINE));
        both.property.insert(STEEL, FirmPRow::new().with_quantity(1.0));
        near(both.planned_per_run(0, process, None), 3.0);
    }

    #[test]
    fn judge_whether_the_optional_keeps_its_value_by_the_lead_member() {
        // A spent tool costs 1.2 a use. Steel adds 1 and does not keep its
        // value. Machine tools add 1.5 and do.
        let factuals = world(InputType::Destroyed, 1.2);
        let process = &factuals.processes[&1];
        near(firm_holding(Some(STEEL)).planned_per_run(0, process, None), 2.0);
        near(firm_holding(Some(MACHINE)).planned_per_run(0, process, None), 3.5);
    }

    #[test]
    fn reserve_the_optional_by_the_lead_member_held() {
        let factuals = world(InputType::Destroyed, 1.2);
        let mut machine = firm_holding(Some(MACHINE));
        machine.reserve_inputs(&factuals);
        near(machine.property[&MACHINE].reserve, 2.4);
        let mut steel = firm_holding(Some(STEEL));
        steel.reserve_inputs(&factuals);
        near(steel.property[&STEEL].reserve, 0.0);
    }

    #[test]
    fn plan_a_run_on_an_unlisted_member_the_firm_holds() {
        // The line lists only steel tools, but the firm holds only machine
        // tools. The run draws the machine tools the listed slot admits, at
        // efficiency 1.5, so the plan counts 3.5 a run, as the run makes.
        let factuals = world(InputType::Capital, 1.0);
        let process = &factuals.processes[&1];
        let mut firm = firm_holding(Some(MACHINE));
        firm.production_line[0].inputs = vec![STEEL];
        let inputs = firm.line_inputs(process, &firm.production_line[0].inputs);
        let result = process.do_process(&inputs, Some(1.0), &factuals);
        near(result.iterations, 1.0);
        near(result.changes[&OUTPUT], 3.5);
        near(firm.planned_per_run(0, process, None), result.changes[&OUTPUT] / result.iterations);
    }
}
