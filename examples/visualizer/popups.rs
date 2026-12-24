//! Canvas click popups: actor summaries, inventories, details, and landmarks.

use super::*;

impl Visualizer {
    pub(super) fn show_popups(&mut self, ctx: &egui::Context) {
    // Popups
    let mut to_close = Vec::new();
    let mut to_open = Vec::new();
    let mut inventory_adds: Vec<(usize, bool, usize, f64, bool)> = Vec::new();
    let mut landmark_action: Option<ActorKey> = None;
    let popups: Vec<_> = self.popups.clone();
    for (idx, popup) in popups.iter().enumerate() {
        let title = match popup {
            Popup::Actor(id, true) => format!("Firm {}", id),
            Popup::Actor(id, false) => format!("Pop {}", id),
            Popup::OwnerLink(pop, firm) => format!("Ownership {} → {}", pop, firm),
            Popup::Inventory(id, true) => format!("Firm {} inventory", id),
            Popup::Inventory(id, false) => format!("Pop {} inventory", id),
            Popup::PopDetails(id) => format!("Pop {} SOL / reservations", id),
            Popup::FirmDetails(id) => format!("Firm {} plans", id),
            Popup::GoodDetail(id) => format!("Good {} details", id),
            Popup::Landmark(ActorKey::Nation(id)) => format!("Government {}", nation_name(&self.state, *id)),
            Popup::Landmark(ActorKey::Institution(id)) => format!("Institution {}", institution_name(&self.state, *id)),
            Popup::Landmark(_) => "Foreign Market".to_string(),
        };
        let mut open = true;
        let window_id = title.clone();
        egui::Window::new(title)
            .id(egui::Id::unique(("popup", window_id)))
            .open(&mut open)
            .default_width(380.0)
            .min_width(260.0)
            .max_width(560.0)
            .show(&ctx, |ui| {
                // Wrap long lines (personality axes, debt breakdowns, module
                // summaries, member lists) instead of clipping them at the edge.
                ui.set_max_width(540.0);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                match popup {
                    Popup::Actor(id, is_firm) => {
                        if *is_firm {
                            show_firm_summary(ui, &self.state, *id);
                            show_firm_structure(ui, &self.state, *id);
                            if ui.button("Inventory").clicked() {
                                to_open.push(Popup::Inventory(*id, true));
                            }
                            if ui.button("Plans / strategy").clicked() {
                                to_open.push(Popup::FirmDetails(*id));
                            }
                        } else {
                            show_pop_summary(ui, &self.state, *id);
                            if ui.button("Inventory").clicked() {
                                to_open.push(Popup::Inventory(*id, false));
                            }
                            if ui.button("SOL / reservations").clicked() {
                                to_open.push(Popup::PopDetails(*id));
                            }
                        }
                    }
                    Popup::OwnerLink(pop, firm) => {
                        show_owner_link(ui, &self.state, *pop, *firm);
                    }
                    Popup::Inventory(id, is_firm) => {
                        self.show_inventory_ui(ui, *id, *is_firm, &mut inventory_adds);
                    }
                    Popup::PopDetails(id) => {
                        show_pop_details(ui, &self.state, *id);
                    }
                    Popup::FirmDetails(id) => {
                        show_firm_details(ui, &self.state, *id);
                    }
                    Popup::GoodDetail(id) => {
                        let name = self.state.factuals.get_good(*id).map(|g| g.name.clone()).unwrap_or_default();
                        ui.heading(&name);
                        let saved = self.selected_good;
                        self.selected_good = Some(*id);
                        self.show_section(ui, "goods/detail", &self.section_title("goods/detail"));
                        self.show_section(ui, "goods/actors", &self.section_title("goods/actors"));
                        self.selected_good = saved;
                    }
                    Popup::Landmark(key) => {
                        show_landmark_summary(ui, &self.state, *key);
                        let label = match key {
                            ActorKey::Nation(_) => "Open Government window",
                            ActorKey::Institution(_) => "Open Institutions window",
                            _ => "Open Foreign Trade window",
                        };
                        if ui.button(label).clicked() {
                            landmark_action = Some(*key);
                        }
                    }
                }
                if ui.button("Close").clicked() {
                    to_close.push(idx);
                }
            });
        if !open {
            to_close.push(idx);
        }
    }
    for (id, is_firm, good, amount, is_coin) in inventory_adds {
        if is_coin {
            self.add_coin(id, is_firm, good, amount);
        } else {
            self.add_good(id, is_firm, good, amount);
        }
    }
    for p in to_open {
        self.popups.push(p);
    }
    match landmark_action {
        Some(ActorKey::Nation(_)) => self.show_government = true,
        Some(ActorKey::Institution(id)) => {
            self.selected_institution = Some(id);
            self.show_institutions = true;
        }
        Some(ActorKey::Foreign) => self.show_trade = true,
        _ => {}
    }
    // close from the end so indices stay valid
    to_close.sort_unstable();
    to_close.dedup();
    for idx in to_close.into_iter().rev() {
        if idx < self.popups.len() {
            self.popups.remove(idx);
        }
    }
    }
}
