//! Foreign Trade window: the external market, border merchants, sovereign
//! foreign debt, and charters with their coverage.

use super::*;
use simpler_economy::game::module::Module;

impl Visualizer {
    pub(super) fn show_trade_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_trade;
        egui::Window::new("Foreign Trade")
            .open(&mut open)
            .default_width(980.0)
            .default_height(700.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("trade_body")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.trade_body(ui));
            });
        self.show_trade = open;
    }

    fn trade_body(&mut self, ui: &mut egui::Ui) {
        let state = &self.state;
        let rel = &state.market.relations;
        let mut open_firm: Option<usize> = None;

        ui.strong("Sovereign foreign debt");
        let mut nation_ids: Vec<usize> = state.actors.nations.keys().copied().collect();
        nation_ids.sort_unstable();
        if nation_ids.is_empty() {
            ui.label("  (no nations yet)");
        }
        let scale = state.factuals.config.relations.foreign_debt_rep_scale;
        for nid in nation_ids {
            let n = &state.actors.nations[&nid];
            let foreign_rep = rel.foreign_reputation(Actor::Nation(nid));
            let eff = rel.effective_foreign_reputation(Actor::Nation(nid));
            ui.label(format!("{} (id {nid})", n.name));
            ui.label(format!(
                "  Foreign debt {:.1} @ {:.3}%/d | Base risk multiplier {:.3} | With reputation {:.3}",
                n.foreign_debt,
                n.foreign_rate * 100.0,
                n.foreign_risk_multiplier(),
                n.foreign_risk_multiplier_with_reputation(eff, scale),
            ));
            ui.label(format!(
                "  Foreign reputation {:.3} (effective {:.3}) | Bonds {:.1} | Printed debt {:.1} | Total debt {:.1}",
                foreign_rep, eff, n.bonds_principal(), n.debt, n.total_debt()
            ));
        }

        ui.separator();
        ui.strong("External market");
        match &state.market.external {
            None => {
                if state.factuals.external_market.is_some() {
                    ui.label("  Trade is enabled but the external market starts on the first trade day.");
                } else {
                    ui.label("  No external market (foreign trade is off).");
                }
            }
            Some(ext) => {
                ui.label(format!(
                    "Days traded {} | Transport rate {:.3} | Trade imbalance {:.2} | Rolling border in {:.1}, out {:.1} | Last trade potential {:.1}",
                    ext.days, ext.transport_rate, ext.trade_imbalance, ext.rolling_border_in, ext.rolling_border_out, ext.last_trade_potential
                ));
                for (name, t) in [("Today", &ext.today), ("All time", &ext.total)] {
                    ui.label(format!(
                        "{name}: imports {:.1} units ({:.1} coin), exports {:.1} units ({:.1} coin) | Tariffs in {:.2}, out {:.2} | Subventions in {:.2}, out {:.2} | Handling {:.1} ({:.2} paid), crew wages {:.2}",
                        t.import_units, t.import_value, t.export_units, t.export_value, t.import_tariffs, t.export_tariffs, t.import_subventions, t.export_subventions, t.handling_units, t.handling_paid, t.crew_wages
                    ));
                }
                egui::Grid::new("external_goods").striped(true).show(ui, |ui| {
                    for h in ["Good", "Border price", "Base price", "Local price", "Capacity", "Imports today", "Exports today", "Imports total", "Exports total"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for (&g, eg) in &ext.goods {
                        ui.label(good_name(state, g));
                        ui.label(format!("{:.3}", eg.price));
                        ui.label(format!("{:.3}", eg.base_price));
                        ui.label(format!("{:.3}", state.market.price(g)));
                        ui.label(format!("{:.1}", eg.capacity));
                        let today = ext.today.by_good.get(&g);
                        let total = ext.total.by_good.get(&g);
                        ui.label(format!("{:.1}", today.map(|f| f.import_units).unwrap_or(0.0)));
                        ui.label(format!("{:.1}", today.map(|f| f.export_units).unwrap_or(0.0)));
                        ui.label(format!("{:.1}", total.map(|f| f.import_units).unwrap_or(0.0)));
                        ui.label(format!("{:.1}", total.map(|f| f.export_units).unwrap_or(0.0)));
                        ui.end_row();
                    }
                });
                ui.strong(format!("Opportunities ({})", ext.opportunities.len()));
                if ext.opportunities.is_empty() {
                    ui.label("  (none)");
                }
                for o in ext.opportunities.iter().take(40) {
                    ui.label(format!(
                        "  {} {:?} gap {:.3} local {:.3} units {:.1}",
                        good_name(state, o.good), o.direction, o.gap, o.local_price, o.units
                    ));
                }
            }
        }

        ui.separator();
        let border: Vec<usize> = common::live_firms(state)
            .into_iter()
            .filter(|id| state.actors.firms[id].is_border_merchant())
            .collect();
        ui.strong(format!("Border merchants ({})", border.len()));
        if border.is_empty() {
            ui.label("  (none)");
        } else {
            egui::Grid::new("border_merchants").striped(true).show(ui, |ui| {
                for h in ["Firm", "Kind", "Imported", "Exported", "Idle", "Coin"] {
                    ui.strong(h);
                }
                ui.end_row();
                for id in border {
                    let f = &state.actors.firms[&id];
                    let Some(m) = f.border_merchant() else { continue };
                    if ui.link(common::firm_name(state, id)).clicked() {
                        open_firm = Some(id);
                    }
                    ui.label(if m.foreign { "foreign trader" } else { "local border merchant" });
                    ui.label(format!("{:.1}", m.imported));
                    ui.label(format!("{:.1}", m.exported));
                    ui.label(format!("{}d / {}", m.idle_days, m.idle_limit));
                    ui.label(format!("{:.1}", firm_coin(state, f)));
                    ui.end_row();
                }
            });
        }

        ui.separator();
        ui.strong("Charters, monopoly charters, and tariffs");
        let graph = common::ownership_graph(state);
        let mut any = false;
        let mut rows: Vec<(String, &Module)> = Vec::new();
        for n in state.actors.nations.values() {
            for m in &n.modules {
                rows.push((format!("{} (nation)", n.name), m));
            }
        }
        for (id, data) in &state.factuals.institutions {
            for m in &data.modules {
                rows.push((format!("{} (institution {id})", data.name), m));
            }
        }
        for (owner, m) in rows {
            match m {
                Module::Charter { holders, .. } => {
                    any = true;
                    ui.label(format!("{owner}: {}", module_summary(state, m)));
                    for h in holders {
                        if let Actor::Firm(fid) = *h {
                            let covered: Vec<String> = graph.charter_covered_firms(fid).into_iter().filter(|&c| c != fid).map(|c| common::firm_name(state, c)).collect();
                            ui.label(format!(
                                "    holder {} covers: {}",
                                common::firm_name(state, fid),
                                if covered.is_empty() { "(only itself)".to_string() } else { covered.join(", ") }
                            ));
                        }
                    }
                }
                Module::MonopolyCharter { holder, .. } => {
                    any = true;
                    ui.label(format!("{owner}: {}", module_summary(state, m)));
                    if let Actor::Firm(fid) = *holder {
                        let covered: Vec<String> = graph.charter_covered_firms(fid).into_iter().filter(|&c| c != fid).map(|c| common::firm_name(state, c)).collect();
                        ui.label(format!(
                            "    holder {} covers: {}",
                            common::firm_name(state, fid),
                            if covered.is_empty() { "(only itself)".to_string() } else { covered.join(", ") }
                        ));
                    }
                }
                Module::Tariff { .. } => {
                    any = true;
                    ui.label(format!("{owner}: {}", module_summary(state, m)));
                }
                _ => {}
            }
        }
        if !any {
            ui.label("  (no charters, monopolies, or tariffs)");
        }

        if let Some(id) = open_firm {
            self.open_firm_popup(id);
        }
    }
}
