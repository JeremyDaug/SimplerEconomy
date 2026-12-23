//! Government window.

use super::*;

impl Visualizer {
    pub(super) fn show_government_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_government;
        egui::Window::new("Government")
            .open(&mut open)
            .default_width(780.0)
            .default_height(660.0)
            .show(ctx, |ui| {
                self.government_body(ui, true);
            });
        self.show_government = open;
    }

    pub(super) fn government_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        egui::ScrollArea::vertical()
            .id_salt("government_body")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if allow_popout
                        && ui
                            .button("Pop out")
                            .on_hover_text("Move this window into its own OS window.")
                            .clicked()
                    {
                        self.government_detached = true;
                        self.show_government = false;
                    }
                    self.chart_controls(ui, "government");
                });
                ui.separator();
                self.show_section(ui, "government/overview", "Government");
            });
    }

    pub(super) fn government_overview_section(&mut self, ui: &mut egui::Ui) {
        let mut nation_ids: Vec<usize> = self.state.actors.nations.keys().copied().collect();
        nation_ids.sort_unstable();
        if nation_ids.is_empty() {
            ui.label("No nations.");
            return;
        }
        let households: f64 = self.state.actors.pops.values().map(|p| p.demographics.household.count).sum();
        let mut open_ruler: Option<usize> = None;
        let mut open_inst: Option<usize> = None;
        let mut open_good: Option<usize> = None;

        for nid in nation_ids {
            let Some(nation) = self.state.actors.nations.get(&nid).cloned() else { continue; };
            let (bur_need, enf_need) = nation.bureaucracy_needs(households);
            let bur_have = nation.holding(111);
            let enf_have = nation.holding(112);
            let leg_target = nation.legitimacy_target(&self.state.actors);
            let auth_target = nation.authority_target(households);

            ui.label(egui::RichText::new(format!("{} (id {})", nation.name, nation.id)).strong());
            egui::Grid::new(("gov_metrics", nid))
                .num_columns(2)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    ui.label("Legitimacy / Authority");
                    ui.label(format!(
                        "{:.2} → {:.2}   |   {:.2} → {:.2}",
                        nation.legitimacy, leg_target, nation.authority, auth_target
                    ));
                    ui.end_row();

                    ui.label("Bureaucracy / Enforcement");
                    ui.label(format!("{:.1}/{:.1}   |   {:.1}/{:.1}", bur_have, bur_need, enf_have, enf_need));
                    ui.end_row();

                    ui.label("Black market");
                    ui.label(format!("{:.0}%", nation.black_market * 100.0));
                    ui.end_row();

                    ui.label("Debt & interest");
                    let crisis_text = match (nation.debt_crisis, nation.interest_crisis) {
                        (true, true) => "FULL DEFAULT (debt + interest crisis)",
                        (true, false) => "debt crisis",
                        (false, true) => "interest crisis",
                        (false, false) => "none",
                    };
                    let mut debt_line = format!(
                        "total {:.1} [bonds {:.1} | foreign {:.1} @ {:.3}%/d | printed {:.1} @ {:.3}%/d] (crises: {})",
                        nation.total_debt(),
                        nation.bonds_principal(),
                        nation.foreign_debt,
                        nation.foreign_rate * 100.0,
                        nation.debt,
                        nation.interest_rate * 100.0,
                        crisis_text
                    );
                    if nation.in_full_default() || nation.full_default_days > 0 {
                        let grace = nation.default_grace_days(leg_target);
                        debt_line.push_str(&format!(
                            " | Full default: day {} / {}",
                            nation.full_default_days, grace
                        ));
                    }
                    if nation.default_count > 0 {
                        debt_line.push_str(&format!(" | Defaults: {}", nation.default_count));
                    }
                    ui.label(debt_line);
                    ui.end_row();

                    ui.label("Ruler");
                    match nation.ruler {
                        Some(rid) => {
                            ui.horizontal(|ui| {
                                if ui
                                    .link(format!("Pop {rid}"))
                                    .on_hover_text("Open Pop popup.")
                                    .clicked()
                                {
                                    open_ruler = Some(rid);
                                }
                                ui.label(format!("({:.0}% share)", nation.ruler_share * 100.0));
                            });
                        }
                        None => {
                            ui.label("None");
                        }
                    }
                    ui.end_row();

                    ui.label("Personality");
                    let p = &nation.personality;
                    ui.label(common::personality_line(p));
                    ui.end_row();

                    ui.label("Fiscal");
                    ui.label(format!(
                        "rolling rev {:.1}/day | debt cap {:.1} | debt brake {:.0}% | mil share {:.0}%, sub share {:.0}%",
                        nation.revenue_ema,
                        nation.debt_cap(),
                        nation.debt_brake * 100.0,
                        p.gov_military_share() * 100.0,
                        p.gov_subsidy_share() * 100.0,
                    ));
                    ui.end_row();

                    ui.label("Military");
                    let m = &nation.military;
                    let draft_label = if m.drafting { "active" } else { "off" };
                    ui.label(format!(
                        "size {:.0} (eff {:.1}) / target {:.0} (hired {:.0}, drafted {:.0}) | enf {:.0}% / mil {:.0}% | force {:.1}, armor {:.1} | off {:.0}, def {:.0} | draft: {}, training {:.2}, morale {:.2}",
                        m.size, m.effective_size(), m.target_size, m.hired, m.drafted,
                        m.enforcement_share * 100.0, m.military_share() * 100.0,
                        m.force, m.armor,
                        m.offensive_power(), m.defensive_power(),
                        draft_label, m.training, m.morale
                    ));
                    ui.end_row();

                    ui.label("Last day budget");
                    let day = &nation.last_day;
                    ui.label(format!(
                        "income {:.1} (tax {:.1}) | expenses {:.1} (interest {:.1}, debt paid {:.1}, wages {:.1}, dividend {:.1}, losses {:.1}, goods {:.1})",
                        day.income(), day.tax_collected,
                        day.expenses(), day.interest_paid, day.debt_paid, day.wages_paid, day.ruler_dividend, day.losses_covered, day.goods_bought
                    ));
                    ui.end_row();

                    ui.label("Joined institutions");
                    if nation.institutions.is_empty() {
                        ui.label("(none)");
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            for &iid in &nation.institutions {
                                if ui
                                    .link(institution_name(&self.state, iid))
                                    .on_hover_text("Open in Institutions window.")
                                    .clicked()
                                {
                                    open_inst = Some(iid);
                                }
                            }
                        });
                    }
                    ui.end_row();
                });

            ui.add_space(4.0);
            ui.label(egui::RichText::new("Modules").strong());
            if nation.modules.is_empty() {
                ui.label("(none)");
            } else {
                egui::Grid::new(("gov_modules", nid))
                    .striped(true)
                    .num_columns(6)
                    .spacing([10.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("#").strong());
                        ui.label(egui::RichText::new("Law / Module").strong());
                        ui.label(egui::RichText::new("Eff").strong());
                        ui.label(egui::RichText::new("Rev EMA").strong());
                        ui.label(egui::RichText::new("Cost EMA").strong());
                        ui.label(egui::RichText::new("Net EMA").strong());
                        ui.end_row();
                        for (idx, module) in nation.modules.iter().enumerate() {
                            let st = nation.module_stats.get(idx);
                            let rank = st.map(|s| s.priority_rank + 1).unwrap_or(idx + 1);
                            let eff = st.map(|s| s.effectiveness * 100.0).unwrap_or(100.0);
                            let rev = st.map(|s| s.revenue_ema).unwrap_or(0.0);
                            let cost = st.map(|s| s.cost_ema).unwrap_or(0.0);
                            let net = st.map(|s| s.net_ema()).unwrap_or(0.0);
                            ui.label(format!("{rank}"));
                            ui.add(egui::Label::new(module_summary(&self.state, module)).wrap());
                            ui.label(format!("{eff:.0}%"));
                            ui.label(format!("{rev:.2}"));
                            ui.label(format!("{cost:.2}"));
                            ui.label(format!("{net:+.2}"));
                            ui.end_row();
                        }
                    });
            }

            ui.add_space(4.0);
            ui.label(egui::RichText::new(format!("Law history ({})", nation.law_history.len())).strong());
            if nation.law_history.is_empty() {
                ui.label("(no law changes yet)");
            } else {
                egui::ScrollArea::vertical()
                    .id_salt(("gov_law_history", nid))
                    .max_height(160.0)
                    .show(ui, |ui| {
                        egui::Grid::new(("gov_law_history_grid", nid))
                            .striped(true)
                            .num_columns(5)
                            .spacing([10.0, 3.0])
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new("Day").strong());
                                ui.label(egui::RichText::new("Action").strong());
                                ui.label(egui::RichText::new("Law").strong());
                                ui.label(egui::RichText::new("Auth cost").strong());
                                ui.label(egui::RichText::new("Reason").strong());
                                ui.end_row();
                                for entry in nation.law_history.iter().rev() {
                                    ui.label(format!("{}", entry.day));
                                    if entry.action == simpler_economy::game::nation::LawAction::Defaulted {
                                        ui.label(
                                            egui::RichText::new(entry.action.label())
                                                .strong()
                                                .color(egui::Color32::from_rgb(220, 70, 70)),
                                        );
                                    } else {
                                        ui.label(entry.action.label());
                                    }
                                    ui.add(egui::Label::new(&entry.summary).wrap());
                                    if entry.action == simpler_economy::game::nation::LawAction::Defaulted {
                                        ui.label("—");
                                    } else {
                                        ui.label(format!("-{:.2}", entry.authority_cost));
                                    }
                                    ui.add(egui::Label::new(&entry.reason).wrap());
                                    ui.end_row();
                                }
                            });
                    });
            }

            ui.add_space(4.0);
            ui.label(egui::RichText::new("Property").strong());
            let held_goods: Vec<(usize, f64)> = nation
                .property
                .iter()
                .filter(|(_, qty)| **qty > 0.0)
                .map(|(&g, &q)| (g, q))
                .collect();
            if held_goods.is_empty() {
                ui.label("(empty)");
            } else {
                egui::Grid::new(("gov_property", nid))
                    .striped(true)
                    .num_columns(2)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Good").strong());
                        ui.label(egui::RichText::new("Quantity").strong());
                        ui.end_row();
                        for (good, qty) in held_goods {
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

            let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
            if let Some(hist) = self.nation_history.get(&nid).cloned() {
                let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
                let income: Vec<f64> = hist.iter().map(|d| d.income).collect();
                let expenses: Vec<f64> = hist.iter().map(|d| d.expenses).collect();
                let budget = ChartSpec::stack(format!("government/{}/budget", nid), "Budget", days, vec![
                    Layer::new("income", charts::INCOME, Side::Up, income.into_iter()),
                    Layer::new("expenses", charts::EXPENSES, Side::Down, expenses.into_iter()),
                ])
                .size(size)
                .symmetric();
                ui.add_space(4.0);
                self.chart(ui, budget);
            }
            ui.separator();
        }

        if let Some(rid) = open_ruler {
            if !self.popups.iter().any(|p| matches!(p, Popup::Actor(pid, false) if *pid == rid)) {
                self.popups.push(Popup::Actor(rid, false));
            }
            self.selected_actor = Some((rid, false));
        }
        if let Some(iid) = open_inst {
            self.selected_institution = Some(iid);
            self.show_institutions = true;
        }
        if let Some(good) = open_good {
            self.selected_good = Some(good);
            self.show_goods = true;
        }
    }
}
