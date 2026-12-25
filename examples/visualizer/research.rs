//! Research window: tech tree and tech details.

use super::*;
use std::collections::BTreeMap;

impl Visualizer {
    pub(super) fn show_research_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_research;
        egui::Window::new("Research")
            .open(&mut open)
            .default_width(900.0)
            .default_height(700.0)
            .show(ctx, |ui| {
                self.research_body(ui, ctx);
            });
        self.show_research = open;
    }

    fn research_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let tree = &self.state.factuals.tech_tree;
        if tree.is_empty() {
            ui.label("No technologies loaded.");
            return;
        }

        // Collect tech data to avoid borrow issues
        let mut tech_data: Vec<(usize, String, usize, f64, bool)> = Vec::new();
        for (&id, tech) in &tree.techs {
            let progress = self.highest_progress(id);
            let known = self.is_known_anywhere(id);
            tech_data.push((id, tech.name.clone(), tech.tier, progress, known));
        }
        tech_data.sort_by_key(|t| (t.2, t.0));

        egui::ScrollArea::vertical().id_salt("research_tree").auto_shrink([false, false]).show(ui, |ui| {
            let mut last_tier = None;
            for (id, name, tier, progress, known) in &tech_data {
                if last_tier != Some(*tier) {
                    if last_tier.is_some() { ui.separator(); }
                    ui.heading(format!("Tier {}", tier));
                    last_tier = Some(*tier);
                }
                let label = if *known {
                    format!("{} ✓", name)
                } else {
                    format!("{} ({:.0}%)", name, progress * 100.0)
                };
                let color = if *known {
                    egui::Color32::from_rgb(80, 180, 80)
                } else if *progress > 0.0 {
                    egui::Color32::from_rgb(200, 180, 80)
                } else {
                    egui::Color32::GRAY
                };
                if ui.colored_label(color, &label).clicked() {
                    self.selected_tech = Some(*id);
                }
            }
        });

        if let Some(id) = self.selected_tech {
            self.show_tech_detail(ctx, id);
        }
    }

    fn show_tech_detail(&mut self, ctx: &egui::Context, id: usize) {
        let name = self.tech_name(id);
        let mut open = true;
        egui::Window::new(format!("Tech: {}", name))
            .open(&mut open)
            .default_width(500.0)
            .show(ctx, |ui| {
                self.tech_detail_body(ui, id);
            });
        if !open {
            self.selected_tech = None;
        }
    }

    fn tech_detail_body(&mut self, ui: &mut egui::Ui, id: usize) {
        let tree = &self.state.factuals.tech_tree;
        let tech = match tree.get_tech(id) {
            Some(t) => t,
            None => {
                ui.label("Tech not found.");
                return;
            }
        };

        ui.heading(&tech.name);
        ui.label(&tech.description);
        ui.separator();

        ui.label(format!("Tier: {}", tech.tier));
        ui.label(format!("Cost: {:.0} experience", tech.cost));
        if tech.start {
            ui.label("Known from the start");
        }

        if !tech.parents.is_empty() {
            ui.separator();
            ui.label("Parents:");
            for &pid in &tech.parents {
                let name = self.tech_name(pid);
                if ui.link(&name).clicked() {
                    self.selected_tech = Some(pid);
                }
            }
        }

        if !tech.children.is_empty() {
            ui.separator();
            ui.label("Children:");
            for &cid in &tech.children {
                let name = self.tech_name(cid);
                if ui.link(&name).clicked() {
                    self.selected_tech = Some(cid);
                }
            }
        }

        if !tech.processes.is_empty() || !tech.goods.is_empty() {
            ui.separator();
            ui.label("Unlocks:");
            for &pid in &tech.processes {
                let name = process_name(&self.state, pid);
                ui.label(format!("  Process: {}", name));
            }
            for &gid in &tech.goods {
                let name = good_name(&self.state, gid);
                ui.label(format!("  Good: {}", name));
            }
        }

        ui.separator();
        ui.label("Top researchers:");
        let leaders = self.top_researchers(id, 3);
        if leaders.is_empty() {
            ui.label("  None yet");
        } else {
            for (name, progress) in leaders {
                ui.label(format!("  {} ({:.0}%)", name, progress * 100.0));
            }
        }
    }

    fn tech_name(&self, id: usize) -> String {
        self.state.factuals.tech_tree.get_tech(id)
            .map(|t| t.name.clone())
            .unwrap_or_else(|| format!("Tech {}", id))
    }

    fn highest_progress(&self, id: usize) -> f64 {
        let tree = &self.state.factuals.tech_tree;
        let tech = match tree.get_tech(id) {
            Some(t) => t,
            None => return 0.0,
        };
        if tech.cost <= 0.0 {
            return 1.0;
        }
        let mut best: f64 = 0.0;
        let market_exp = self.state.market.tech.experience_toward(id);
        best = best.max(market_exp / tech.cost);
        for firm in self.state.actors.firms.values() {
            let exp = firm.tech.experience_toward(id);
            best = best.max(exp / tech.cost);
        }
        best.min(1.0)
    }

    fn is_known_anywhere(&self, id: usize) -> bool {
        if self.state.factuals.tech_tree.get_tech(id).map(|t| t.start).unwrap_or(false) {
            return true;
        }
        if self.state.market.tech.knows(id) {
            return true;
        }
        self.state.actors.firms.values().any(|f| f.tech.knows(id))
    }

    fn top_researchers(&self, id: usize, n: usize) -> Vec<(String, f64)> {
        let tree = &self.state.factuals.tech_tree;
        let tech = match tree.get_tech(id) {
            Some(t) => t,
            None => return Vec::new(),
        };
        let cost = tech.cost.max(1.0);
        let mut leaders: Vec<(String, f64)> = Vec::new();

        let market_exp = self.state.market.tech.experience_toward(id);
        if market_exp > 0.0 || self.state.market.tech.knows(id) {
            let progress = if self.state.market.tech.knows(id) { 1.0 } else { market_exp / cost };
            leaders.push(("Market".to_string(), progress));
        }

        for (fid, firm) in &self.state.actors.firms {
            let exp = firm.tech.experience_toward(id);
            if exp > 0.0 || firm.tech.knows(id) {
                let progress = if firm.tech.knows(id) { 1.0 } else { exp / cost };
                leaders.push((format!("Firm {}", fid), progress));
            }
        }

        leaders.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        leaders.truncate(n);
        leaders
    }
}
