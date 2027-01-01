//! # Stock Data
//!
//! The read-only share numbers the Stock Market screen shows, copied out
//! of the play state by the sim thread.
//!
//! Each firm's share price, traded volume, dividend paid, and earnings are
//! recorded on every capture, so the charts and the 30-day dividend yield
//! are ready when the screen opens. The screen's rows, holders, and
//! portfolio are built only while the screen is open, see
//! [StockHistory::screen]. Nothing here changes the simulation.

use std::collections::BTreeMap;
use std::sync::Arc;

use simpler_economy::game::actor::Actor;
use simpler_economy::game::firm::Firm;
use simpler_economy::game::share::{blended, share_id, value_share};
use simpler_economy::playstate::PlayState;

use crate::sim_bridge::DETAIL_HISTORY_DAYS;

/// Days of dividends and earnings the yield and P/E look back over.
pub const YIELD_WINDOW_DAYS: usize = 30;
/// Days the rolling volume averages over.
pub const VOLUME_WINDOW_DAYS: usize = 10;

/// # Stock Day Sample
///
/// One simulated day's record for one firm's shares.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StockDaySample {
    pub day: u64,
    /// Last auction or clearing price of the share.
    pub price: f64,
    /// Shares traded that day.
    pub volume: f64,
    /// Dividend the firm paid that day, in coin.
    pub dividend: f64,
    /// The firm's earnings that day.
    pub earnings: f64,
}

/// # Stock Holder
///
/// One holder of a firm's shares.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockHolder {
    pub name: String,
    /// "Pop", "Firm", "Nation", or "Institution".
    pub kind: String,
    pub units: f64,
    /// Share of the held units, 0 to 1.
    pub fraction: f64,
    /// Whether this holder is the player's owner pop or the player's firm.
    pub mine: bool,
    /// The holder, for opening its details. None for the treasury row.
    pub actor: Option<Actor>,
    /// Whether this row is the firm's own treasury, which is not outstanding.
    pub treasury: bool,
}

/// # Stock Row
///
/// One firm in the Stock Market listings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockRow {
    pub firm: usize,
    /// The firm's share good.
    pub share_good: usize,
    pub name: String,
    /// Owner type: the firm's structure, or "Player" for the player's firm.
    pub owner_type: String,
    /// Sector: the first category, or else the name, of the firm's first
    /// production output. Empty when the firm has no line.
    pub sector: String,
    /// Last auction or clearing price.
    pub price: f64,
    /// Change from the previous recorded day, as a fraction. None on the
    /// first recorded day.
    pub change: Option<f64>,
    pub shares_outstanding: f64,
    pub market_cap: f64,
    /// Dividends per share over the last [YIELD_WINDOW_DAYS] recorded days,
    /// over the price. None when the price is 0.
    pub dividend_yield: Option<f64>,
    /// Market cap over annualized earnings of the last [YIELD_WINDOW_DAYS]
    /// recorded days. None when earnings are not positive.
    pub pe: Option<f64>,
    /// The firm's current blended share valuation.
    pub valuation: f64,
    /// Shares traded today.
    pub volume: f64,
    /// Whether the player's owner pop or firm holds shares of this firm.
    pub held_by_me: bool,
    /// Holders of outstanding shares, largest first.
    pub holders: Vec<StockHolder>,
    /// The firm's own treasury shares, which are not outstanding.
    pub treasury: f64,
    /// Pops holding at least one share of this firm.
    pub owning_pops: usize,
    /// Average shares traded per day over the last [VOLUME_WINDOW_DAYS]
    /// recorded days.
    pub avg_volume: f64,
    /// Whether the firm is listed (carries a Share Registry module).
    pub listed: bool,
    /// Share Registry retained-stake stage, or None when unlisted.
    pub stage: Option<simpler_economy::game::econ_module::RegistryStage>,
    /// Fraction of shares the owner kept at listing.
    pub retained_percent: f64,
    /// Treasury shares offered for sale after listing.
    pub float_shares: f64,
    /// Last settled daily clerical upkeep coin for the Share Registry.
    pub upkeep_coin: f64,
    /// Share of the registry's clerical work met, which scales payouts.
    pub registry_fulfillment: f64,
}

/// # Portfolio Line
///
/// Shares of one firm held by the player's owner pop or firm.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortfolioLine {
    pub firm: usize,
    pub name: String,
    /// "Owner" or "Firm".
    pub holder: String,
    pub units: f64,
    pub value: f64,
    /// Share of the firm's held units, 0 to 1.
    pub fraction: f64,
}

/// # Stock Screen Snapshot
///
/// Everything the Stock Market screen shows, built only while it is open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockScreenSnapshot {
    pub day: u64,
    pub rows: Vec<StockRow>,
    /// Equal-weight mean price of the listed firms.
    pub index: f64,
    /// Equal-weight mean change of the listed firms that have one.
    pub index_change: Option<f64>,
    /// Shares traded today across the listed firms.
    pub volume: f64,
    /// Per-firm daily records, oldest first.
    pub history: Arc<BTreeMap<usize, Vec<StockDaySample>>>,
    pub portfolio: Vec<PortfolioLine>,
    /// Daily aggregates of the listed firms, oldest first.
    pub overview: Arc<Vec<crate::stock_overview_data::StockOverviewDay>>,
}

/// # Stock History
///
/// Daily share records of every firm, carried from snapshot to snapshot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockHistory {
    pub firms: BTreeMap<usize, Vec<StockDaySample>>,
    /// Daily aggregates of the listed firms.
    pub overview: crate::stock_overview_data::StockOverviewHistory,
}

/// # Earnings
///
/// Firm [firm]'s earnings for the day: sales and dividends received, less
/// inputs, rot, depreciation, the owner wage, research, and tax.
fn earnings(firm: &Firm) -> f64 {
    let b = &firm.budget;
    b.sold_value + b.dividend_income - b.input_cost - b.rot_cost - b.depreciation - b.wage - b.research - b.tax_paid
}

/// # Share Price
///
/// The last auction price of [good], or its market price when the auction
/// has no record of it.
fn share_price(state: &PlayState, good: usize) -> f64 {
    match state.market.auction_records.get(&good) {
        Some(record) if record.price > 0.0 => record.price,
        _ => state.market.price(good),
    }
}

/// # Sector
///
/// The sector of [firm]: the first category, or else the name, of the
/// first output of its first production line.
fn sector(state: &PlayState, firm: &Firm) -> String {
    let Some(line) = firm.production_lines().next() else { return String::new() };
    let Some(process) = state.factuals.get_process(line.process) else { return String::new() };
    let Some(out) = process.outputs.first() else { return String::new() };
    match state.factuals.get_good(out.good) {
        Some(good) => good.categories.first().cloned().unwrap_or_else(|| good.name.clone()),
        None => String::new(),
    }
}

/// # Owner Type
///
/// The owner type of [firm]: "Player" for the player's firm, else its
/// structure.
fn owner_type(state: &PlayState, firm: &Firm) -> String {
    if state.player_firm == Some(firm.id) || firm.controlled {
        return "Player".into();
    }
    format!("{:?}", firm.structure)
}

/// # Actor Name
///
/// The display name and kind of [actor].
fn actor_name(state: &PlayState, actor: Actor) -> (String, &'static str) {
    match actor {
        Actor::Pop(id) => {
            let name = if state.player_pop == Some(id) { "You (owner)".to_string() } else { format!("Pop {id}") };
            (name, "Pop")
        }
        Actor::Firm(id) => (state.actors.firms.get(&id).map(|f| f.name.clone()).unwrap_or_else(|| format!("Firm {id}")), "Firm"),
        Actor::Nation(id) => (state.actors.nations.get(&id).map(|n| n.name.clone()).unwrap_or_else(|| format!("Nation {id}")), "Nation"),
        Actor::Institution(id) => (format!("Institution {id}"), "Institution"),
    }
}

/// # Is Listed
///
/// Whether a firm counts as listed on the Stock Market, before phase 2
/// adds real listing rules.
///
/// A firm starts with 1 share held by its owner and the rest in its
/// treasury, and it is private until it sells some. So a firm is listed
/// when its shares have spread beyond one holder: at least two holders
/// outside the treasury. A firm with one holder, or none, is unlisted,
/// even if it holds treasury shares it could sell. Returns that.
pub fn is_listed(holders: &[StockHolder]) -> bool {
    holders.iter().filter(|h| !h.treasury && h.units > 0.0).count() >= 2
}

/// # Push Sample
///
/// Appends [sample] to [series], replacing a sample of the same day, and
/// keeps at most [DETAIL_HISTORY_DAYS] samples.
fn push_sample(series: &mut Vec<StockDaySample>, sample: StockDaySample) {
    if series.last().is_some_and(|s| s.day == sample.day) {
        series.pop();
    }
    series.push(sample);
    if series.len() > DETAIL_HISTORY_DAYS {
        let drop = series.len() - DETAIL_HISTORY_DAYS;
        series.drain(0..drop);
    }
}

impl StockHistory {
    /// # Record
    ///
    /// Appends today's share record of every live firm to the history
    /// carried by `previous`. A capture repeated on the same day replaces
    /// that day's samples, and a restarted world (no previous snapshot, or
    /// a day counter that went back) starts a new history.
    pub fn record(state: &PlayState, previous: Option<&StockHistory>, restarted: bool) -> StockHistory {
        let mut history = match previous {
            Some(p) if !restarted => p.clone(),
            _ => StockHistory::default(),
        };
        let day = state.turn;
        let mut firms: Vec<&Firm> = state.actors.firms.values().filter(|f| !f.is_dead()).collect();
        firms.sort_by_key(|f| f.id);
        for firm in firms {
            let good = share_id(firm.id);
            let sample = StockDaySample {
                day,
                price: share_price(state, good),
                volume: state.market.goods.get(&good).map_or(0.0, |row| row.volume),
                dividend: firm.budget.dividend,
                earnings: earnings(firm),
            };
            push_sample(history.firms.entry(firm.id).or_default(), sample);
        }
        history.overview.record(state, &history.firms);
        history
    }

    /// # Screen
    ///
    /// Builds the Stock Market screen's rows, index, and portfolio from
    /// this history and `state`.
    pub fn screen(&self, state: &PlayState) -> StockScreenSnapshot {
        let player_pop = state.player_pop.and_then(|id| state.actors.pops.get(&id));
        let player_firm = state.player_firm.and_then(|id| state.actors.firms.get(&id));
        let mut firms: Vec<&Firm> = state.actors.firms.values().filter(|f| !f.is_dead()).collect();
        firms.sort_by_key(|f| f.id);
        let mut rows = Vec::new();
        for firm in firms {
            let good = share_id(firm.id);
            let series = self.firms.get(&firm.id).map(Vec::as_slice).unwrap_or(&[]);
            let price = series.last().map_or_else(|| share_price(state, good), |s| s.price);
            let change = match series.len() {
                n if n >= 2 && series[n - 2].price > 1e-12 => Some((series[n - 1].price - series[n - 2].price) / series[n - 2].price),
                _ => None,
            };
            // Holders of this firm, the treasury left out.
            let raw = simpler_economy::game::share::holders(firm.id, &state.actors.pops, &state.actors.firms, &state.market);
            let held: f64 = raw.iter().map(|(_, w)| *w).sum();
            // Outstanding shares are the shares held outside the treasury.
            // The stored count can include treasury shares, see
            // `sync_shares_outstanding` in mutual.rs, so use the holders.
            let outstanding = held;
            let mine_units = |actor: Actor| -> f64 {
                match actor {
                    Actor::Pop(id) => player_pop.filter(|p| p.id == id).map_or(0.0, |p| p.holding(good)),
                    Actor::Firm(id) => player_firm.filter(|f| f.id == id).map_or(0.0, |f| f.holding(good)),
                    _ => 0.0,
                }
            };
            let mut holders: Vec<StockHolder> = raw
                .iter()
                .filter(|(_, units)| *units > 0.0)
                .map(|&(actor, units)| {
                    let (name, kind) = actor_name(state, actor);
                    StockHolder {
                        name,
                        kind: kind.into(),
                        units,
                        fraction: if held > 0.0 { units / held } else { 0.0 },
                        mine: mine_units(actor) > 0.0,
                        actor: Some(actor),
                        treasury: false,
                    }
                })
                .collect();
            holders.sort_by(|a, b| b.units.total_cmp(&a.units).then(a.name.cmp(&b.name)));
            let owning_pops = holders.iter().filter(|h| h.kind == "Pop" && h.units >= 1.0).count();
            let listed = firm.is_listed();
            // Treasury shares sit with the firm itself and are not outstanding.
            let treasury = firm.holding(good);
            if treasury > 0.0 {
                holders.push(StockHolder {
                    name: format!("{} treasury", firm.name),
                    kind: "Treasury".into(),
                    units: treasury,
                    fraction: 0.0,
                    mine: false,
                    actor: None,
                    treasury: true,
                });
            }
            let start = series.len().saturating_sub(YIELD_WINDOW_DAYS);
            let window = &series[start..];
            let dividends: f64 = window.iter().map(|s| s.dividend).sum();
            let earned: f64 = window.iter().map(|s| s.earnings).sum();
            let dividend_yield = if price > 1e-12 && outstanding > 0.0 { Some(dividends / outstanding / price) } else { None };
            let annual = if window.is_empty() { 0.0 } else { earned * 365.0 / window.len() as f64 };
            let pe = if annual > 1e-12 && price > 0.0 { Some(price * outstanding / annual) } else { None };
            let held_by_me = player_pop.is_some_and(|p| p.holding(good) > 0.0) || player_firm.is_some_and(|f| f.id != firm.id && f.holding(good) > 0.0);
            let vstart = series.len().saturating_sub(VOLUME_WINDOW_DAYS);
            let vwindow = &series[vstart..];
            let avg_volume = if vwindow.is_empty() { 0.0 } else { vwindow.iter().map(|s| s.volume).sum::<f64>() / vwindow.len() as f64 };
            rows.push(StockRow {
                treasury,
                owning_pops,
                avg_volume,
                listed,
                stage: firm.registry_stage(),
                retained_percent: firm.retained_percent(),
                float_shares: firm.float_shares(),
                upkeep_coin: firm.share_registry().map_or(0.0, |r| r.last_upkeep_coin),
                registry_fulfillment: firm.share_registry().map_or(0.0, |r| r.payout_scale()),
                firm: firm.id,
                share_good: good,
                name: firm.name.clone(),
                owner_type: owner_type(state, firm),
                sector: sector(state, firm),
                price,
                change,
                shares_outstanding: outstanding,
                market_cap: price * outstanding,
                dividend_yield,
                pe,
                valuation: blended(&value_share(firm, &state.market, good)),
                volume: series.last().map_or(0.0, |s| s.volume),
                held_by_me,
                holders,
            });
        }
        rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.firm.cmp(&b.firm)));

        // Index and volume across the listings.
        let index = if rows.is_empty() { 0.0 } else { rows.iter().map(|r| r.price).sum::<f64>() / rows.len() as f64 };
        let changes: Vec<f64> = rows.iter().filter_map(|r| r.change).collect();
        let index_change = if changes.is_empty() { None } else { Some(changes.iter().sum::<f64>() / changes.len() as f64) };
        let volume = rows.iter().map(|r| r.volume).sum();

        // Portfolio: the owner pop's and the player's firm's share holdings.
        let mut portfolio = Vec::new();
        for row in &rows {
            let fraction = |units: f64| {
                let held: f64 = row.holders.iter().filter(|h| !h.treasury).map(|h| h.units).sum();
                if held > 0.0 { units / held } else { 0.0 }
            };
            if let Some(pop) = player_pop {
                let units = pop.holding(row.share_good);
                if units > 0.0 {
                    portfolio.push(PortfolioLine { firm: row.firm, name: row.name.clone(), holder: "Owner".into(), units, value: units * row.price, fraction: fraction(units) });
                }
            }
            if let Some(firm) = player_firm {
                let units = if firm.id == row.firm { 0.0 } else { firm.holding(row.share_good) };
                if units > 0.0 {
                    portfolio.push(PortfolioLine { firm: row.firm, name: row.name.clone(), holder: "Firm".into(), units, value: units * row.price, fraction: fraction(units) });
                }
            }
        }
        StockScreenSnapshot { day: state.turn, rows, index, index_change, volume, history: Arc::new(self.firms.clone()), portfolio, overview: Arc::new(self.overview.days.clone()) }
    }
}

/// # Stock Filter
///
/// Search text and filters of the Stock Market listings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockFilter {
    pub search: String,
    pub held_by_me: bool,
    pub favorites_only: bool,
    /// Owner type to keep, if any.
    pub owner_type: Option<String>,
    /// Sector to keep, if any.
    pub sector: Option<String>,
    pub min_market_cap: f64,
    /// Minimum dividend yield, as a fraction.
    pub min_yield: f64,
}

/// # Matches Stock Filter
///
/// Whether [row] passes [filter]. `favorite` says whether the row's share
/// is a favorite. The search matches any part of the firm name, ignoring
/// case.
pub fn matches_stock_filter(row: &StockRow, filter: &StockFilter, favorite: bool) -> bool {
    let search = filter.search.trim().to_lowercase();
    if !search.is_empty() && !row.name.to_lowercase().contains(&search) {
        return false;
    }
    if filter.held_by_me && !row.held_by_me {
        return false;
    }
    if filter.favorites_only && !favorite {
        return false;
    }
    if filter.owner_type.as_ref().is_some_and(|t| *t != row.owner_type) {
        return false;
    }
    if filter.sector.as_ref().is_some_and(|s| *s != row.sector) {
        return false;
    }
    if row.market_cap < filter.min_market_cap {
        return false;
    }
    if filter.min_yield > 0.0 && row.dividend_yield.unwrap_or(0.0) < filter.min_yield {
        return false;
    }
    true
}

/// # Foreign Filter
///
/// Search text and filters of the Foreign Exchange table.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForeignFilter {
    pub search: String,
    /// Keep only goods imported in the shown period.
    pub imported: bool,
    /// Keep only goods exported in the shown period.
    pub exported: bool,
    /// Minimum border volume (imports plus exports) in the shown period.
    pub min_volume: f64,
}

/// # Matches Foreign Filter
///
/// Whether [row] passes [filter]. `daily` picks today's values or the
/// rolling averages, as the table shows them. The search matches any part
/// of the good name, ignoring case.
pub fn matches_foreign_filter(row: &crate::foreign_data::ForeignGoodRow, filter: &ForeignFilter, daily: bool) -> bool {
    let search = filter.search.trim().to_lowercase();
    if !search.is_empty() && !row.name.to_lowercase().contains(&search) {
        return false;
    }
    let s = if daily { &row.today } else { &row.avg };
    if filter.imported && s.import_units <= 0.0 {
        return false;
    }
    if filter.exported && s.export_units <= 0.0 {
        return false;
    }
    s.import_units + s.export_units >= filter.min_volume
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stock_row(name: &str, owner: &str, sector: &str, cap: f64, div_yield: Option<f64>, mine: bool) -> StockRow {
        StockRow {
            name: name.into(),
            owner_type: owner.into(),
            sector: sector.into(),
            market_cap: cap,
            dividend_yield: div_yield,
            held_by_me: mine,
            ..Default::default()
        }
    }

    #[test]
    fn stock_filter_matches_name_and_each_filter() {
        let a = stock_row("Bakery", "Player", "bread", 100.0, Some(0.05), true);
        let b = stock_row("Mill", "Standard", "flour", 20.0, None, false);
        let all = StockFilter::default();
        assert!(matches_stock_filter(&a, &all, false));
        assert!(matches_stock_filter(&b, &all, false));
        let search = StockFilter { search: "BAK".into(), ..Default::default() };
        assert!(matches_stock_filter(&a, &search, false));
        assert!(!matches_stock_filter(&b, &search, false));
        let mine = StockFilter { held_by_me: true, ..Default::default() };
        assert!(matches_stock_filter(&a, &mine, false));
        assert!(!matches_stock_filter(&b, &mine, false));
        let fav = StockFilter { favorites_only: true, ..Default::default() };
        assert!(matches_stock_filter(&b, &fav, true));
        assert!(!matches_stock_filter(&b, &fav, false));
        let owner = StockFilter { owner_type: Some("Standard".into()), ..Default::default() };
        assert!(!matches_stock_filter(&a, &owner, false));
        assert!(matches_stock_filter(&b, &owner, false));
        let sector = StockFilter { sector: Some("bread".into()), ..Default::default() };
        assert!(matches_stock_filter(&a, &sector, false));
        assert!(!matches_stock_filter(&b, &sector, false));
        let cap = StockFilter { min_market_cap: 50.0, ..Default::default() };
        assert!(matches_stock_filter(&a, &cap, false));
        assert!(!matches_stock_filter(&b, &cap, false));
        let yld = StockFilter { min_yield: 0.01, ..Default::default() };
        assert!(matches_stock_filter(&a, &yld, false));
        assert!(!matches_stock_filter(&b, &yld, false));
    }

    #[test]
    fn foreign_filter_matches_name_flow_and_volume() {
        use crate::foreign_data::{ForeignGoodRow, ForeignGoodSample};
        let row = |name: &str, imports: f64, exports: f64| {
            let today = ForeignGoodSample { import_units: imports, export_units: exports, ..Default::default() };
            let avg = ForeignGoodSample { import_units: exports, export_units: imports, ..Default::default() };
            ForeignGoodRow { good: 1, name: name.into(), today, avg }
        };
        let grain = row("Grain", 5.0, 0.0);
        let cloth = row("Cloth", 0.0, 3.0);
        let all = ForeignFilter::default();
        assert!(matches_foreign_filter(&grain, &all, true));
        let search = ForeignFilter { search: "clo".into(), ..Default::default() };
        assert!(!matches_foreign_filter(&grain, &search, true));
        assert!(matches_foreign_filter(&cloth, &search, true));
        let imported = ForeignFilter { imported: true, ..Default::default() };
        assert!(matches_foreign_filter(&grain, &imported, true));
        assert!(!matches_foreign_filter(&cloth, &imported, true));
        // The averages swap the flows, as the table's mode does.
        assert!(matches_foreign_filter(&cloth, &imported, false));
        let exported = ForeignFilter { exported: true, ..Default::default() };
        assert!(matches_foreign_filter(&cloth, &exported, true));
        let volume = ForeignFilter { min_volume: 4.0, ..Default::default() };
        assert!(matches_foreign_filter(&grain, &volume, true));
        assert!(!matches_foreign_filter(&cloth, &volume, true));
    }

    #[test]
    fn history_records_firms_and_screen_lists_them() {
        let mut state = crate::scenario::load_example(0).expect("load example");
        let mut history = StockHistory::default();
        for _ in 0..5 {
            state.advance_turn();
            history = StockHistory::record(&state, Some(&history), false);
        }
        let live = state.actors.firms.values().filter(|f| !f.is_dead()).count();
        assert!(live > 0);
        assert_eq!(history.firms.len(), live);
        for series in history.firms.values() {
            assert_eq!(series.len(), 5);
            assert!(series.windows(2).all(|w| w[1].day == w[0].day + 1));
        }
        // A repeated capture on the same day does not add a day.
        let again = StockHistory::record(&state, Some(&history), false);
        assert!(again.firms.values().all(|s| s.len() == 5));
        // A restart starts over.
        let restarted = StockHistory::record(&state, Some(&history), true);
        assert!(restarted.firms.values().all(|s| s.len() == 1));

        let screen = history.screen(&state);
        assert_eq!(screen.rows.len(), live);
        for row in &screen.rows {
            assert_eq!(row.share_good, share_id(row.firm));
            assert!(row.price >= 0.0);
            assert!((row.market_cap - row.price * row.shares_outstanding).abs() < 1e-9);
            let sum: f64 = row.holders.iter().map(|h| h.fraction).sum();
            assert!(row.holders.is_empty() || (sum - 1.0).abs() < 1e-6, "holder fractions sum to 1");
        }
        let mean = screen.rows.iter().map(|r| r.price).sum::<f64>() / live as f64;
        assert!((screen.index - mean).abs() < 1e-9);
    }

    #[test]
    fn snapshot_carries_stock_screen_only_while_watched() {
        let mut state = crate::scenario::load_example(0).expect("load example");
        for _ in 0..3 {
            state.advance_turn();
        }
        let snap = crate::sim_bridge::SimSnapshot::capture(&state, "test", None);
        assert!(snap.stock.is_none());
        assert!(!snap.stock_history.firms.is_empty());
        let mut watched = snap.clone();
        watched.attach_stock(&state, true);
        assert!(watched.stock.is_some());
        watched.attach_stock(&state, false);
        assert!(watched.stock.is_none());
    }

    #[test]
    fn listed_follows_the_firm_flag_and_treasury_is_shown_apart() {
        let h = |kind: &str, units: f64, treasury: bool| StockHolder { kind: kind.into(), units, treasury, ..Default::default() };
        assert!(!is_listed(&[]));
        assert!(!is_listed(&[h("Pop", 1.0, false), h("Treasury", 9.0, true)]));
        assert!(is_listed(&[h("Pop", 1.0, false), h("Firm", 2.0, false)]));

        let mut state = crate::scenario::load_example(0).expect("load example");
        for _ in 0..3 {
            state.advance_turn();
        }
        let screen = StockHistory::record(&state, None, false).screen(&state);
        let mut unlisted = 0;
        for row in &screen.rows {
            let outside: Vec<&StockHolder> = row.holders.iter().filter(|h| !h.treasury).collect();
            let firm = state.actors.firms.get(&row.firm).expect("firm");
            assert_eq!(row.listed, firm.is_listed());
            if !row.listed {
                unlisted += 1;
            }
            assert_eq!(row.owning_pops, outside.iter().filter(|h| h.kind == "Pop" && h.units >= 1.0).count());
            assert!(outside.iter().all(|h| h.actor.is_some()));
        }
        assert!(unlisted > 0, "some firms have a single holder");
    }
}
