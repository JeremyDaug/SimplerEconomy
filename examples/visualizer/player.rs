//! Player control window: the player's pop and firm.

use super::*;
use simpler_economy::game::econ_module::ProductionLine;
use simpler_economy::game::firm::{optional_goods, PriceMode};

impl Visualizer {
    pub(super) fn show_player_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_player;
        egui::Window::new("Player")
            .open(&mut open)
            .default_width(550.0)
            .default_height(700.0)
            .show(ctx, |ui| {
                self.player_body(ui);
            });
        self.show_player = open;
    }

    fn player_body(&mut self, ui: &mut egui::Ui) {
        let pop_id = self.state.player_pop;
        let firm_id = self.state.player_firm;
        if pop_id.is_none() && firm_id.is_none() {
            ui.label("No player seeded.");
            return;
        }
        egui::ScrollArea::vertical().id_salt("player_body").show(ui, |ui| {
            if let Some(id) = pop_id {
                self.player_pop_panel(ui, id);
            }
            ui.separator();
            if let Some(id) = firm_id {
                self.player_firm_panel(ui, id);
            }
        });
    }

    fn player_pop_panel(&mut self, ui: &mut egui::Ui, id: usize) {
        ui.heading(format!("Pop {id}"));
        let Some(pop) = self.state.actors.pops.get(&id) else {
            ui.label("Pop missing.");
            return;
        };
        ui.label(format!("Households: {:.0}", pop.demographics.household.count));
        let coin = self.state.market.principal().and_then(|c| pop.property.get(&c).map(|r| r.quantity)).unwrap_or(0.0);
        ui.label(format!("Coin: {:.1}", coin));
    }

    fn player_firm_panel(&mut self, ui: &mut egui::Ui, id: usize) {
        ui.heading(format!("Firm {id}"));
        let Some(firm) = self.state.actors.firms.get(&id) else {
            ui.label("Firm missing.");
            return;
        };
        ui.label(format!("Name: {}", firm.name));
        let coin = self.state.market.principal().and_then(|c| firm.property.get(&c).map(|r| r.quantity)).unwrap_or(0.0);
        ui.label(format!("Coin: {:.1}", coin));
        ui.separator();

        // Available processes (tech-gated).
        let market_tech = &self.state.market.tech;
        let firm_tech = &firm.tech;
        let holders = [firm_tech, market_tech];
        let available: Vec<(usize, String)> = self.state.factuals.processes.iter()
            .filter(|(_, p)| self.state.factuals.tech_tree.is_process_open(p, &holders))
            .map(|(&pid, p)| (pid, p.name.clone()))
            .collect();
        let existing: Vec<usize> = firm.production_lines().map(|l| l.process).collect();

        ui.label("Add process");
        let mut to_add = None;
        for (pid, name) in &available {
            if existing.contains(pid) { continue; }
            if ui.button(format!("{name} ({pid})")).clicked() {
                to_add = Some(*pid);
            }
        }
        if available.iter().all(|(pid, _)| existing.contains(pid)) {
            ui.label("No more open processes.");
        }
        drop(firm);
        if let Some(pid) = to_add {
            if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                let inputs = self.state.factuals.get_process(pid).map(optional_goods).unwrap_or_default();
                firm.add_production_line(ProductionLine {
                    process: pid,
                    target: Some(1.0),
                    inputs,
                    attempted: 0.0,
                    completed: 0.0,
                });
            }
        }

        ui.separator();
        ui.label("Lines");
        let lines: Vec<(usize, usize, f64, Vec<usize>)> = self.state.actors.firms.get(&id)
            .map(|f| (0..f.production_line_count()).map(|at| {
                let line = f.production_line_at(at);
                (at, line.process, line.target.unwrap_or(line.attempted), line.inputs.clone())
            }).collect())
            .unwrap_or_default();

        for (at, process, target, inputs) in lines {
            let name = self.state.factuals.get_process(process).map(|p| p.name.clone()).unwrap_or_default();
            ui.group(|ui| {
                ui.label(format!("Line {at}: {name} ({process})"));
                ui.horizontal(|ui| {
                    ui.label("Target:");
                    let mut value = target;
                    if ui.add(egui::DragValue::new(&mut value).speed(0.1).range(0.0..=1000.0)).changed() {
                        if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                            firm.production_line_at_mut(at).target = Some(value);
                        }
                    }
                });
                // Optional inputs.
                if let Some(proc) = self.state.factuals.get_process(process) {
                    let optionals: Vec<usize> = proc.inputs.iter()
                        .filter(|i| i.is_optional() && i.good != simpler_economy::game::good::TIME)
                        .flat_map(|i| i.members().iter().copied())
                        .collect();
                    if !optionals.is_empty() {
                        ui.label("Optional inputs:");
                        for good in optionals {
                            let gname = self.state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_default();
                            let mut on = inputs.contains(&good);
                            if ui.checkbox(&mut on, format!("{gname} ({good})")).changed() {
                                if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                                    let line = firm.production_line_at_mut(at);
                                    if on {
                                        if !line.inputs.contains(&good) { line.inputs.push(good); }
                                    } else {
                                        line.inputs.retain(|&g| g != good);
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }

        ui.separator();
        self.price_mode_panel(ui, id);
    }

    fn price_mode_panel(&mut self, ui: &mut egui::Ui, firm_id: usize) {
        ui.label("Price modes");
        let goods: Vec<usize> = self.state.actors.firms.get(&firm_id)
            .map(|f| f.price_modes.keys().copied().collect())
            .unwrap_or_default();
        let mut to_update: Vec<(usize, PriceMode)> = Vec::new();
        for good in &goods {
            let mode = self.state.actors.firms.get(&firm_id)
                .and_then(|f| f.price_modes.get(good).copied())
                .unwrap_or(PriceMode::Absolute(1.0));
            let gname = self.state.factuals.get_good(*good).map(|g| g.name.clone()).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(format!("{gname} ({good}):"));
                let (is_abs, is_rel, is_cost, value) = match mode {
                    PriceMode::Absolute(v) => (true, false, false, v),
                    PriceMode::Relative(v) => (false, true, false, v),
                    PriceMode::Cost(v) => (false, false, true, v),
                };
                let mut new_mode = mode;
                if ui.selectable_label(is_abs, "Abs").clicked() { new_mode = PriceMode::Absolute(value); }
                if ui.selectable_label(is_rel, "Rel%").clicked() { new_mode = PriceMode::Relative(value); }
                if ui.selectable_label(is_cost, "Cost%").clicked() { new_mode = PriceMode::Cost(value); }
                let mut val = value;
                let speed = if is_abs { 0.001 } else { 0.1 };
                if ui.add(egui::DragValue::new(&mut val).speed(speed).range(-100.0..=10000.0)).changed() {
                    new_mode = match new_mode {
                        PriceMode::Absolute(_) => PriceMode::Absolute(val),
                        PriceMode::Relative(_) => PriceMode::Relative(val),
                        PriceMode::Cost(_) => PriceMode::Cost(val),
                    };
                }
                if new_mode != mode { to_update.push((*good, new_mode)); }
            });
        }
        if let Some(firm) = self.state.actors.firms.get_mut(&firm_id) {
            for (good, mode) in to_update { firm.price_modes.insert(good, mode); }
        }
        ui.horizontal(|ui| {
            let mut add_id = 0usize;
            ui.add(egui::DragValue::new(&mut add_id).range(0..=10000));
            if ui.button("Add good").clicked() && add_id > 0 {
                if let Some(firm) = self.state.actors.firms.get_mut(&firm_id) {
                    firm.price_modes.entry(add_id).or_insert(PriceMode::Absolute(1.0));
                }
            }
        });
    }
}
