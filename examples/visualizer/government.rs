//! Institutions window, list, and details.

use super::*;

impl Visualizer {
    pub(super) fn show_institutions_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_institutions;
        egui::Window::new("Institutions")
            .open(&mut open)
            .default_width(680.0)
            .default_height(560.0)
            .show(ctx, |ui| {
                self.institutions_body(ui, true);
            });
        self.show_institutions = open;
    }

    pub(super) fn institutions_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        egui::ScrollArea::vertical()
            .id_salt("institutions_body")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if allow_popout
                        && ui
                            .button("Pop out")
                            .on_hover_text("Move this window into its own OS window.")
                            .clicked()
                    {
                        self.institutions_detached = true;
                        self.show_institutions = false;
                    }
                    self.chart_controls(ui, "institutions");
                    if let Some(id) = self.selected_institution {
                        if ui
                            .button("Clear selection")
                            .on_hover_text("Close the details for the selected institution.")
                            .clicked()
                        {
                            self.selected_institution = None;
                        }
                        ui.label(format!("Selected: {}", institution_name(&self.state, id)));
                    }
                });
                ui.separator();
                self.show_section(ui, "institutions/list", "Institutions");
                if self.selected_institution.is_some() {
                    let title = self.section_title("institutions/detail");
                    self.show_section(ui, "institutions/detail", &title);
                }
            });
    }

    pub(super) fn institutions_list_section(&mut self, ui: &mut egui::Ui) {
        let mut ids: Vec<usize> = self.state.actors.institutions.keys().copied().collect();
        ids.sort_unstable();
        if ids.is_empty() {
            ui.label("No institutions.");
            return;
        }
        let mut open_gov = false;
        egui::Grid::new("institutions_list_grid")
            .striped(true)
            .spacing([14.0, 4.0])
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Institution").strong());
                ui.label(egui::RichText::new("Kind").strong());
                ui.label(egui::RichText::new("Religion").strong());
                ui.label(egui::RichText::new("Nation").strong());
                ui.label(egui::RichText::new("Believers").strong());
                ui.end_row();
                for id in ids {
                    let name = institution_name(&self.state, id);
                    let data = self.state.factuals.institutions.get(&id);
                    let inst = self.state.actors.institutions.get(&id);
                    let kind = data.map(|d| institution_kind_name(d.kind)).unwrap_or("Unknown");
                    let religion = data
                        .map(|d| religion_name(&self.state, d.religion))
                        .unwrap_or_else(|| "None".to_string());
                    let nation_id = inst.and_then(|i| i.nation_id);
                    let believers = inst.map(|i| i.last_day.believer_households).unwrap_or(0.0);

                    if ui.selectable_label(self.selected_institution == Some(id), &name).clicked() {
                        self.selected_institution = Some(id);
                    }
                    ui.label(kind);
                    ui.label(religion);
                    match nation_id {
                        Some(nid) => {
                            let n_label = nation_name(&self.state, nid);
                            if ui
                                .link(n_label)
                                .on_hover_text("Open the Government window.")
                                .clicked()
                            {
                                open_gov = true;
                            }
                        }
                        None => {
                            ui.label("Independent");
                        }
                    }
                    ui.label(format!("{:.0}", believers));
                    ui.end_row();
                }
            });
        if open_gov {
            self.show_government = true;
        }
    }

    pub(super) fn show_institution_details(&mut self, ctx: &egui::Context) {
        let Some(id) = self.selected_institution else { return; };
        let mut open = true;
        let title = format!("{} — details", institution_name(&self.state, id));
        egui::Window::new(title)
            .id(egui::Id::unique("institution_details_window"))
            .open(&mut open)
            .default_width(520.0)
            .default_height(560.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("institution_details_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.institution_detail_body(ui, id);
                    });
            });
        if !open {
            self.selected_institution = None;
        }
    }

    pub(super) fn institution_detail_body(&mut self, ui: &mut egui::Ui, id: usize) {
        let Some(data) = self.state.factuals.institutions.get(&id).cloned() else {
            ui.label("No data.");
            return;
        };
        let mut open_good: Option<usize> = None;
        let mut open_gov = false;
        let nation_id = self.state.actors.institutions.get(&id).and_then(|i| i.nation_id);

        ui.label(egui::RichText::new("Overview").strong());
        egui::Grid::new(("inst_overview", id))
            .num_columns(2)
            .spacing([14.0, 4.0])
            .show(ui, |ui| {
                ui.label("Kind");
                ui.label(institution_kind_name(data.kind));
                ui.end_row();

                ui.label("Religion");
                ui.label(religion_name(&self.state, data.religion));
                ui.end_row();

                ui.label("Nation");
                match nation_id {
                    Some(nid) => {
                        if ui
                            .link(nation_name(&self.state, nid))
                            .on_hover_text("Open the Government window.")
                            .clicked()
                        {
                            open_gov = true;
                        }
                    }
                    None => {
                        ui.label("Independent");
                    }
                }
                ui.end_row();

                ui.label("Tithe");
                ui.label(format!("{:.1}%", data.tithe_rate * 100.0));
                ui.end_row();

                if let Some(g) = data.charity_good {
                    ui.label("Charity");
                    ui.horizontal(|ui| {
                        if ui.link(good_name(&self.state, g)).on_hover_text("View in Goods History.").clicked() {
                            open_good = Some(g);
                        }
                        ui.label(format!("@ {:.2}", data.charity_price));
                    });
                    ui.end_row();
                }
                if let Some(g) = data.services_good {
                    ui.label("Services");
                    ui.horizontal(|ui| {
                        if ui.link(good_name(&self.state, g)).on_hover_text("View in Goods History.").clicked() {
                            open_good = Some(g);
                        }
                        ui.label(format!("@ {:.2}", data.services_price));
                    });
                    ui.end_row();
                }
                if !data.processes.is_empty() {
                    let names: Vec<String> = data.processes.iter().map(|&p| process_name(&self.state, p)).collect();
                    ui.label("Processes");
                    ui.add(egui::Label::new(names.join(", ")).wrap());
                    ui.end_row();
                }
            });

        ui.separator();
        ui.label(egui::RichText::new("Modules").strong());
        if data.modules.is_empty() {
            ui.label("(none)");
        } else {
            for module in &data.modules {
                ui.add(egui::Label::new(format!("• {}", module_summary(&self.state, module))).wrap());
            }
        }

        ui.separator();
        ui.label(egui::RichText::new("Property").strong());
        if let Some(inst) = self.state.actors.institutions.get(&id) {
            let holdings: Vec<(usize, f64)> = inst
                .holdings()
                .into_iter()
                .filter(|(_, qty)| *qty > 0.0)
                .collect();
            if holdings.is_empty() {
                ui.label("(empty)");
            } else {
                egui::Grid::new(("inst_property", id))
                    .striped(true)
                    .num_columns(2)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Good").strong());
                        ui.label(egui::RichText::new("Quantity").strong());
                        ui.end_row();
                        for (good, qty) in holdings {
                            if ui
                                .link(good_name(&self.state, good))
                                .on_hover_text("View in Goods History.")
                                .clicked()
                            {
                                open_good = Some(good);
                            }
                            ui.label(format!("{:.2}", qty));
                            ui.end_row();
                        }
                    });
            }

            ui.separator();
            let day = inst.last_day.clone();
            let income = day.tithe + day.charity_income;
            let expenses = day.wages + day.poor_gifts + day.festival;
            ui.label(egui::RichText::new("Last day").strong());
            egui::Grid::new(("inst_last_day", id))
                .num_columns(2)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    ui.label("Believers");
                    ui.label(format!("{:.0} households", day.believer_households));
                    ui.end_row();

                    ui.label("Income");
                    ui.label(format!("{:.1} (tithe {:.1}, charity {:.1})", income, day.tithe, day.charity_income));
                    ui.end_row();

                    ui.label("Expenses");
                    ui.label(format!(
                        "{:.1} (wages {:.1}, gifts {:.1}, festival {:.1})",
                        expenses, day.wages, day.poor_gifts, day.festival
                    ));
                    ui.end_row();

                    ui.label("Output");
                    ui.label(format!("services {:.1}, research {:.1}", day.services, day.research));
                    ui.end_row();

                    ui.label("Priests");
                    ui.label(format!("{} pops, {:.1} time", day.priests.len(), day.priest_time()));
                    ui.end_row();
                });

            let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
            let budget = self.inst_history.get(&id).map(|hist| {
                let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
                ChartSpec::stack("institutions/detail/budget", "Budget", days, vec![
                    Layer::new("income", charts::INCOME, Side::Up, hist.iter().map(|d| d.income)),
                    Layer::new("expenses", charts::EXPENSES, Side::Down, hist.iter().map(|d| d.expenses)),
                ])
                .size(size)
                .symmetric()
            });
            if let Some(budget) = budget {
                ui.add_space(4.0);
                self.chart(ui, budget);
            }
        }

        if open_gov {
            self.show_government = true;
        }
        if let Some(good) = open_good {
            self.selected_good = Some(good);
            self.show_goods = true;
        }
    }
}
