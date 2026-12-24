//! Player control window: the player's pop and firm.

use super::*;

impl Visualizer {
    pub(super) fn show_player_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_player;
        egui::Window::new("Player")
            .open(&mut open)
            .default_width(500.0)
            .default_height(600.0)
            .show(ctx, |ui| {
                self.player_body(ui);
            });
        self.show_player = open;
    }

    fn player_body(&mut self, ui: &mut egui::Ui) {
        let pop_id = self.state.player_pop;
        let firm_id = self.state.player_firm;
        if pop_id.is_none() && firm_id.is_none() {
            ui.label("No player seeded. Advance a turn to create the player pop and firm.");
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
        ui.label(format!("Controlled: {}", pop.controlled));
    }

    fn player_firm_panel(&mut self, ui: &mut egui::Ui, id: usize) {
        ui.heading(format!("Firm {id}"));
        let Some(firm) = self.state.actors.firms.get(&id) else {
            ui.label("Firm missing.");
            return;
        };
        ui.label(format!("Name: {}", firm.name));
        ui.label(format!("Controlled: {}", firm.controlled));
        ui.label(format!("Lines: {}", firm.production_line_count()));
        let coin = self.state.market.principal().and_then(|c| firm.property.get(&c).map(|r| r.quantity)).unwrap_or(0.0);
        ui.label(format!("Coin: {:.1}", coin));
        ui.separator();
        ui.label("Production lines");
        let lines: Vec<(usize, usize, f64)> = (0..firm.production_line_count())
            .map(|at| {
                let line = firm.production_line_at(at);
                (at, line.process, line.target.unwrap_or(line.attempted))
            })
            .collect();
        drop(firm);
        for (at, process, target) in lines {
            ui.horizontal(|ui| {
                ui.label(format!("Line {at} (process {process}):"));
                let mut value = target;
                if ui.add(egui::DragValue::new(&mut value).speed(0.1).range(0.0..=1000.0)).changed() {
                    if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                        firm.production_line_at_mut(at).target = Some(value);
                    }
                }
            });
        }
        if self.state.actors.firms.get(&id).is_some_and(|f| f.production_line_count() == 0) {
            ui.label("No lines. Add one to start producing.");
        }
    }
}
