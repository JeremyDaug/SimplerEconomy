//! Relations & Reputation window: market trust, reputations, bilateral
//! relations, special-offer tilts, and personalities.

use super::*;

/// Mutual rapport at or above this is highlighted in the relations table.
const MUTUAL_RAPPORT: f64 = 0.25;

pub(super) fn is_pop(a: Actor) -> bool {
    matches!(a, Actor::Pop(_))
}

impl Visualizer {
    pub(super) fn show_relations_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_relations;
        egui::Window::new("Relations & Reputation")
            .open(&mut open)
            .default_width(980.0)
            .default_height(700.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("relations_body")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.relations_body(ui));
            });
        self.show_relations = open;
    }

    fn relations_body(&mut self, ui: &mut egui::Ui) {
        ui.strong("Market trust");
        ui.label(format!(
            "market_trust {:+.3} | signal {:+.3} | baseline given to everyone (half of trust) {:+.3}",
            self.state.market.relations.market_trust,
            self.state.market.relations.market_trust_signal(),
            0.5 * self.state.market.relations.market_trust
        ));
        let trust_history = self.trust_history.clone();
        if trust_history.len() >= 2 {
            let trust: Vec<(u64, f64)> = trust_history.iter().map(|d| (d.0, d.1)).collect();
            let signal: Vec<(u64, f64)> = trust_history.iter().map(|d| (d.0, d.2)).collect();
            let spec = ChartSpec::lines(
                "relations/trust".to_string(),
                "Market trust",
                vec![Series::new(0, "market trust", trust), Series::new(1, "signal", signal)],
            )
            .size(egui::vec2(520.0, 180.0));
            self.chart(ui, spec);
        }

        ui.separator();
        ui.strong("Reputation");
        let mut actors: Vec<Actor> = self.state.market.relations
            .local_reputation
            .keys()
            .chain(self.state.market.relations.foreign_reputation.keys())
            .copied()
            .collect();
        actors.sort();
        actors.dedup();
        if actors.is_empty() {
            ui.label("  (no reputation entries yet)");
        } else {
            egui::Grid::new("reputation_grid").striped(true).show(ui, |ui| {
                for h in ["Actor", "Local (raw)", "Local (effective)", "Foreign (raw)", "Foreign (effective)"] {
                    ui.strong(h);
                }
                ui.end_row();
                for a in actors {
                    ui.label(common::holder_label(&self.state, a, false));
                    ui.label(format!("{:+.3}", self.state.market.relations.local_reputation(a)));
                    ui.label(format!("{:+.3}", self.state.market.relations.effective_local_reputation(a)));
                    ui.label(format!("{:+.3}", self.state.market.relations.foreign_reputation(a)));
                    ui.label(format!("{:+.3}", self.state.market.relations.effective_foreign_reputation(a)));
                    ui.end_row();
                }
            });
        }

        ui.separator();
        let mut pairs: Vec<(Actor, Actor)> = Vec::new();
        for &(from, to) in self.state.market.relations.relations.keys() {
            if is_pop(from) || is_pop(to) {
                continue;
            }
            let key = if from <= to { (from, to) } else { (to, from) };
            if !pairs.contains(&key) {
                pairs.push(key);
            }
        }
        pairs.sort();
        let mutual = pairs
            .iter()
            .filter(|&&(a, b)| self.state.market.relations.relation(a, b) >= MUTUAL_RAPPORT && self.state.market.relations.relation(b, a) >= MUTUAL_RAPPORT)
            .count();
        ui.strong(format!("Bilateral relations ({} pairs, {} mutual >= {MUTUAL_RAPPORT})", pairs.len(), mutual));
        ui.checkbox(&mut self.relations_only_mutual, "Only mutual rapport pairs");
        let only_mutual = self.relations_only_mutual;
        if pairs.is_empty() {
            ui.label("  (no relations yet)");
        } else {
            egui::Grid::new("relations_grid").striped(true).show(ui, |ui| {
                for h in ["A", "B", "A -> B", "B -> A", "Gap", "Mutual"] {
                    ui.strong(h);
                }
                ui.end_row();
                for (a, b) in pairs {
                    let ab = self.state.market.relations.relation(a, b);
                    let ba = self.state.market.relations.relation(b, a);
                    let is_mutual = ab >= MUTUAL_RAPPORT && ba >= MUTUAL_RAPPORT;
                    if only_mutual && !is_mutual {
                        continue;
                    }
                    let color = if is_mutual {
                        egui::Color32::from_rgb(120, 210, 140)
                    } else if ab.min(ba) < -0.1 {
                        egui::Color32::from_rgb(225, 130, 110)
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.colored_label(color, common::holder_label(&self.state, a, false));
                    ui.colored_label(color, common::holder_label(&self.state, b, false));
                    ui.colored_label(color, format!("{ab:+.3}"));
                    ui.colored_label(color, format!("{ba:+.3}"));
                    ui.colored_label(color, format!("{:.3}", (ab - ba).abs()));
                    ui.colored_label(color, if is_mutual { "yes" } else { "" });
                    ui.end_row();
                }
            });
        }

        ui.separator();
        ui.strong("Special-offer tilt per firm");
        let tilts = &self.state.market.special_offer_tilt;
        if tilts.is_empty() {
            ui.label("  (none)");
        } else {
            egui::Grid::new("tilt_grid").striped(true).show(ui, |ui| {
                for h in ["Firm", "Tilt", "Direction", "Cooperation"] {
                    ui.strong(h);
                }
                ui.end_row();
                for (&id, &tilt) in tilts {
                    ui.label(common::firm_name(&self.state, id));
                    ui.label(format!("{tilt:+.3}"));
                    ui.label(if tilt > 0.0 { "generous" } else if tilt < 0.0 { "squeezing" } else { "neutral" });
                    ui.label(self.state.actors.firms.get(&id).map(|f| format!("{:+.2}", f.personality.cooperation)).unwrap_or_default());
                    ui.end_row();
                }
            });
        }

        ui.separator();
        ui.strong("Personalities (five axes)");
        egui::Grid::new("personality_grid").striped(true).show(ui, |ui| {
            for h in ["Actor", "Aggression", "Novelty", "Centralization", "Intervention", "Cooperation"] {
                ui.strong(h);
            }
            ui.end_row();
            let row = |ui: &mut egui::Ui, label: String, p: &simpler_economy::game::personality::Personality| {
                ui.label(label);
                for v in [p.aggression, p.novelty, p.centralization, p.intervention, p.cooperation] {
                    ui.label(format!("{v:+.2}"));
                }
                ui.end_row();
            };
            for id in common::live_firms(&self.state) {
                row(ui, format!("firm {}", common::firm_name(&self.state, id)), &self.state.actors.firms[&id].personality);
            }
            let mut nations: Vec<usize> = self.state.actors.nations.keys().copied().collect();
            nations.sort_unstable();
            for id in nations {
                row(ui, format!("nation {id} {}", self.state.actors.nations[&id].name), &self.state.actors.nations[&id].personality);
            }
            let mut pops: Vec<usize> = self.state.actors.pops.keys().copied().collect();
            pops.sort_unstable();
            for id in pops {
                row(ui, format!("pop {}", pop_label(&self.state, id)), &self.state.actors.pops[&id].personality);
            }
        });
    }
}
