//! Value types of the border: one good's external row, flows, the day's
//! statistics, price bands and trade opportunities.

use std::collections::BTreeMap;

/// One good's live external price.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalGood {
    /// The price the walk reverts to.
    pub base_price: f64,
    /// Today's price, in the principal currency.
    pub price: f64,
    /// This good's transport rate, each way.
    pub transport_rate: f64,
    /// Daily net volume this good's global market absorbs before price
    /// movement accelerates.
    /// TODO(future): link to `globe_stats` global production and consumption.
    pub capacity: f64,
    /// Active random momentum values for the 3 refresh-interval layers.
    pub momentum: [f64; 3],
}

impl ExternalGood {
    /// Creates a live external good starting at `base_price` with zero momentum.
    pub fn new(base_price: f64, transport_rate: f64, capacity: f64) -> Self {
        Self { base_price, price: base_price, transport_rate, capacity, momentum: [0.0; 3] }
    }
}

/// One good's trade in a day, in units.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GoodFlow {
    pub import_units: f64,
    pub export_units: f64,
}

/// # Trade Day Stats
///
/// What crossed the border in one day, or over many days when summed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TradeDayStats {
    /// Units imported.
    pub import_units: f64,
    /// Units exported.
    pub export_units: f64,
    /// Imports at the external price, before transport and tariff.
    pub import_value: f64,
    /// Exports at the external price, before transport and tariff.
    pub export_value: f64,
    /// Tariff coin the nation took on imports.
    pub import_tariffs: f64,
    /// Tariff coin the nation took on exports.
    pub export_tariffs: f64,
    /// Subvention coin the nation paid traders on imports.
    pub import_subventions: f64,
    /// Subvention coin the nation paid traders on exports.
    pub export_subventions: f64,
    /// Units traded by local merchants.
    pub local_units: f64,
    /// Units traded by foreign traders.
    pub foreign_units: f64,
    /// Port handling units bought.
    pub handling_units: f64,
    /// Coin paid to docks for port handling.
    pub handling_paid: f64,
    /// Coin paid to local crews, by local merchants.
    pub crew_wages: f64,
    /// Coin that came in from the border, by currency good.
    pub border_in: BTreeMap<usize, f64>,
    /// Coin that left over the border, by currency good.
    pub border_out: BTreeMap<usize, f64>,
    /// Each good's units, by good id.
    pub by_good: BTreeMap<usize, GoodFlow>,
}

impl TradeDayStats {
    /// # Foreign Share
    ///
    /// The share of traded units foreign traders moved. 0 with no trade.
    pub fn foreign_share(&self) -> f64 {
        let total = self.local_units + self.foreign_units;
        if total > 0.0 { self.foreign_units / total } else { 0.0 }
    }

    /// # Border In Total
    ///
    /// All coin that came in, over every currency.
    pub fn border_in_total(&self) -> f64 {
        self.border_in.values().sum()
    }

    /// # Border Out Total
    ///
    /// All coin that left, over every currency.
    pub fn border_out_total(&self) -> f64 {
        self.border_out.values().sum()
    }

    /// # Add
    ///
    /// Adds `other` into these totals.
    pub fn add(&mut self, other: &TradeDayStats) {
        self.import_units += other.import_units;
        self.export_units += other.export_units;
        self.import_value += other.import_value;
        self.export_value += other.export_value;
        self.import_tariffs += other.import_tariffs;
        self.export_tariffs += other.export_tariffs;
        self.import_subventions += other.import_subventions;
        self.export_subventions += other.export_subventions;
        self.local_units += other.local_units;
        self.foreign_units += other.foreign_units;
        self.handling_units += other.handling_units;
        self.handling_paid += other.handling_paid;
        self.crew_wages += other.crew_wages;
        for (&coin, &units) in &other.border_in {
            *self.border_in.entry(coin).or_insert(0.0) += units;
        }
        for (&coin, &units) in &other.border_out {
            *self.border_out.entry(coin).or_insert(0.0) += units;
        }
        for (&good, flow) in &other.by_good {
            let row = self.by_good.entry(good).or_default();
            row.import_units += flow.import_units;
            row.export_units += flow.export_units;
        }
    }
}

/// Which way a good crosses the border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradeDirection {
    Import,
    Export,
}

/// # Price Band
///
/// The prices a local price floats within for one good.
///
/// `import_cost = ext * (1 + transport + import_tariff - import_subvention) +
/// handling_price * handling_units` and
/// `export_net = ext * (1 - transport - export_tariff + export_subvention) -
/// handling_price * handling_units`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PriceBand {
    /// The external price.
    pub ext_price: f64,
    /// Transport share, each way.
    pub transport_rate: f64,
    /// Tariff share on an import.
    pub import_tariff: f64,
    /// Tariff share on an export.
    pub export_tariff: f64,
    /// Subvention share the treasury pays on an import (mirror of the tariff).
    pub import_subvention: f64,
    /// Subvention share the treasury pays on an export.
    pub export_subvention: f64,
    /// Units of port handling one unit of the good needs.
    pub handling_units: f64,
    /// Coin per unit of port handling.
    pub handling_price: f64,
    /// What an importer pays to land one unit here, the local price above
    /// which importing pays.
    pub import_cost: f64,
    /// What an exporter nets from one unit, the local price under which
    /// exporting pays.
    pub export_net: f64,
}

impl PriceBand {
    /// What an import costs per unit before the port fee: outside price,
    /// transport and tariff, less the subvention. Never below 0.
    pub fn import_before_fee(&self) -> f64 {
        self.ext_price * (1.0 + self.transport_rate + self.import_tariff - self.import_subvention).max(0.0)
    }

    /// What an export nets per unit before the port fee: outside price less
    /// transport and tariff, plus the subvention.
    pub fn export_before_fee(&self) -> f64 {
        self.ext_price * (1.0 - self.transport_rate - self.export_tariff + self.export_subvention)
    }
}

/// One good's chance to trade today.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opportunity {
    pub good: usize,
    pub direction: TradeDirection,
    /// How far the local price is outside the band, as a share of the edge.
    pub gap: f64,
    /// The local price.
    pub local_price: f64,
    /// The band.
    pub band: PriceBand,
    /// Whole units the day's depth lets be traded.
    pub units: f64,
}

impl Opportunity {
    /// Local crew cost of landing or shipping one unit: its port handling
    /// units times `crew_per_handling` days of crew time at `time_price`.
    pub fn crew_cost(&self, crew_per_handling: f64, time_price: f64) -> f64 {
        self.band.handling_units * crew_per_handling * time_price
    }

    /// What one unit costs a trader to trade, all in: for an import the
    /// landed cost (outside price, transport, tariff, handling fee) plus the
    /// local crew; for an export the local purchase price plus the export
    /// tariff, handling fee and local crew.
    pub fn unit_cost(&self, crew_per_handling: f64, time_price: f64) -> f64 {
        let crew = self.crew_cost(crew_per_handling, time_price);
        match self.direction {
            TradeDirection::Import => self.band.import_cost + crew,
            TradeDirection::Export => {
                self.local_price
                    + self.band.ext_price * self.band.export_tariff
                    + self.band.handling_price * self.band.handling_units
                    + crew
            }
        }
        .max(0.0)
    }

    /// Net coin one unit earns the trader after every cost in
    /// [`Self::unit_cost`]: the local price less that cost for an import, the
    /// outside price less transport (what the outside pays) less that cost for an export.
    pub fn unit_profit(&self, crew_per_handling: f64, time_price: f64) -> f64 {
        let cost = self.unit_cost(crew_per_handling, time_price);
        match self.direction {
            TradeDirection::Import => self.local_price - cost,
            TradeDirection::Export => {
                self.band.ext_price * (1.0 - self.band.transport_rate + self.band.export_subvention) - cost
            }
        }
    }
}
