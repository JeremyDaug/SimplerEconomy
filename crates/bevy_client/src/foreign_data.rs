//! # Foreign Data
//!
//! The read-only foreign exchange numbers the Foreign Exchange screen
//! shows, copied out of the play state by the sim thread.
//!
//! The daily history of every externally traded good (global and local
//! price, import and export units, the price band) and of the border
//! totals is recorded on every capture, so charts and averages are ready
//! when the screen opens. The screen's own rows and side panel are built
//! only while the screen is open, see [ForeignHistory::screen].

use std::collections::BTreeMap;
use std::sync::Arc;

use simpler_economy::game::good::PORT_HANDLING;
use simpler_economy::game::trade::is_tradeable;
use simpler_economy::playstate::PlayState;

use crate::sim_bridge::{DETAIL_HISTORY_DAYS, ROLLING_WINDOW_DAYS};

/// # Foreign Good Sample
///
/// One simulated day's record for one externally traded good.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForeignGoodSample {
    pub day: u64,
    /// The external (global) price that day.
    pub global_price: f64,
    /// The local market price that day.
    pub local_price: f64,
    /// Units imported that day.
    pub import_units: f64,
    /// Units exported that day.
    pub export_units: f64,
    /// Landed cost of one imported unit, from the day's price band.
    pub import_cost: f64,
    /// Net return of one exported unit, from the day's price band.
    pub export_net: f64,
}

/// # Foreign Day Sample
///
/// One simulated day's border totals.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForeignDaySample {
    pub day: u64,
    pub import_units: f64,
    pub export_units: f64,
    /// Imports at the external price, before transport and tariff.
    pub import_value: f64,
    /// Exports at the external price, before transport and tariff.
    pub export_value: f64,
    pub import_tariffs: f64,
    pub export_tariffs: f64,
    pub import_subventions: f64,
    pub export_subventions: f64,
    pub local_units: f64,
    pub foreign_units: f64,
    pub handling_units: f64,
    pub handling_paid: f64,
    pub crew_wages: f64,
    pub border_in: f64,
    pub border_out: f64,
}

/// # Foreign History
///
/// Daily foreign exchange history carried from snapshot to snapshot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForeignHistory {
    /// Whether the world trades across the border.
    pub enabled: bool,
    /// Per-good daily records, oldest first, up to [DETAIL_HISTORY_DAYS].
    pub goods: BTreeMap<usize, Vec<ForeignGoodSample>>,
    /// Daily border totals, oldest first, up to [DETAIL_HISTORY_DAYS].
    pub days: Vec<ForeignDaySample>,
}

/// # Foreign Good Row
///
/// One row of the Foreign Exchange table: today's values and the
/// [ROLLING_WINDOW_DAYS]-day averages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForeignGoodRow {
    pub good: usize,
    pub name: String,
    pub today: ForeignGoodSample,
    /// Averages over the last [ROLLING_WINDOW_DAYS] recorded days.
    pub avg: ForeignGoodSample,
}

/// # Foreign Screen Snapshot
///
/// Everything the Foreign Exchange screen shows, built only while it is
/// open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForeignScreenSnapshot {
    pub enabled: bool,
    pub rows: Vec<ForeignGoodRow>,
    pub today: ForeignDaySample,
    /// Border totals averaged over the last [ROLLING_WINDOW_DAYS] days.
    pub avg: ForeignDaySample,
    /// Daily border totals, oldest first.
    pub days: Vec<ForeignDaySample>,
    /// Per-good daily records, oldest first.
    pub goods: Arc<BTreeMap<usize, Vec<ForeignGoodSample>>>,
}

/// # Mean
///
/// The average of `values`, or 0 when there are none.
fn mean(values: impl Iterator<Item = f64> + Clone) -> f64 {
    let n = values.clone().count();
    if n == 0 { 0.0 } else { values.sum::<f64>() / n as f64 }
}

impl ForeignGoodSample {
    /// # Gap
    ///
    /// The local price less the global price.
    pub fn gap(&self) -> f64 {
        self.local_price - self.global_price
    }
}

impl ForeignDaySample {
    /// # Net Value
    ///
    /// Export value less import value.
    pub fn net_value(&self) -> f64 {
        self.export_value - self.import_value
    }

    /// # Average
    ///
    /// The field-by-field average of `days`.
    pub fn average(days: &[ForeignDaySample]) -> ForeignDaySample {
        ForeignDaySample {
            day: days.last().map_or(0, |d| d.day),
            import_units: mean(days.iter().map(|d| d.import_units)),
            export_units: mean(days.iter().map(|d| d.export_units)),
            import_value: mean(days.iter().map(|d| d.import_value)),
            export_value: mean(days.iter().map(|d| d.export_value)),
            import_tariffs: mean(days.iter().map(|d| d.import_tariffs)),
            export_tariffs: mean(days.iter().map(|d| d.export_tariffs)),
            import_subventions: mean(days.iter().map(|d| d.import_subventions)),
            export_subventions: mean(days.iter().map(|d| d.export_subventions)),
            local_units: mean(days.iter().map(|d| d.local_units)),
            foreign_units: mean(days.iter().map(|d| d.foreign_units)),
            handling_units: mean(days.iter().map(|d| d.handling_units)),
            handling_paid: mean(days.iter().map(|d| d.handling_paid)),
            crew_wages: mean(days.iter().map(|d| d.crew_wages)),
            border_in: mean(days.iter().map(|d| d.border_in)),
            border_out: mean(days.iter().map(|d| d.border_out)),
        }
    }
}

/// # Average Good Samples
///
/// The field-by-field average of the last [ROLLING_WINDOW_DAYS] of
/// `series`.
fn average_good(series: &[ForeignGoodSample]) -> ForeignGoodSample {
    let start = series.len().saturating_sub(ROLLING_WINDOW_DAYS);
    let tail = &series[start..];
    ForeignGoodSample {
        day: tail.last().map_or(0, |s| s.day),
        global_price: mean(tail.iter().map(|s| s.global_price)),
        local_price: mean(tail.iter().map(|s| s.local_price)),
        import_units: mean(tail.iter().map(|s| s.import_units)),
        export_units: mean(tail.iter().map(|s| s.export_units)),
        import_cost: mean(tail.iter().map(|s| s.import_cost)),
        export_net: mean(tail.iter().map(|s| s.export_net)),
    }
}

/// # Handling Price
///
/// Coin per unit of port handling: the market price of port handling.
/// The trade phase uses the cheapest posted offer when there is one, which
/// is not kept after the day.
fn handling_price(state: &PlayState) -> f64 {
    state.market.price(PORT_HANDLING)
}

impl ForeignHistory {
    /// # Record
    ///
    /// Appends today's foreign exchange record to the history carried by
    /// `previous`. A capture repeated on the same day replaces that day's
    /// samples, and a restarted world (no previous snapshot, or a day
    /// counter that went back) starts a new history.
    pub fn record(state: &PlayState, previous: Option<&ForeignHistory>, restarted: bool) -> ForeignHistory {
        let mut history = match previous {
            Some(p) if !restarted => p.clone(),
            _ => ForeignHistory::default(),
        };
        let Some(ext) = state.market.external.as_ref() else {
            return ForeignHistory::default();
        };
        history.enabled = true;
        let day = state.turn;
        let market = &state.market;
        let factuals = &state.factuals;
        let coin = market.principal().unwrap_or(usize::MAX);
        let nation = state.actors.nations.values().next();
        let handling = handling_price(state);
        for (&good, row) in ext.goods.iter() {
            let Some(spec) = factuals.get_good(good) else { continue };
            if !is_tradeable(factuals, market, good) {
                continue;
            }
            let (import_tariff, export_tariff) = nation.map_or((0.0, 0.0), |n| n.tariff_rates(good, &spec.categories));
            let (import_subvention, export_subvention) = nation
                .filter(|n| n.holding(coin) > 0.0)
                .map_or((0.0, 0.0), |n| n.subvention_rates(good, &spec.categories));
            let band = ext.band_with_subvention(
                good,
                import_tariff,
                export_tariff,
                import_subvention,
                export_subvention,
                handling,
                spec.bulk(),
            );
            let flow = ext.today.by_good.get(&good).copied().unwrap_or_default();
            let series = history.goods.entry(good).or_default();
            if series.last().is_some_and(|s| s.day == day) {
                series.pop();
            }
            series.push(ForeignGoodSample {
                day,
                global_price: row.price,
                local_price: market.price(good),
                import_units: flow.import_units,
                export_units: flow.export_units,
                import_cost: band.map_or(0.0, |b| b.import_cost),
                export_net: band.map_or(0.0, |b| b.export_net),
            });
            if series.len() > DETAIL_HISTORY_DAYS {
                let drop = series.len() - DETAIL_HISTORY_DAYS;
                series.drain(0..drop);
            }
        }
        let t = &ext.today;
        if history.days.last().is_some_and(|d| d.day == day) {
            history.days.pop();
        }
        history.days.push(ForeignDaySample {
            day,
            import_units: t.import_units,
            export_units: t.export_units,
            import_value: t.import_value,
            export_value: t.export_value,
            import_tariffs: t.import_tariffs,
            export_tariffs: t.export_tariffs,
            import_subventions: t.import_subventions,
            export_subventions: t.export_subventions,
            local_units: t.local_units,
            foreign_units: t.foreign_units,
            handling_units: t.handling_units,
            handling_paid: t.handling_paid,
            crew_wages: t.crew_wages,
            border_in: t.border_in_total(),
            border_out: t.border_out_total(),
        });
        if history.days.len() > DETAIL_HISTORY_DAYS {
            let drop = history.days.len() - DETAIL_HISTORY_DAYS;
            history.days.drain(0..drop);
        }
        history
    }

    /// # Screen
    ///
    /// Builds the Foreign Exchange screen's rows and side panel from this
    /// history and `state`, which names the goods.
    pub fn screen(&self, state: &PlayState) -> ForeignScreenSnapshot {
        let mut rows: Vec<ForeignGoodRow> = self
            .goods
            .iter()
            .filter_map(|(&good, series)| {
                let today = series.last()?.clone();
                Some(ForeignGoodRow {
                    good,
                    name: state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {good}")),
                    avg: average_good(series),
                    today,
                })
            })
            .collect();
        rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.good.cmp(&b.good)));
        let start = self.days.len().saturating_sub(ROLLING_WINDOW_DAYS);
        ForeignScreenSnapshot {
            enabled: self.enabled,
            rows,
            today: self.days.last().cloned().unwrap_or_default(),
            avg: ForeignDaySample::average(&self.days[start..]),
            days: self.days.clone(),
            goods: Arc::new(self.goods.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim_bridge::SimSnapshot;

    fn row(good: usize, name: &str, global: f64, local: f64, imports: f64, exports: f64) -> ForeignGoodRow {
        let today = ForeignGoodSample {
            day: 3,
            global_price: global,
            local_price: local,
            import_units: imports,
            export_units: exports,
            import_cost: global + 0.1,
            export_net: global - 0.1,
        };
        let mut avg = today.clone();
        avg.import_units = exports;
        avg.export_units = imports;
        ForeignGoodRow { good, name: name.into(), today, avg }
    }

    #[test]
    fn snapshot_records_external_goods_and_attaches_only_while_watched() {
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        for _ in 0..12 {
            state.advance_turn();
        }
        let mut snap = SimSnapshot::capture(&state, "Market Town", None);
        assert!(snap.foreign.is_none(), "screen data is not built while the screen is closed");
        assert!(snap.foreign_history.enabled, "firm_tester trades across the border");
        assert!(!snap.foreign_history.goods.is_empty());
        assert_eq!(snap.foreign_history.days.len(), 1);
        assert_eq!(snap.foreign_history.days[0].day, state.turn);

        snap.attach_foreign(&state, true);
        let screen = snap.foreign.clone().expect("watched screen data");
        assert!(screen.enabled);
        assert_eq!(screen.rows.len(), snap.foreign_history.goods.len());
        let names: Vec<String> = screen.rows.iter().map(|r| r.name.to_lowercase()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "rows start alphabetical");
        for r in &screen.rows {
            assert!((r.today.gap() - (r.today.local_price - r.today.global_price)).abs() < 1e-12);
            assert!(r.today.global_price.is_finite() && r.today.import_cost.is_finite());
        }
        // The band includes transport and handling, so the import cost sits
        // above the global price and the export return sits below it.
        assert!(screen.rows.iter().any(|r| r.today.import_cost > r.today.global_price));
        assert!(screen.rows.iter().any(|r| r.today.export_net < r.today.global_price));

        snap.attach_foreign(&state, false);
        assert!(snap.foreign.is_none(), "closing the screen drops its data");
    }

    #[test]
    fn history_grows_daily_is_capped_and_resets_with_the_world() {
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        let mut prev: Option<SimSnapshot> = None;
        for _ in 0..(DETAIL_HISTORY_DAYS + 3) {
            state.advance_turn();
            prev = Some(SimSnapshot::capture(&state, "Market Town", prev.as_ref()));
        }
        let snap = prev.unwrap();
        let longest = snap.foreign_history.goods.values().map(|h| h.len()).max().unwrap_or(0);
        assert_eq!(longest, DETAIL_HISTORY_DAYS);
        assert_eq!(snap.foreign_history.days.len(), DETAIL_HISTORY_DAYS);
        assert!(snap.foreign_history.goods.values().all(|h| h.windows(2).all(|w| w[1].day == w[0].day + 1)));

        // A second capture on the same day replaces that day instead of adding one.
        let again = SimSnapshot::capture(&state, "Market Town", Some(&snap));
        assert_eq!(again.foreign_history.days.len(), DETAIL_HISTORY_DAYS);
        assert_eq!(again.foreign_history.days.last().unwrap().day, state.turn);

        let fresh = SimSnapshot::capture(&state, "Market Town", None);
        assert_eq!(fresh.foreign_history.days.len(), 1);
    }

    #[test]
    fn rolling_average_uses_the_last_window() {
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        let mut prev: Option<SimSnapshot> = None;
        for _ in 0..15 {
            state.advance_turn();
            prev = Some(SimSnapshot::capture(&state, "Market Town", prev.as_ref()));
        }
        let mut snap = prev.unwrap();
        snap.attach_foreign(&state, true);
        let screen = snap.foreign.unwrap();
        let (good, series) = snap.foreign_history.goods.iter().next().unwrap();
        let row = screen.rows.iter().find(|r| r.good == *good).unwrap();
        let tail = &series[series.len() - ROLLING_WINDOW_DAYS..];
        let want = tail.iter().map(|s| s.global_price).sum::<f64>() / tail.len() as f64;
        assert!((row.avg.global_price - want).abs() < 1e-9);
        assert_eq!(row.today, *series.last().unwrap());
    }

    #[test]
    fn a_world_without_an_external_market_has_no_foreign_rows() {
        let mut state = crate::scenario::load_example(0).expect("load firm_tester");
        state.advance_turn();
        state.market.external = None;
        let mut snap = SimSnapshot::capture(&state, "Market Town", None);
        assert!(!snap.foreign_history.enabled);
        assert!(snap.foreign_history.goods.is_empty());
        snap.attach_foreign(&state, true);
        let screen = snap.foreign.unwrap();
        assert!(!screen.enabled);
        assert!(screen.rows.is_empty());
    }

    #[test]
    fn sorting_defaults_to_name_and_orders_every_column() {
        let rows = vec![
            row(1, "wood", 2.0, 3.0, 5.0, 1.0),
            row(2, "Bread", 4.0, 1.0, 0.0, 8.0),
            row(3, "cotton", 1.0, 1.5, 2.0, 2.0),
        ];
        let mut state = crate::foreign_exchange::ForeignExchangeState::default();
        assert_eq!(state.sort_col, crate::foreign_exchange::ForeignSortCol::Name);
        assert!(state.sort_asc);
        let names = |state: &crate::foreign_exchange::ForeignExchangeState| {
            crate::foreign_exchange::sorted_rows(&rows, state).iter().map(|r| r.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(&state), vec!["Bread", "cotton", "wood"]);

        state.toggle_sort(crate::foreign_exchange::ForeignSortCol::Global);
        assert!(!state.sort_asc, "a number column starts descending");
        assert_eq!(names(&state), vec!["Bread", "wood", "cotton"]);
        state.toggle_sort(crate::foreign_exchange::ForeignSortCol::Global);
        assert_eq!(names(&state), vec!["cotton", "wood", "Bread"]);

        state.toggle_sort(crate::foreign_exchange::ForeignSortCol::Gap);
        // gap = local - global: wood 1, cotton 0.5, Bread -3. Descending.
        assert_eq!(names(&state), vec!["wood", "cotton", "Bread"]);

        state.use_daily = true;
        state.toggle_sort(crate::foreign_exchange::ForeignSortCol::Imports);
        assert_eq!(names(&state), vec!["wood", "cotton", "Bread"]);
        state.use_daily = false;
        // Averages swap the import and export units of these rows.
        assert_eq!(names(&state), vec!["Bread", "cotton", "wood"]);
    }

    #[test]
    fn volume_sorting_uses_imports_plus_exports_in_each_mode() {
        let mut rows = vec![
            row(1, "wood", 1.0, 1.0, 5.0, 1.0),
            row(2, "Bread", 1.0, 1.0, 0.0, 8.0),
            row(3, "cotton", 1.0, 1.0, 2.0, 2.0),
        ];
        rows[0].avg.import_units = 20.0;
        rows[0].avg.export_units = 3.0;
        rows[1].avg.import_units = 1.0;
        rows[1].avg.export_units = 1.0;
        rows[2].avg.import_units = 4.0;
        rows[2].avg.export_units = 4.0;
        let mut state = crate::foreign_exchange::ForeignExchangeState::default();
        state.toggle_sort(crate::foreign_exchange::ForeignSortCol::Volume);
        let names = |s: &crate::foreign_exchange::ForeignExchangeState| {
            crate::foreign_exchange::sorted_rows(&rows, s).iter().map(|r| r.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(&state), vec!["wood", "cotton", "Bread"]);
        state.use_daily = true;
        assert_eq!(names(&state), vec!["Bread", "wood", "cotton"]);
        state.toggle_sort(crate::foreign_exchange::ForeignSortCol::Volume);
        assert_eq!(names(&state), vec!["cotton", "wood", "Bread"]);
    }

}
