//! # Stock Overview Data
//!
//! Daily aggregate numbers of the listed firms, recorded by the sim thread
//! with the stock history, and the breadth and rankings built from the
//! listed rows only while the Overview tab is visible.

use std::collections::BTreeSet;

use simpler_economy::game::econ_module::RegistryStage;
use simpler_economy::playstate::PlayState;

use crate::sim_bridge::DETAIL_HISTORY_DAYS;
use crate::stock_data::{StockDaySample, StockRow, VOLUME_WINDOW_DAYS};

/// Days the listings and delistings counts look back over, today included.
pub const LISTING_WINDOW_DAYS: u64 = 30;
/// Firms in each ranking.
pub const TOP_COUNT: usize = 5;

/// # Stock Overview Day
///
/// Aggregate of the listed firms on one simulated day.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StockOverviewDay {
    pub day: u64,
    /// Equal-weight mean share price of the listed firms.
    pub index: f64,
    /// Sum of price times outstanding shares of the listed firms.
    pub market_cap: f64,
    /// Shares of the listed firms traded that day.
    pub volume: f64,
    /// Outstanding shares of the listed firms, treasury shares left out.
    pub outstanding: f64,
    /// Number of listed firms.
    pub listed: usize,
    /// Firms that became listed since the previous recorded day.
    pub listings: usize,
    /// Firms that stopped being listed since the previous recorded day,
    /// including listed firms that died.
    pub delistings: usize,
}

impl StockOverviewDay {
    /// # Turnover
    ///
    /// The day's volume divided by the outstanding shares of the listed
    /// firms, or None when there are no outstanding shares.
    pub fn turnover(&self) -> Option<f64> {
        (self.outstanding > 1e-12).then(|| self.volume / self.outstanding)
    }
}

/// # Stock Overview History
///
/// Up to [DETAIL_HISTORY_DAYS] aggregate days and the listed firms needed
/// to count listings and delistings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StockOverviewHistory {
    pub days: Vec<StockOverviewDay>,
    /// Listed firms at the latest capture.
    listed: BTreeSet<usize>,
    /// Listed firms before the latest recorded day began.
    before: BTreeSet<usize>,
}

/// One listed firm's numbers for a day.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ListedFirmDay {
    pub firm: usize,
    pub price: f64,
    pub volume: f64,
    pub outstanding: f64,
}

impl StockOverviewHistory {
    /// # Record
    ///
    /// Reads the listed firms of [state] and records their aggregate for
    /// the current day. [series] gives each firm's daily share records.
    pub fn record(&mut self, state: &PlayState, series: &std::collections::BTreeMap<usize, Vec<StockDaySample>>) {
        let outstanding = simpler_economy::game::share::listed_outstanding(&state.actors.pops, &state.actors.firms, &state.market);
        let mut firms: Vec<ListedFirmDay> = outstanding
            .iter()
            .map(|(&firm, &units)| {
                let sample = series.get(&firm).and_then(|s| s.last()).copied().unwrap_or_default();
                ListedFirmDay { firm, price: sample.price, volume: sample.volume.max(0.0), outstanding: units }
            })
            .collect();
        firms.sort_by_key(|f| f.firm);
        self.push(state.turn, &firms);
    }

    /// # Push
    ///
    /// Adds [day] with the listed [firms], replacing an earlier capture of
    /// the same day. The first capture is the baseline and counts no
    /// listings. Keeps at most [DETAIL_HISTORY_DAYS] days.
    pub fn push(&mut self, day: u64, firms: &[ListedFirmDay]) {
        let current: BTreeSet<usize> = firms.iter().map(|f| f.firm).collect();
        match self.days.last() {
            None => self.before = current.clone(),
            Some(last) if last.day == day => {
                self.days.pop();
            }
            Some(_) => self.before = std::mem::take(&mut self.listed),
        }
        let n = firms.len();
        let sample = StockOverviewDay {
            day,
            index: if n == 0 { 0.0 } else { firms.iter().map(|f| f.price).sum::<f64>() / n as f64 },
            market_cap: firms.iter().map(|f| f.price * f.outstanding).sum(),
            volume: firms.iter().map(|f| f.volume).sum(),
            outstanding: firms.iter().map(|f| f.outstanding).sum(),
            listed: n,
            listings: current.difference(&self.before).count(),
            delistings: self.before.difference(&current).count(),
        };
        self.listed = current;
        self.days.push(sample);
        if self.days.len() > DETAIL_HISTORY_DAYS {
            let drop = self.days.len() - DETAIL_HISTORY_DAYS;
            self.days.drain(0..drop);
        }
    }
}

/// # Average Volume
///
/// For each day of [days], the mean volume of that day and up to nine
/// recorded days before it.
pub fn average_volume(days: &[StockOverviewDay]) -> Vec<f64> {
    (0..days.len())
        .map(|i| {
            let start = (i + 1).saturating_sub(VOLUME_WINDOW_DAYS);
            days[start..=i].iter().map(|d| d.volume).sum::<f64>() / (i + 1 - start) as f64
        })
        .collect()
}

/// # Market Overview
///
/// Current breadth, rankings, registry stages, and valuation of the listed
/// firms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MarketOverview {
    pub advancers: usize,
    pub decliners: usize,
    pub unchanged: usize,
    /// Listed firms in each registry stage, in [RegistryStage::ALL] order.
    pub stages: [usize; 5],
    pub listings_30: usize,
    pub delistings_30: usize,
    /// Firms whose price rose, largest gain first.
    pub gainers: Vec<StockRow>,
    /// Firms whose price fell, largest loss first.
    pub losers: Vec<StockRow>,
    /// Firms with shares traded today, most traded first.
    pub most_traded: Vec<StockRow>,
    /// Market-cap-weighted 30-day dividend yield.
    pub dividend_yield: Option<f64>,
    /// Median P/E of the listed firms with positive earnings.
    pub median_pe: Option<f64>,
    /// Volume of the last 10 recorded days over their outstanding shares.
    pub turnover_10: Option<f64>,
}

/// # Build Overview
///
/// Builds the [MarketOverview] from the screen's [rows] and the aggregate
/// [days]. Unlisted firms are left out.
pub fn build_overview(rows: &[StockRow], days: &[StockOverviewDay]) -> MarketOverview {
    let listed: Vec<&StockRow> = rows.iter().filter(|r| r.listed).collect();
    let mut out = MarketOverview::default();
    let mut yield_cap = 0.0;
    let mut yield_weighted = 0.0;
    let mut pes = Vec::new();
    for r in &listed {
        match r.change {
            Some(c) if c > 1e-12 => out.advancers += 1,
            Some(c) if c < -1e-12 => out.decliners += 1,
            Some(_) => out.unchanged += 1,
            None => {}
        }
        if let Some(stage) = r.stage {
            if let Some(i) = RegistryStage::ALL.iter().position(|s| *s == stage) {
                out.stages[i] += 1;
            }
        }
        if let Some(y) = r.dividend_yield {
            if y.is_finite() && r.market_cap > 0.0 {
                yield_cap += r.market_cap;
                yield_weighted += y * r.market_cap;
            }
        }
        if let Some(pe) = r.pe {
            if pe.is_finite() && pe > 0.0 {
                pes.push(pe);
            }
        }
    }
    out.dividend_yield = (yield_cap > 0.0).then(|| yield_weighted / yield_cap);
    pes.sort_by(f64::total_cmp);
    out.median_pe = match pes.len() {
        0 => None,
        n if n % 2 == 1 => Some(pes[n / 2]),
        n => Some((pes[n / 2 - 1] + pes[n / 2]) / 2.0),
    };
    // Rank by a score, highest first, ties by name and firm id.
    let top = |score: &dyn Fn(&StockRow) -> Option<f64>| -> Vec<StockRow> {
        let mut v: Vec<(f64, &StockRow)> = listed.iter().filter_map(|r| score(r).filter(|s| s.is_finite() && *s > 0.0).map(|s| (s, *r))).collect();
        v.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()))
                .then_with(|| a.1.firm.cmp(&b.1.firm))
        });
        v.into_iter().take(TOP_COUNT).map(|(_, r)| r.clone()).collect()
    };
    out.gainers = top(&|r| r.change.filter(|c| *c > 1e-12));
    out.losers = top(&|r| r.change.filter(|c| *c < -1e-12).map(|c| -c));
    out.most_traded = top(&|r| Some(r.volume));
    if let Some(last) = days.last() {
        for d in days {
            if d.day <= last.day && last.day - d.day < LISTING_WINDOW_DAYS {
                out.listings_30 += d.listings;
                out.delistings_30 += d.delistings;
            }
        }
        let recent = &days[days.len().saturating_sub(VOLUME_WINDOW_DAYS)..];
        let outstanding: f64 = recent.iter().map(|d| d.outstanding).sum();
        if outstanding > 1e-12 {
            out.turnover_10 = Some(recent.iter().map(|d| d.volume).sum::<f64>() / outstanding);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stock_data::StockHistory;

    /// # Day Firm
    ///
    /// A listed firm's day for the tests.
    fn firm(firm: usize, price: f64, volume: f64, outstanding: f64) -> ListedFirmDay {
        ListedFirmDay { firm, price, volume, outstanding }
    }

    #[test]
    fn aggregate_day_sums_listed_firms_and_counts_transitions() {
        let mut h = StockOverviewHistory::default();
        h.push(1, &[firm(1, 2.0, 3.0, 10.0), firm(2, 4.0, 7.0, 30.0)]);
        let d = h.days[0];
        assert_eq!(d.index, 3.0);
        assert_eq!(d.market_cap, 140.0);
        assert_eq!(d.volume, 10.0);
        assert_eq!(d.outstanding, 40.0);
        assert_eq!(d.turnover(), Some(0.25));
        assert_eq!((d.listed, d.listings, d.delistings), (2, 0, 0));

        h.push(2, &[firm(2, 5.0, 0.0, 30.0), firm(3, 1.0, 0.0, 10.0), firm(4, 3.0, 0.0, 10.0)]);
        assert_eq!((h.days[1].listings, h.days[1].delistings), (2, 1));
        // A repeated capture compares with the day before, not the earlier capture.
        h.push(2, &[firm(1, 2.0, 1.0, 10.0), firm(2, 5.0, 0.0, 30.0), firm(3, 1.0, 0.0, 10.0)]);
        assert_eq!(h.days.len(), 2);
        assert_eq!((h.days[1].listings, h.days[1].delistings), (1, 0));
        h.push(3, &[]);
        assert_eq!((h.days[2].listed, h.days[2].listings, h.days[2].delistings), (0, 0, 3));
        assert_eq!(h.days[2].index, 0.0);
        assert_eq!(h.days[2].turnover(), None);
    }

    #[test]
    fn aggregate_history_is_capped_and_averages_ten_days() {
        let mut h = StockOverviewHistory::default();
        for day in 1..=210 {
            h.push(day, &[firm(1, 1.0, day as f64, 100.0)]);
            if day == 1 {
                assert_eq!(average_volume(&h.days), vec![1.0]);
            }
        }
        assert_eq!(h.days.len(), DETAIL_HISTORY_DAYS);
        assert_eq!(h.days[0].day, 11);
        assert_eq!(h.days.last().unwrap().day, 210);
        let avg = average_volume(&h.days);
        assert_eq!(avg.len(), 200);
        assert_eq!(avg[0], 11.0);
        assert_eq!(avg[199], 205.5);
    }

    #[test]
    fn overview_builds_breadth_rankings_stages_and_valuation() {
        let mut rows: Vec<StockRow> = (1..=7)
            .map(|i| StockRow {
                firm: i,
                name: format!("Firm {i}"),
                listed: true,
                stage: Some(if i <= 5 { RegistryStage::Retained80 } else { RegistryStage::Public0 }),
                volume: i as f64,
                market_cap: 100.0,
                ..Default::default()
            })
            .collect();
        let changes = [0.10, 0.05, 0.04, 0.0, -0.01, -0.20, -0.05];
        for (r, c) in rows.iter_mut().zip(changes) {
            r.change = Some(c);
        }
        rows[0].market_cap = 300.0;
        rows[0].dividend_yield = Some(0.10);
        rows[1].dividend_yield = Some(0.02);
        rows[0].pe = Some(10.0);
        rows[1].pe = Some(30.0);
        rows[2].pe = Some(20.0);
        rows[3].pe = Some(40.0);
        rows.push(StockRow {
            firm: 99,
            name: "Private".into(),
            listed: false,
            change: Some(5.0),
            volume: 1000.0,
            market_cap: 1000.0,
            dividend_yield: Some(1.0),
            pe: Some(1000.0),
            ..Default::default()
        });
        let days = vec![
            StockOverviewDay { day: 10, listings: 9, delistings: 9, ..Default::default() },
            StockOverviewDay { day: 11, listings: 2, delistings: 1, volume: 10.0, outstanding: 100.0, ..Default::default() },
            StockOverviewDay { day: 40, listings: 1, delistings: 3, volume: 20.0, outstanding: 200.0, ..Default::default() },
        ];
        let o = build_overview(&rows, &days);
        assert_eq!((o.advancers, o.decliners, o.unchanged), (3, 3, 1));
        assert_eq!(o.stages, [5, 0, 0, 0, 2]);
        assert_eq!((o.listings_30, o.delistings_30), (3, 4));
        let ids = |v: &[StockRow]| v.iter().map(|r| r.firm).collect::<Vec<_>>();
        assert_eq!(ids(&o.gainers), [1, 2, 3]);
        assert_eq!(ids(&o.losers), [6, 7, 5]);
        assert_eq!(ids(&o.most_traded), [7, 6, 5, 4, 3]);
        assert!((o.dividend_yield.unwrap() - (30.0 + 2.0) / 400.0).abs() < 1e-12);
        assert_eq!(o.median_pe, Some(25.0));
        assert!((o.turnover_10.unwrap() - 0.1).abs() < 1e-12);
        rows.truncate(1);
        rows[0].pe = Some(8.0);
        assert_eq!(build_overview(&rows, &days).median_pe, Some(8.0));
        assert_eq!(build_overview(&[], &[]), MarketOverview::default());
    }

    #[test]
    fn snapshot_history_matches_listed_screen_rows() {
        use simpler_economy::game::econ_module::{EconomicModule, ShareRegistry};
        let mut state = crate::scenario::load_example(0).expect("load example");
        for _ in 0..3 {
            state.advance_turn();
        }
        let first = StockHistory::record(&state, None, false);
        let ids: Vec<usize> = state.actors.firms.values().filter(|f| !f.is_dead() && !f.is_listed()).map(|f| f.id).take(2).collect();
        assert!(!ids.is_empty());
        for id in &ids {
            let f = state.actors.firms.get_mut(id).unwrap();
            f.econ_modules.push(EconomicModule::ShareRegistry(ShareRegistry::new(RegistryStage::Retained80, state.turn, 0, 0.0, 0, 0.0)));
        }
        state.turn += 1;
        let second = StockHistory::record(&state, Some(&first), false);
        let screen = second.screen(&state);
        let d = *screen.overview.last().unwrap();
        let listed: Vec<&StockRow> = screen.rows.iter().filter(|r| r.listed).collect();
        assert_eq!(d.listed, listed.len());
        assert_eq!(d.listings, ids.len());
        let cap: f64 = listed.iter().map(|r| r.market_cap).sum();
        let units: f64 = listed.iter().map(|r| r.shares_outstanding).sum();
        assert!((d.market_cap - cap).abs() < 1e-6);
        assert!((d.outstanding - units).abs() < 1e-6);
        // Removing a registry is a delisting.
        state.actors.firms.get_mut(&ids[0]).unwrap().econ_modules.retain(|m| !matches!(m, EconomicModule::ShareRegistry(_)));
        state.turn += 1;
        let third = StockHistory::record(&state, Some(&second), false);
        assert_eq!(third.overview.days.last().unwrap().delistings, 1);
        let restarted = StockHistory::record(&state, Some(&third), true);
        assert_eq!(restarted.overview.days.len(), 1);
    }
}
