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
    /// Dividends received from subsidiaries owned by this firm.
    pub dividend_income: f64,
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
    /// Coin owed as tax, filled from the day's sales and collected by the
    /// nation. Unpaid remainder is the dodge hook.
    pub pending_tax: f64,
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
    /// Whether this firm draws dividends from subsidiaries it owns.
    /// Defaults to `true`; when `false`, its share of subsidiary dividends is
    /// retained inside the subsidiary.
    pub draw_subfirm_dividends: bool,
    /// Consecutive days a spin-off would have reduced total complexity by `spinoff_margin`.
    pub spinoff_streak: u32,
    /// Days remaining before this firm may execute another spin-off.
    pub spinoff_cooldown: u32,
    /// Days remaining before this firm may directly found another subsidiary.
    pub direct_found_cooldown: u32,
    /// Days remaining before this firm may participate in another rescue buyout.
    pub rescue_cooldown: u32,
    /// Organizational structure (Standard, Cooperative, Partnership, Association, Trust, Guild).
    pub structure: crate::game::firm_structure::FirmStructure,
    /// Maximum shares a single member may hold in this firm (`0.0` = uncapped).
    pub max_shares_per_member: f64,
    /// Days remaining before this member firm may receive another group liquidity support payout.
    pub support_cooldown: u32,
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
    /// Pluggable economic activities this firm carries, see
    /// [`crate::game::econ_module::EconomicModule`]. The firm stays the single
    /// owner of its coin and goods, a module keeps only its own books. Its
    /// production lines are modules too, one
    /// [`crate::game::econ_module::EconomicModule::Production`] each, read in
    /// order through [`Self::production_lines`]. A firm stays alive while any
    /// module is active (a border merchant, see [`Self::border_merchant`], is
    /// one such module), holds back the modules' working capital before it pays
    /// its owners, see [`Self::econ_reserve_need`], and winds down when all are
    /// closed, see [`Self::review_econ_modules`].
    pub econ_modules: Vec<crate::game::econ_module::EconomicModule>,
    /// What last night's storage services did for this firm's stock, see
    /// [`Self::decay_goods_priced`]. Overwritten each night. Zero when the
    /// firm held no storage service or nothing for it to cover.
    pub storage_log: crate::game::storage::NightLog,
    /// The firm's managerial overhead books: complexity, the
    /// managerial work it buys for it, and its fulfillment, see
    /// [`crate::game::econ_module::ManagementState`]. Fulfillment is 1 until
    /// the market day settles a shortfall.
    pub management: crate::game::econ_module::ManagementState,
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
            pending_tax: 0.0,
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
            draw_subfirm_dividends: true,
            spinoff_streak: 0,
            spinoff_cooldown: 0,
            direct_found_cooldown: 0,
            rescue_cooldown: 0,
            structure: crate::game::firm_structure::FirmStructure::Standard,
            max_shares_per_member: 0.0,
            support_cooldown: 0,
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
            econ_modules: Vec::new(),
            storage_log: Default::default(),
            management: Default::default(),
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
        let total: f64 = self.production_lines()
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
        let Some(line) = self.first_production_line() else {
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
        let count = self.production_line_count();
        let natural: Vec<usize> = (0..count).collect();
        if count < 2 {
            return natural;
        }
        let mut makes = Vec::with_capacity(count);
        let mut spends = Vec::with_capacity(count);
        for line in self.production_lines() {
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
        if self.production_line_count() < 2 {
            return taken;
        }
        let mut pool: HashMap<usize, f64> = HashMap::new();
        for at in self.line_order(factuals) {
            let line = &self.production_line_at(at);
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
            .get_production_line(at)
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
            let line = &self.production_line_at(later);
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
        for (at, line) in self.production_lines().enumerate() {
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
        self.idle_run_days = if self.production_lines().any(|line| line.completed > 1e-9) {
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

    /// # Is Foreign Trader
    ///
    /// Whether this is the day's transient foreign trading firm, see
    /// [`crate::game::trade::foreign_trader`]. It has no owners, so the
    /// market pays it no owner wage or dividend.
    pub fn is_foreign_trader(&self) -> bool {
        self.border_merchant().is_some_and(|merchant| merchant.foreign)
    }

    /// # Is Border Merchant
    ///
    /// Whether this firm trades across the border, that is it carries a border
    /// merchant module, see [`crate::game::trade::Merchant`]. True of the
    /// foreign trader too, see [`Self::is_local_border_merchant`].
    pub fn is_border_merchant(&self) -> bool {
        self.border_merchant().is_some()
    }

    /// # Is Local Border Merchant
    ///
    /// Whether this firm carries a border merchant module and is not the
    /// transient foreign trader.
    pub fn is_local_border_merchant(&self) -> bool {
        self.border_merchant().is_some_and(|merchant| !merchant.foreign)
    }

    /// Shared reference to this firm's border merchant module, if any.
    pub fn border_merchant(&self) -> Option<&crate::game::econ_module::BorderMerchant> {
        self.econ_modules.iter().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::BorderMerchant(m) => Some(m),
            _ => None,
        })
    }

    /// Mutable reference to this firm's border merchant module, if any.
    pub fn border_merchant_mut(&mut self) -> Option<&mut crate::game::econ_module::BorderMerchant> {
        self.econ_modules.iter_mut().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::BorderMerchant(m) => Some(m),
            _ => None,
        })
    }

    /// # Is Domestic Merchant
    ///
    /// Whether this firm carries a domestic merchant module, see
    /// [`crate::game::econ_module::DomesticMerchant`].
    pub fn is_domestic_merchant(&self) -> bool {
        self.econ_modules.iter().any(|module| matches!(module, crate::game::econ_module::EconomicModule::DomesticMerchant(_)))
    }

    /// Whether this firm carries a bank economic module.
    /// Whether this firm's shares are membership-restricted (skipped by open
    /// auctions, `Acquire`, and rescue buyouts, and redeemed on member exit/death).
    pub fn is_membership_restricted(&self) -> bool {
        self.structure.is_membership_restricted() || self.max_shares_per_member > 0.0
    }

    /// Whether this firm is a member-owned group body (`Association`, `Trust`, or `Guild`).
    pub fn is_group_firm(&self) -> bool {
        self.structure.is_group()
    }

    pub fn is_bank(&self) -> bool {
        self.econ_modules.iter().any(|module| matches!(module, crate::game::econ_module::EconomicModule::Bank(_)))
    }

    /// # Production Lines
    ///
    /// This firm's production lines in line order: the `Production` modules in
    /// the order they sit in [`Self::econ_modules`]. Line index `n` everywhere
    /// means the `n`-th item of this iterator. Takes nothing.
    pub fn production_lines(&self) -> impl Iterator<Item = &ProductionLine> + Clone + '_ {
        self.econ_modules.iter().filter_map(|module| match module {
            crate::game::econ_module::EconomicModule::Production(line) => Some(line),
            _ => None,
        })
    }

    /// # Production Lines Mutable
    ///
    /// Mutable form of [`Self::production_lines`], in the same order.
    pub fn production_lines_mut(&mut self) -> impl Iterator<Item = &mut ProductionLine> + '_ {
        self.econ_modules.iter_mut().filter_map(|module| match module {
            crate::game::econ_module::EconomicModule::Production(line) => Some(line),
            _ => None,
        })
    }

    /// # Production Line Count
    ///
    /// How many production lines this firm runs.
    pub fn production_line_count(&self) -> usize {
        self.production_lines().count()
    }

    /// # Has Production Lines
    ///
    /// Whether this firm runs at least one production line.
    pub fn has_production_lines(&self) -> bool {
        self.production_lines().next().is_some()
    }

    /// # Get Production Line
    ///
    /// The line at index `at` in line order, or `None` past the last.
    pub fn get_production_line(&self, at: usize) -> Option<&ProductionLine> {
        self.production_lines().nth(at)
    }

    /// # Get Production Line Mutable
    ///
    /// Mutable form of [`Self::get_production_line`].
    pub fn get_production_line_mut(&mut self, at: usize) -> Option<&mut ProductionLine> {
        self.production_lines_mut().nth(at)
    }

    /// # Production Line At
    ///
    /// The line at index `at` in line order. Panics past the last line, like
    /// indexing. See [`Self::get_production_line`] for the checked form.
    pub fn production_line_at(&self, at: usize) -> &ProductionLine {
        self.get_production_line(at).expect("production line index in range")
    }

    /// # Production Line At Mutable
    ///
    /// Mutable form of [`Self::production_line_at`]. Panics past the last line.
    pub fn production_line_at_mut(&mut self, at: usize) -> &mut ProductionLine {
        self.get_production_line_mut(at).expect("production line index in range")
    }

    /// # First Production Line
    ///
    /// The firm's first line, the one it must fund before any other, if any.
    pub fn first_production_line(&self) -> Option<&ProductionLine> {
        self.production_lines().next()
    }

    /// # First Production Line Mutable
    ///
    /// Mutable form of [`Self::first_production_line`].
    pub fn first_production_line_mut(&mut self) -> Option<&mut ProductionLine> {
        self.production_lines_mut().next()
    }

    /// # Add Production Line
    ///
    /// Appends `line` as the firm's last line, as a
    /// [`crate::game::econ_module::EconomicModule::Production`] module. Returns
    /// nothing.
    pub fn add_production_line(&mut self, line: ProductionLine) {
        self.econ_modules.push(crate::game::econ_module::EconomicModule::new_production(line));
    }

    /// # Remove Production Line
    ///
    /// Takes the line at index `at` out of the firm and returns it. Later lines
    /// move down an index. Panics past the last line. Only the line module goes,
    /// the line's tallies on the firm stay for the caller to clear, see
    /// `Firm::remove_line`.
    pub fn remove_production_line(&mut self, at: usize) -> ProductionLine {
        let slot = self
            .econ_modules
            .iter()
            .enumerate()
            .filter(|(_, module)| matches!(module, crate::game::econ_module::EconomicModule::Production(_)))
            .nth(at)
            .map(|(slot, _)| slot)
            .expect("production line index in range");
        match self.econ_modules.remove(slot) {
            crate::game::econ_module::EconomicModule::Production(line) => line,
            _ => unreachable!("slot holds a production module"),
        }
    }

    /// # Set Production Lines
    ///
    /// Replaces all of the firm's lines with `lines`, in order. The other
    /// modules keep their place and the new lines go after them.
    pub fn set_production_lines(&mut self, lines: Vec<ProductionLine>) {
        self.econ_modules.retain(|module| !matches!(module, crate::game::econ_module::EconomicModule::Production(_)));
        for line in lines {
            self.add_production_line(line);
        }
    }

    /// Shared reference to this firm's bank module, if any.
    pub fn bank(&self) -> Option<&crate::game::econ_module::Bank> {
        self.econ_modules.iter().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::Bank(b) => Some(b),
            _ => None,
        })
    }

    /// Mutable reference to this firm's bank module, if any.
    pub fn bank_mut(&mut self) -> Option<&mut crate::game::econ_module::Bank> {
        self.econ_modules.iter_mut().find_map(|module| match module {
            crate::game::econ_module::EconomicModule::Bank(b) => Some(b),
            _ => None,
        })
    }

    /// # Econ Reserve Need
    ///
    /// Working capital this firm holds back from its owners for its economic
    /// modules.
    ///
    /// `market` names the principal currency and prices the stock, `factuals`
    /// supplies the goods. The sum of each module's
    /// [`crate::game::econ_module::EconomicModule::reserve_need`] against the
    /// firm's coin, never more than that coin. 0 with no modules or no
    /// principal currency.
    pub fn econ_reserve_need(&self, market: &Market, factuals: &Factuals) -> f64 {
        let Some(coin) = market.principal() else {
            return 0.0;
        };
        let cash = self.holding(coin);
        let need: f64 = self.econ_modules.iter().map(|module| module.reserve_need(cash, market, factuals)).sum();
        need.min(cash)
    }

    /// # Review Econ Modules
    ///
    /// Closes the economic modules that have run out of reason to stay open.
    ///
    /// A module that should close, see
    /// [`crate::game::econ_module::EconomicModule::should_close`], is dropped.
    /// A firm with no active module left, no production line included, is
    /// marked dead, so it is liquidated to its owners like any other closed
    /// firm. A firm that still has a line keeps running on it, because a line is
    /// an active module, see
    /// [`crate::game::econ_module::EconomicModule::Production`]. Does nothing
    /// for a firm with no module at all, which includes one whose last line was
    /// dropped.
    pub fn review_econ_modules(&mut self) {
        if self.econ_modules.is_empty() {
            return;
        }
        let all_closing = self.econ_modules.iter().all(|module| !module.is_active());
        if all_closing {
            // Keep closing bank modules with unsettled deposits/loans attached so
            // liquidate_dead_firms can pay depositors pro rata before shareholders.
            self.econ_modules.retain(|module| module.is_active() || module.has_unsettled_obligations());
            self.dead = true;
            return;
        }
        self.econ_modules.retain(|module| module.is_active() || module.has_unsettled_obligations());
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

    /// # Drift Personality
    ///
    /// Moves this firm's personality 10% of the way toward the
    /// share-weighted average of its current owners.
    pub fn drift_personality(&mut self, owners: &[(crate::game::personality::Personality, f64)], inherit_rate: f64) {
        let total: f64 = owners.iter().map(|(_, w)| *w).sum();
        if total <= 0.0 { return; }
        // Non-linear weight: 20% share → 2x, >50% → 10x.
        // Linear below 20%, then scales up.
        let weight = |fraction: f64| -> f64 {
            if fraction > 0.5 { 10.0 }
            else if fraction >= 0.2 { 2.0 + (fraction - 0.2) / 0.3 * 8.0 }
            else { fraction / 0.2 * 2.0 }
        };
        let mut wsum = 0.0;
        let mut avg = crate::game::personality::Personality::default();
        for (p, w) in owners {
            let frac = w / total;
            let wt = weight(frac);
            avg.aggression += p.aggression * wt;
            avg.novelty += p.novelty * wt;
            avg.centralization += p.centralization * wt;
            avg.intervention += p.intervention * wt;
            avg.cooperation += p.cooperation * wt;
            wsum += wt;
        }
        if wsum <= 0.0 { return; }
        avg.aggression /= wsum;
        avg.novelty /= wsum;
        avg.centralization /= wsum;
        avg.intervention /= wsum;
        avg.cooperation /= wsum;
        self.personality = self.personality.inherit(&avg, inherit_rate);
    }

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
        let (mode, aim) = if price_trend < -factuals.config.firm.price_trend_fall_threshold && !selling {
            (StrategyMode::Shrink, (current * FIRM_SHRINK_AIM).max(FIRM_MIN_TARGET))
        } else if has_trends {
            if selling && lasting && price_trend >= -factuals.config.firm.price_trend_fall_threshold {
                (StrategyMode::Grow, (current * FIRM_GROW_AIM).max(current + run_step(current, true)))
            } else if !selling && (marks == 0 || unmet + 1e-9 < per_run * factuals.config.firm.thin_demand_ratio) {
                (StrategyMode::Shrink, (current * FIRM_SHRINK_AIM).max(FIRM_MIN_TARGET))
            } else {
                (StrategyMode::Hold, current)
            }
        } else if marks == 3 && lasting {
            (StrategyMode::Grow, (current * FIRM_GROW_AIM).max(current + run_step(current, true)))
        } else if marks == 0 || unmet + 1e-9 < per_run * factuals.config.firm.thin_demand_ratio {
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
            StrategyMode::Shrink => cash_target_days * factuals.config.firm.cash_target_shrink_mult,
            StrategyMode::Grow => cash_target_days * factuals.config.firm.cash_target_grow_mult,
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
        if margin / 100.0 + 1e-9 < config.margin_push_margin || output_price_trend(process, Some(market)) < -factuals.config.firm.price_trend_fall_threshold {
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
        for line in self.production_lines() {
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
    /// End-of-day decay for this firm's stock, with no price to rank cover by.
    ///
    /// The same as [`Self::decay_goods_priced`] with every good worth the
    /// same, so storage cover goes to the fastest rotting stock first.
    pub fn decay_goods(&mut self, factuals: &Factuals) {
        self.decay_goods_priced(factuals, &|_| 1.0);
    }

    /// # Decay Goods Priced
    ///
    /// End-of-day decay for this firm's stock.
    ///
    /// `factuals` supplies each good and `price` values one, to rank storage
    /// cover. `used` returns to `quantity`, less
    /// the good's [`crate::game::good::Good::working_decay`] of it, its wear,
    /// or its decay rate when it has no wear, and none for an Exposure good
    /// with no wear. Then the aging part of
    /// `quantity` that was not used today decays by the good's rate, so a
    /// used unit wears and does not also rot. [`FirmPRow::fresh`]
    /// stays. [`GoodTag::Exposure`] skips decay while the good is owned.
    ///
    /// Storage comes first: any storage service good the firm holds, see
    /// [`crate::game::storage`], covers the aging stock it protects, most value
    /// at risk first, and a covered unit rots at the reduced rate. The cover is
    /// written to [`Self::storage_log`]. The service units themselves decay at
    /// their own rate like any other good.
    ///
    /// Byproducts are credited into `quantity`. [`FirmPRow::lost`] is the
    /// units that wore or rotted.
    pub fn decay_goods_priced(&mut self, factuals: &Factuals, price: &dyn Fn(usize) -> f64) {
        // First pass: units used today come back, and each good's aging pile is found.
        let mut nights: Vec<(usize, f64, f64)> = Vec::with_capacity(self.property.len());
        // Storage services on hand tonight: every held unit gives cover, the
        // fresh and the just bought alike. Only the rot of the service itself
        // spares the units made today.
        let mut services: Vec<(usize, f64)> = Vec::new();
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
            // Fresh stock stays whole. Only the older pile rots.
            let aging = (row.quantity - row.fresh - returned).max(0.0);
            nights.push((good_id, worn, aging));
            if row.quantity > 0.0 && good.storage_rule().is_some() {
                services.push((good_id, row.quantity));
            }
        }
        // Storage cover, from any storage service held.
        let plan = if services.is_empty() {
            crate::game::storage::CoverPlan::default()
        } else {
            let aging: Vec<(usize, f64)> = nights.iter().map(|n| (n.0, n.2)).collect();
            crate::game::storage::plan_cover(&aging, &services, factuals, price)
        };
        let mut log = crate::game::storage::NightLog::default();
        let mut gains: HashMap<usize, f64> = HashMap::new();
        for (good_id, worn, aging) in nights {
            let Some(row) = self.property.get_mut(&good_id) else { continue };
            let good = factuals.find_good(good_id);
            let exposure = good.tags.contains(&GoodTag::Exposure);
            debug_assert!(good.decay_rate.is_finite() && good.decay_rate >= 0.0);
            let mut lost = worn;
            if !exposure && good.decay_rate > 0.0 && aging > 0.0 {
                let rotted = plan.rot(good_id, aging, good.decay_rate);
                row.quantity -= rotted;
                lost += rotted;
                let saved = plan.saved(good_id, aging, good.decay_rate);
                if saved > 0.0 {
                    log.saved_units += saved;
                    log.saved_value += saved * price(good_id).max(0.0);
                }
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
        log.covered_units = plan.covered.keys().map(|&good| plan.covered_units(good)).sum();
        log.service_used = plan.used.values().sum();
        self.storage_log = log;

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
        self.market_day_with(market, factuals, offers, &mut index, pops, firms_before, firms_after, None, rng)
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
        nation: Option<&mut crate::game::nation::Nation>,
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
            nation,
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
    /// records a run of 0 on every line. A line with a planned run count runs
    /// that count times [`Firm::management`]'s fulfillment, so a firm short of
    /// the managerial work its complexity needs runs slower, see
    /// [`crate::game::econ_module::complexity`].
    pub fn produce(&mut self, factuals: &Factuals, market: Option<&Market>) {
        if self.is_dead() {
            // Yesterday's ask would still be on the line.
            for line in self.production_lines_mut() {
                line.attempted = 0.0;
                line.completed = 0.0;
            }
            return;
        }
        let lines: Vec<(usize, Option<f64>, Vec<usize>)> = self
            .production_lines()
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
                    // A firm short of the managerial work its
                    // complexity needs runs every line slower, see
                    // [`Self::management`].
                    let share = share * self.management.fulfillment;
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
                .production_lines()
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
        let made = self.get_production_line(at).is_some_and(|line| line.completed > 1e-9);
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
                    .production_lines()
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
        for line in self.production_lines() {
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
        for line in self.production_lines() {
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
            .production_lines()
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
            .production_lines()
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
        self.production_line_at_mut(index).attempted = attempted;
        self.production_line_at_mut(index).completed = completed;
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

}

mod plan;
mod goal;
mod capital;
mod row;
#[cfg(test)]
mod tests;
use row::{made_goods, output_price_trend, shared_needs, spent_goods, splits_by_runs};
pub use row::HeldLine;

/// A firm's production line, kept as an economic module, see
/// [`crate::game::econ_module::ProductionLine`].
pub use crate::game::econ_module::ProductionLine;
#[cfg(test)]
pub(crate) use tests::lines_should;
