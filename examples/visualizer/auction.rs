//! Goods window: the Auction and Currency tabs and the auction owners section.

use super::*;

impl Visualizer {
    /// Auction goods and who holds them.
    pub(super) fn auction_owners_section(&self, ui: &mut egui::Ui) {
        let auctioned: Vec<usize> = self.state.factuals.each_good()
            .filter(|g| g.is_auctioned() || g.is_share())
            .map(|g| g.id)
            .collect();
        if auctioned.is_empty() {
            ui.label("No auction goods.");
            return;
        }
        egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
            for &good in &auctioned {
                let name = self.state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {good}"));
                let price = self.state.market.price(good);
                ui.separator();
                ui.label(format!("{name} (id {good}) — price {price:.2}"));
                let mut holders: Vec<(String, f64)> = Vec::new();
                for (&pid, pop) in &self.state.actors.pops {
                    let held = pop.holding(good);
                    if held >= 1.0 {
                        holders.push((format!("pop {pid}"), held));
                    }
                }
                for (&fid, firm) in &self.state.actors.firms {
                    let held = firm.holding(good);
                    if held >= 1.0 {
                        holders.push((format!("firm {fid} (treasury)"), held));
                    }
                }
                holders.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                if holders.is_empty() {
                    ui.label("  nobody holds it");
                } else {
                    for (who, qty) in holders {
                        ui.label(format!("  {who}: {qty:.0}"));
                    }
                }
            }
        });
    }

    /// # Goods Table Section
    ///
    /// The goods table, with its sticky header and sort buttons.
    ///
    /// The search box is here so it comes along when the table is popped.
    /// Left-click a name to select it. Right-click hides it.
    /// Currency tab: coin charts and the active currencies.
    pub(super) fn currency_tab(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
        self.coin_section(ui, size);
        ui.separator();
        let currencies: Vec<usize> = self.state.market.currencies().to_vec();
        if currencies.is_empty() {
            ui.label("No currencies.");
            return;
        }
        ui.label("Active currencies");
        egui::Grid::new("currency_table").striped(true).min_col_width(80.0).show(ui, |ui| {
            for h in ["Currency", "Price", "Held (pops)", "Held (firms)", "Offered"] {
                ui.label(h);
            }
            ui.end_row();
            for &id in &currencies {
                let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
                let price = self.state.market.price(id);
                let mut pops = 0.0;
                let mut firms = 0.0;
                for pop in self.state.actors.pops.values() { pops += pop.holding(id); }
                for firm in self.state.actors.firms.values() { firms += firm.holding(id); }
                let offered = self.state.market.goods.get(&id).map(|r| r.offered).unwrap_or(0.0);
                if ui.small_button(&name).clicked() { self.selected_good = Some(id); }
                ui.label(format!("{price:.3}"));
                ui.label(format!("{pops:.0}"));
                ui.label(format!("{firms:.0}"));
                ui.label(format!("{offered:.0}"));
                ui.end_row();
            }
        });
        if let Some(id) = self.selected_good {
            if currencies.contains(&id) {
                if let Some(hist) = self.history.get(&id) {
                    let hist: Vec<_> = hist.iter().cloned().collect();
                    ui.separator();
                    ui.horizontal(|ui| {
                        self.chart(ui, ChartSpec::lines(format!("cur/{id}/price"), "Price", vec![
                            Series::new(id, "price", hist.iter().map(|d| (d.day, d.price)).collect()),
                        ]).size(size));
                        self.chart(ui, ChartSpec::lines(format!("cur/{id}/volume"), "Volume", vec![
                            Series::new(id, "traded", hist.iter().map(|d| (d.day, d.trade)).collect()),
                        ]).size(size));
                    });
                }
            }
        }
    }

    /// Auction goods tab: combined charts, detail above the table.
    pub(super) fn auction_tab(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
        let auctioned: Vec<usize> = self.state.factuals.each_good()
            .filter(|g| (g.is_auctioned() || g.is_share()) && g.id != simpler_economy::game::good::SHARE_BASE)
            .map(|g| g.id)
            .collect();
        if auctioned.is_empty() {
            ui.label("No auction goods.");
            return;
        }
        // Combined charts
        let price_series: Vec<Series> = auctioned.iter().filter_map(|&id| {
            let hist = self.history.get(&id)?;
            let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
            Some(Series::new(id, &name, hist.iter().map(|d| (d.day, d.price)).collect()))
        }).collect();
        let vol_series: Vec<Series> = auctioned.iter().filter_map(|&id| {
            let hist = self.history.get(&id)?;
            let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
            Some(Series::new(id, &name, hist.iter().map(|d| (d.day, d.trade)).collect()))
        }).collect();
        let _rev_series: Vec<Series> = auctioned.iter().map(|&id| {
            let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
            let points: Vec<(u64, f64)> = self.history.get(&id)
                .map(|h| h.iter().map(|d| (d.day, d.price)).collect())
                .unwrap_or_default();
            Series::new(id, &name, points)
        }).collect();
        ui.horizontal(|ui| {
            if !price_series.is_empty() {
                let spec = ChartSpec::lines("auction/prices", "Prices", price_series).size(size).clickable();
                let action = self.chart(ui, spec);
                self.handle_chart(action);
            }
            if !vol_series.is_empty() {
                self.chart(ui, ChartSpec::lines("auction/volume", "Volume traded", vol_series).size(size));
            }
        });
        // Detail for selected, above the table
        if let Some(id) = self.selected_good {
            if auctioned.contains(&id) {
                ui.separator();
                let name = self.state.factuals.get_good(id).map(|g| g.name.clone()).unwrap_or_else(|| format!("{id}"));
                ui.horizontal(|ui| {
                    ui.label(format!("{name}"));
                    ui.label(format!("price {:.2}", self.state.market.price(id)));
                    ui.label(format!("revenue {:.1}", self.auction_revenue(id)));
                });
                if let Some(hist) = self.history.get(&id) {
                    let hist: Vec<_> = hist.iter().cloned().collect();
                    ui.horizontal(|ui| {
                        self.chart(ui, ChartSpec::lines(format!("auction/{id}/price"), "Price", vec![
                            Series::new(id, "price", hist.iter().map(|d| (d.day, d.price)).collect()),
                        ]).size(size));
                        self.chart(ui, ChartSpec::lines(format!("auction/{id}/volume"), "Volume", vec![
                            Series::new(id, "traded", hist.iter().map(|d| (d.day, d.trade)).collect()),
                        ]).size(size));
                    });
                }
                if let Some(rec) = self.state.market.auction_records.get(&id) {
                    let hist: Vec<_> = rec.history.iter().cloned().collect();
                    ui.label(format!("revenue {:.2}  liquidation {:.1}  trend {:.3}", rec.revenue, rec.liquidation, rec.trend));
                    if !hist.is_empty() {
                        ui.horizontal(|ui| {
                            self.chart(ui, ChartSpec::lines(format!("auction/{id}/revenue"), "Revenue", vec![
                                Series::new(id, "revenue", hist.iter().map(|d| (d.day, d.revenue)).collect()),
                            ]).size(size));
                            self.chart(ui, ChartSpec::lines(format!("auction/{id}/liq"), "Liquidation", vec![
                                Series::new(id, "liquidation", hist.iter().map(|d| (d.day, d.liquidation)).collect()),
                            ]).size(size));
                        });
                    }
                }
                // Owners
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label("Owners:");
                        egui::Grid::new(format!("owners_{id}")).striped(true).min_col_width(60.0).show(ui, |ui| {
                            ui.label("actor"); ui.label("held"); ui.end_row();
                            for (pid, pop) in &self.state.actors.pops {
                                let held = pop.holding(id);
                                if held >= 1.0 {
                                    ui.label(format!("pop {pid}"));
                                    ui.label(format!("{held:.0}"));
                                    ui.end_row();
                                }
                            }
                            for (fid, firm) in &self.state.actors.firms {
                                let held = firm.holding(id);
                                if held >= 1.0 {
                                    ui.label(format!("firm {fid}"));
                                    ui.label(format!("{held:.0}"));
                                    ui.end_row();
                                }
                            }
                        });
                    });
                    ui.vertical(|ui| {
                        ui.label("Bids and asks:");
                        let h = size.y * 2.0;
                        egui::ScrollArea::vertical().id_salt(format!("ba_scroll_{id}")).max_height(h).show(ui, |ui| {
                        egui::Grid::new(format!("ba_{id}")).striped(true).min_col_width(60.0).show(ui, |ui| {
                            ui.label("actor"); ui.label("bid"); ui.label("ask"); ui.end_row();
                            for (pid, pop) in &self.state.actors.pops {
                                if let Some(note) = pop.auction_notes.get(&id) {
                                    if note.bid > 0.0 || note.ask > 0.0 {
                                        ui.label(format!("pop {pid}"));
                                        ui.label(format!("{:.2}", note.bid));
                                        ui.label(format!("{:.2}", note.ask));
                                        ui.end_row();
                                    }
                                }
                            }
                            for (fid, firm) in &self.state.actors.firms {
                                if let Some(note) = firm.auction_notes.get(&id) {
                                    if note.bid > 0.0 || note.ask > 0.0 {
                                        ui.label(format!("firm {fid}"));
                                        ui.label(format!("{:.2}", note.bid));
                                        ui.label(format!("{:.2}", note.ask));
                                        ui.end_row();
                                    }
                                }
                            }
                        });
                        }); // scroll
                    });
                });
            }
        }
        ui.separator();
        // Summary table
        egui::Grid::new("auction_summary").striped(true).min_col_width(80.0).show(ui, |ui| {
            for h in ["Good", "Price", "Volume", "Revenue", "Liquidation", "Trend", "Bids", "Asks"] {
                ui.label(h);
            }
            ui.end_row();
            for &good in &auctioned {
                let name = self.state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_else(|| format!("{good}"));
                let price = self.state.market.price(good);
                let volume = self.history.get(&good).and_then(|h| h.back()).map(|d| d.trade).unwrap_or(0.0);
                let revenue = self.auction_revenue(good);
                let rec = self.state.market.auction_records.get(&good);
                let liq = rec.map(|r| r.liquidation).unwrap_or(0.0);
                let trend = rec.map(|r| r.trend).unwrap_or(0.0);
                let mut bids = 0;
                let mut asks = 0;
                for pop in self.state.actors.pops.values() {
                    if let Some(note) = pop.auction_notes.get(&good) {
                        if note.bid > 0.0 { bids += 1; }
                        if note.ask > 0.0 { asks += 1; }
                    }
                }
                for firm in self.state.actors.firms.values() {
                    if let Some(note) = firm.auction_notes.get(&good) {
                        if note.bid > 0.0 { bids += 1; }
                        if note.ask > 0.0 { asks += 1; }
                    }
                }
                if ui.small_button(&name).clicked() {
                    self.selected_good = Some(good);
                }
                ui.label(format!("{price:.2}"));
                ui.label(format!("{volume:.0}"));
                ui.label(format!("{revenue:.1}"));
                ui.label(format!("{liq:.1}"));
                ui.label(format!("{trend:.3}"));
                ui.label(format!("{bids}"));
                ui.label(format!("{asks}"));
                ui.end_row();
            }
        });
    }

        /// Revenue for one auction good today.
    ///
    /// Land: sum of each holder's daily land-use stream times units held.
    /// Shares: the dividend the firm paid today.
    pub(super) fn auction_revenue(&self, good: usize) -> f64 {
        let is_share = self.state.factuals.get_good(good).is_some_and(|g| g.is_share());
        if is_share {
            let firm_id = good.saturating_sub(simpler_economy::game::good::SHARE_BASE);
            return self.state.actors.firms.get(&firm_id).map(|f| f.budget.dividend).unwrap_or(0.0);
        }
        // Land and other auctioned goods: daily stream from notes times held.
        let mut total = 0.0;
        for pop in self.state.actors.pops.values() {
            let held = pop.holding(good);
            if held > 0.0 {
                if let Some(note) = pop.auction_notes.get(&good) {
                    total += note.daily * held;
                }
            }
        }
        for firm in self.state.actors.firms.values() {
            let held = firm.holding(good);
            if held > 0.0 {
                if let Some(note) = firm.auction_notes.get(&good) {
                    total += note.daily * held;
                }
            }
        }
        total
    }
}
