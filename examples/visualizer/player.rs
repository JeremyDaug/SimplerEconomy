//! Player control window: the player's pop and firm.

use super::*;
use simpler_economy::game::econ_module::ProductionLine;
use simpler_economy::game::firm::{optional_goods, GoodPriceModes, PriceMode};
use simpler_economy::game::process::{InputType, Process};

impl Visualizer {
    pub(super) fn show_player_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_player;
        egui::Window::new("Player")
            .open(&mut open)
            .default_width(700.0)
            .default_height(750.0)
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
        // Work assignment: percent of time on a labor the firm needs.
        ui.separator();
        ui.label("Owner labor");
        let daily_time = self.state.factuals.config.labor.time_per_labor;
        let firm_needs: Vec<usize> = self.state.player_firm.and_then(|fid| self.state.actors.firms.get(&fid)).map(|f| {
            let mut needs = Vec::new();
            for line in f.production_lines() {
                if let Some(proc) = self.state.factuals.get_process(line.process) {
                    for i in &proc.inputs {
                        if self.state.factuals.get_good(i.good).is_some_and(|g| g.name.contains("work") || g.name.contains("labor") || g.name == "craftsmanship") {
                            if !needs.contains(&i.good) { needs.push(i.good); }
                        }
                    }
                }
            }
            if let Some(mgmt) = simpler_economy::game::econ_module::managerial_work_good(&self.state.factuals) {
                if !needs.contains(&mgmt) { needs.insert(0, mgmt); }
            }
            needs
        }).unwrap_or_default();
        let labor_processes: Vec<(usize, String, usize)> = self.state.factuals.processes.iter()
            .filter(|(_, p)| p.outputs.iter().any(|o| firm_needs.contains(&o.good)))
            .map(|(&pid, p)| (pid, p.name.clone(), p.outputs.first().map(|o| o.good).unwrap_or(0)))
            .collect();
        egui::Grid::new("owner_labor").striped(true).show(ui, |ui| {
            ui.label("Labor");
            ui.label("%");
            ui.label("Units/day");
            ui.end_row();
            for (i, (pid, name, _good)) in labor_processes.iter().enumerate().take(2) {
                let current = self.state.actors.pops.get(&id).map(|p| {
                    if p.job.lines.get(i).map(|l| l.process) == Some(*pid) { p.job.lines[i].target.unwrap_or(0.0) } else { 0.0 }
                }).unwrap_or(0.0);
                let mut pct = current * 100.0;
                ui.label(name);
                if self.stepper(ui, &mut pct, 5.0, 0.0, 100.0) {
                    if let Some(pop) = self.state.actors.pops.get_mut(&id) {
                        if let Some(line) = pop.job.lines.get_mut(i) {
                            line.process = *pid;
                            line.target = Some(pct / 100.0);
                        }
                    }
                }
                let units = daily_time * (pct / 100.0);
                ui.label(format!("{:.1}", units));
                ui.end_row();
            }
        });
        // Daily payment to owner.
        ui.horizontal(|ui| {
            ui.label("Daily pay:");
            let mut pay = self.state.actors.firms.get(&self.state.player_firm.unwrap_or(0))
                .map(|f| f.owner_pay).unwrap_or(0.0);
            if self.stepper(ui, &mut pay, 0.1, 0.0, 1000.0) {
                if let Some(fid) = self.state.player_firm {
                    if let Some(firm) = self.state.actors.firms.get_mut(&fid) {
                        firm.owner_pay = pay;
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Transfer to firm:");
            let mut amount = 0.0;
            ui.add(egui::DragValue::new(&mut amount).speed(0.1).range(0.0..=coin));
            if ui.button("Transfer").clicked() && amount > 0.0 {
                if let Some(coin_id) = self.state.market.principal() {
                    if let Some(pop) = self.state.actors.pops.get_mut(&id) {
                        if let Some(row) = pop.property.get_mut(&coin_id) {
                            row.quantity = (row.quantity - amount).max(0.0);
                        }
                    }
                    if let Some(firm_id) = self.state.player_firm {
                        if let Some(firm) = self.state.actors.firms.get_mut(&firm_id) {
                            let row = firm.property.entry(coin_id).or_insert_with(|| simpler_economy::game::firm::FirmPRow::new());
                            row.quantity += amount;
                        }
                    }
                }
            }
        });
    }

    fn player_firm_panel(&mut self, ui: &mut egui::Ui, id: usize) {
        ui.heading(format!("Firm {id}"));
        let (coin, complexity, work_need, fulfillment, short_days, paid_today) = {
            let Some(firm) = self.state.actors.firms.get(&id) else {
                ui.label("Firm missing.");
                return;
            };
            let coin = self.state.market.principal().and_then(|c| firm.property.get(&c).map(|r| r.quantity)).unwrap_or(0.0);
            let m = &firm.management;
            (coin, m.complexity, m.work_need, m.fulfillment, m.short_days, m.paid_today)
        };
        ui.label(format!("Coin: {:.1}", coin));
        self.budget_breakdown(ui, id);
        self.income_chart(ui, id);
        ui.label(format!("Complexity: {:.1} (need {:.1}, fulfillment {:.0}%)", complexity, work_need, fulfillment * 100.0));
        if fulfillment < 1.0 {
            ui.label(format!("Short {} days, paid {:.1} today", short_days, paid_today));
        }
        ui.separator();

        // Available processes (tech-gated, not already added).
        let firm = self.state.actors.firms.get(&id).unwrap();
        let market_tech = &self.state.market.tech;
        let firm_tech = &firm.tech;
        let holders = [firm_tech, market_tech];
        let existing: Vec<usize> = firm.production_lines().map(|l| l.process).collect();
        let mut available: Vec<(usize, String)> = self.state.factuals.processes.iter()
            .filter(|(pid, p)| {
                !existing.contains(pid)
                    && self.state.factuals.tech_tree.is_process_open(p, &holders)
                    && p.process_tags.iter().any(|t| matches!(t, simpler_economy::game::process::ProcessTag::Industrial))
            })
            .map(|(&pid, p)| (pid, p.name.clone()))
            .collect();
        if self.process_sort == 0 { available.sort_by(|a, b| a.1.cmp(&b.1)); }
        else { available.sort_by_key(|a| a.0); }
        let _ = firm;

        // Search and dropdown.
        ui.horizontal(|ui| {
            ui.label("Add:");
            if ui.selectable_label(self.process_sort == 0, "A-Z").clicked() { self.process_sort = 0; }
            if ui.selectable_label(self.process_sort == 1, "ID").clicked() { self.process_sort = 1; }
            let mut search = self.player_search.clone();
            if ui.text_edit_singleline(&mut search).changed() {
                self.player_search = search.clone();
            }
            let filtered: Vec<&(usize, String)> = available.iter()
                .filter(|(_, name)| name.to_lowercase().contains(&search.to_lowercase()))
                .collect();
            let selected_name = self.player_selected.and_then(|pid| {
                available.iter().find(|(p, _)| *p == pid).map(|(_, n)| n.clone())
            }).unwrap_or_else(|| "Select process...".to_string());
            egui::ComboBox::from_id_salt("process_select")
                .selected_text(&selected_name)
                .width(200.0)
                .show_ui(ui, |ui| {
                    for (pid, name) in &filtered {
                        if ui.selectable_label(self.player_selected == Some(*pid), name).clicked() {
                            self.player_selected = Some(*pid);
                        }
                    }
                    if filtered.is_empty() {
                        ui.label("No matches.");
                    }
                });
            let can_add = self.player_selected.is_some_and(|pid| available.iter().any(|(p, _)| *p == pid));
            if ui.add_enabled(can_add, egui::Button::new("Add")).clicked() {
                if let Some(pid) = self.player_selected {
                    let goods: Vec<usize> = self.state.factuals.get_process(pid).map(|p| {
                        let mut g: Vec<usize> = p.inputs.iter().map(|i| i.good).collect();
                        g.extend(p.outputs.iter().map(|o| o.good));
                        g
                    }).unwrap_or_default();
                    if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                        let inputs = self.state.factuals.get_process(pid).map(optional_goods).unwrap_or_default();
                        firm.add_production_line(ProductionLine {
                            process: pid,
                            target: Some(1.0),
                            inputs,
                            attempted: 0.0,
                            completed: 0.0,
                        });
                        for good in goods {
                            if self.state.factuals.get_good(good).is_some_and(|g| g.is_buyable()) {
                                firm.price_modes.entry(good).or_default();
                            }
                        }
                    }
                    self.player_selected = None;
                }
            }
        });

        // Process detail.
        if let Some(pid) = self.player_selected {
            if let Some(proc) = self.state.factuals.get_process(pid) {
                self.process_detail(ui, proc);
            }
        }

        ui.separator();
        ui.label("Lines");
        let lines: Vec<(usize, usize, f64, Vec<usize>, f64, f64)> = self.state.actors.firms.get(&id)
            .map(|f| (0..f.production_line_count()).map(|at| {
                let line = f.production_line_at(at);
                (at, line.process, line.target.unwrap_or(line.attempted), line.inputs.clone(), line.attempted, line.completed)
            }).collect())
            .unwrap_or_default();
        let mut to_remove: Vec<usize> = Vec::new();
        for (at, process, target, inputs, attempted, completed) in lines {
            let name = self.state.factuals.get_process(process).map(|p| p.name.clone()).unwrap_or_default();
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    if at > 0 && ui.small_button("^").clicked() {
                        if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                            firm.move_production_line(at, at - 1);
                        }
                    }
                    let count = self.state.actors.firms.get(&id).map(|f| f.production_line_count()).unwrap_or(0);
                    if at + 1 < count && ui.small_button("v").clicked() {
                        if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                            firm.move_production_line(at, at + 1);
                        }
                    }
                    ui.label(format!("Line {at}: {name}"));
                    ui.label(format!("(attempted {:.1}, completed {:.1})", attempted, completed));
                    if target <= 0.0 && ui.small_button("x").clicked() {
                        to_remove.push(at);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Target:");
                    let mut value = target;
                    if self.stepper(ui, &mut value, 1.0, 0.0, 1000.0) {
                        if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                            firm.production_line_at_mut(at).target = Some(value);
                        }
                    }
                });
                if let Some(proc) = self.state.factuals.get_process(process) {
                    let optionals: Vec<usize> = proc.inputs.iter()
                        .filter(|i| i.is_optional() && i.good != simpler_economy::game::good::TIME)
                        .flat_map(|i| i.members().iter().copied())
                        .collect();
                    if !optionals.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label("Optionals:");
                            for good in &optionals {
                                let gname = self.state.factuals.get_good(*good).map(|g| g.name.clone()).unwrap_or_default();
                                let mut on = inputs.contains(good);
                                if ui.checkbox(&mut on, &gname).changed() {
                                    if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                                        let line = firm.production_line_at_mut(at);
                                        if on { if !line.inputs.contains(good) { line.inputs.push(*good); } }
                                        else { line.inputs.retain(|&g| g != *good); }
                                    }
                                }
                            }
                        });
                    }
                    // Input and output tables side by side.
                    let mut clicks = Vec::new();
                    let mut edits: Vec<(usize, bool, Option<PriceMode>)> = Vec::new();
                    ui.columns(2, |cols| {
                        self.line_input_table(&mut cols[0], id, proc, &mut clicks, &mut edits);
                        self.line_output_table(&mut cols[1], id, proc, &mut clicks, &mut edits);
                    });
                    for good in clicks {
                        if !self.popups.iter().any(|p| matches!(p, Popup::GoodDetail(g) if *g == good)) {
                            self.popups.push(Popup::GoodDetail(good));
                        }
                    }
                    if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                        for (good, is_bid, mode) in edits {
                            let entry = firm.price_modes.entry(good).or_default();
                            if is_bid { entry.bid = mode; } else { entry.ask = mode; }
                        }
                    }
                    // Line estimate and yesterday's results.
                    self.line_summary(ui, id, proc);
                    self.line_chart(ui, id, proc.id);
                }
            });
        }
        if !to_remove.is_empty() {
            if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                for at in to_remove.into_iter().rev() {
                    firm.remove_production_line(at);
                }
            }
        }

        ui.separator();
        self.price_mode_panel(ui, id);
    }

    fn process_detail(&self, ui: &mut egui::Ui, proc: &Process) {
        ui.group(|ui| {
            ui.label(format!("Process: {}", proc.name));
            let market = &self.state.market;
            let price = |good: usize| market.price(good);

            // Inputs.
            ui.columns(2, |cols| {
                cols[0].label("Inputs");
                let mut input_cost = 0.0;
                for input in &proc.inputs {
                    let gname = self.state.factuals.get_good(input.good).map(|g| g.name.clone()).unwrap_or_default();
                    let p = price(input.good);
                    let cost = input.amount * p;
                    let kind = match input.input_type {
                        InputType::Destroyed => "destroyed",
                        InputType::Consumed => "consumed",
                        InputType::Capital => "capital",
                        InputType::Factor => "factor",
                    };
                    let opt = if input.is_optional() { " (optional)" } else { "" };
                    cols[0].label(format!("  {gname}: {:.2} @ {:.3} = {:.2} [{kind}]{opt}", input.amount, p, cost));
                    if !input.is_optional() && !matches!(input.input_type, InputType::Factor) {
                        input_cost += cost;
                    }
                }
                cols[0].label(format!("Est. cost: {:.2}", input_cost));

                // Outputs.
                cols[1].label("Outputs");
                let mut output_value = 0.0;
                for (i, output) in proc.outputs.iter().enumerate() {
                    let gname = self.state.factuals.get_good(output.good).map(|g| g.name.clone()).unwrap_or_default();
                    let p = price(output.good);
                    let value = output.amount * p;
                    let tag = if i == 0 { "main" } else { "secondary" };
                    cols[1].label(format!("  {gname}: {:.2} @ {:.3} = {:.2} [{tag}]", output.amount, p, value));
                    output_value += value;
                }
                cols[1].label(format!("Est. value: {:.2}", output_value));
            });

            let profit = {
                let mut cost = 0.0;
                let mut value = 0.0;
                for input in &proc.inputs {
                    if !input.is_optional() && !matches!(input.input_type, InputType::Factor) {
                        cost += input.amount * price(input.good);
                    }
                }
                for output in &proc.outputs {
                    value += output.amount * price(output.good);
                }
                value - cost
            };
            ui.label(format!("Est. profit/run: {:.2}", profit));

            // Connecting lines: inputs that are also outputs.
            let input_goods: Vec<usize> = proc.inputs.iter().map(|i| i.good).collect();
            let output_goods: Vec<usize> = proc.outputs.iter().map(|o| o.good).collect();
            let linked: Vec<usize> = input_goods.iter().filter(|g| output_goods.contains(g)).copied().collect();
            if !linked.is_empty() {
                ui.label("Linked (input and output):");
                for good in linked {
                    let gname = self.state.factuals.get_good(good).map(|g| g.name.clone()).unwrap_or_default();
                    ui.label(format!("  {gname}"));
                }
            }
        });
    }


    fn stepper(&mut self, ui: &mut egui::Ui, val: &mut f64, step: f64, min: f64, max: f64) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui.small_button("-").clicked() {
                *val = (*val - step).clamp(min, max);
                changed = true;
            }
            if ui.add(egui::DragValue::new(val).speed(step).range(min..=max)).changed() {
                changed = true;
            }
            if ui.small_button("+").clicked() {
                *val = (*val + step).clamp(min, max);
                changed = true;
            }
        });
        changed
    }

    fn colored_num(&self, ui: &mut egui::Ui, val: f64, good_if_positive: bool) {
        let color = if val.abs() < 0.01 { egui::Color32::GRAY }
            else if (val > 0.0) == good_if_positive { egui::Color32::GREEN }
            else { egui::Color32::RED };
        ui.colored_label(color, format!("{:.1}", val));
    }



    fn mode_price(&self, good: usize, mode: PriceMode, _firm_id: usize) -> f64 {
        match mode {
            PriceMode::Absolute(v) => v,
            PriceMode::Relative(pct) => self.state.market.price(good) * (1.0 + pct / 100.0),
            PriceMode::Cost(pct) => self.state.market.price(good) * (1.0 + pct / 100.0),
        }
    }

    fn price_editor(&self, ui: &mut egui::Ui, good: usize, process: usize, current: Option<PriceMode>, is_bid: bool, allow_cost: bool) -> Option<Option<PriceMode>> {
        let sel = match current {
            Some(PriceMode::Absolute(_)) => "Abs",
            Some(PriceMode::Relative(_)) => "Rel%",
            Some(PriceMode::Cost(_)) => "Cost%",
            None => "-",
        };
        let mut result = None;
        let id = if is_bid { format!("bid_{process}_{good}") } else { format!("ask_{process}_{good}") };
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(id).selected_text(sel).width(50.0).show_ui(ui, |ui| {
                if ui.selectable_label(current.is_none(), "-").clicked() { result = Some(None); }
                if ui.selectable_label(matches!(current, Some(PriceMode::Absolute(_))), "Abs").clicked() {
                    result = Some(Some(PriceMode::Absolute(current.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(1.0))));
                }
                if ui.selectable_label(matches!(current, Some(PriceMode::Relative(_))), "Rel%").clicked() {
                    result = Some(Some(PriceMode::Relative(current.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0))));
                }
                if allow_cost && ui.selectable_label(matches!(current, Some(PriceMode::Cost(_))), "Cost%").clicked() {
                    result = Some(Some(PriceMode::Cost(current.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0))));
                }
            });
            let mut val = current.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0);
            let is_pct = matches!(current, Some(PriceMode::Relative(_)) | Some(PriceMode::Cost(_)));
            let step = if is_pct { 1.0 } else { 0.01 };
            let suffix = if is_pct { "%" } else { "" };
            if ui.small_button("-").clicked() { val = (val - step).clamp(-100.0, 10000.0); result = Some(current.map(|m| match m { PriceMode::Absolute(_) => PriceMode::Absolute(val), PriceMode::Relative(_) => PriceMode::Relative(val), PriceMode::Cost(_) => PriceMode::Cost(val) })); }
            if ui.add(egui::DragValue::new(&mut val).speed(step).range(-100.0..=10000.0).suffix(suffix)).changed() {
                result = Some(current.map(|m| match m { PriceMode::Absolute(_) => PriceMode::Absolute(val), PriceMode::Relative(_) => PriceMode::Relative(val), PriceMode::Cost(_) => PriceMode::Cost(val) }));
            }
            if ui.small_button("+").clicked() { val = (val + step).clamp(-100.0, 10000.0); result = Some(current.map(|m| match m { PriceMode::Absolute(_) => PriceMode::Absolute(val), PriceMode::Relative(_) => PriceMode::Relative(val), PriceMode::Cost(_) => PriceMode::Cost(val) })); }
        });
        result
    }

    fn line_input_table(&self, ui: &mut egui::Ui, firm_id: usize, proc: &Process, clicks: &mut Vec<usize>, edits: &mut Vec<(usize, bool, Option<PriceMode>)>) {
        let firm = self.state.actors.firms.get(&firm_id);
        let market = &self.state.market;
        ui.label("Inputs");
        egui::Grid::new(format!("in_{}", proc.id)).striped(true).show(ui, |ui| {
            ui.label("Good");
            ui.label("Held");
            ui.label("Bid");
            ui.label("Final");
            ui.label("Bought");
            ui.label("Consumed");
            ui.label("Used");
            ui.label("Lost");
            ui.end_row();
            let mut market_cost = 0.0;
            let mut bid_cost = 0.0;
            for input in &proc.inputs {
                if input.good == simpler_economy::game::good::TIME { continue; }
                let name = self.state.factuals.get_good(input.good).map(|g| g.name.clone()).unwrap_or_default();
                let (held, bought, consumed, used, lost) = firm.map(|f| {
                    let bought = f.day_bought.get(&input.good).copied().unwrap_or(0.0);
                    let row = f.property.get(&input.good);
                    (row.map(|r| r.quantity).unwrap_or(0.0), bought, row.map(|r| r.last_consumed).unwrap_or(0.0), row.map(|r| r.used).unwrap_or(0.0), row.map(|r| r.last_lost).unwrap_or(0.0))
                }).unwrap_or((0.0, 0.0, 0.0, 0.0, 0.0));
                if ui.link(&name).clicked() {
                    clicks.push(input.good);
                }
                ui.label(format!("{:.1}", held));
                let mode = firm.and_then(|f| f.price_modes.get(&input.good).and_then(|m| m.bid));
                if let Some(new_mode) = self.price_editor(ui, input.good, proc.id, mode, true, false) {
                    edits.push((input.good, true, new_mode));
                }
                let final_bid = mode.map(|m| self.mode_price(input.good, m, firm_id)).unwrap_or(market.price(input.good));
                ui.label(format!("{:.2}", final_bid));
                self.colored_num(ui, bought, true);
                self.colored_num(ui, consumed, false);
                self.colored_num(ui, used, false);
                self.colored_num(ui, lost, false);
                ui.end_row();
                let mp = market.price(input.good);
                let bid = firm.and_then(|f| f.deal.bid_abs.get(&input.good).copied()).unwrap_or(mp);
                market_cost += bought * mp;
                bid_cost += bought * bid;
            }
            ui.label("Cost");
            ui.colored_label(egui::Color32::RED, format!("Mkt: {:.1}", market_cost));
            ui.colored_label(egui::Color32::RED, format!("Bid: {:.1}", bid_cost));
            ui.label("");
            ui.label("");
            ui.end_row();
        });
    }

    fn line_output_table(&self, ui: &mut egui::Ui, firm_id: usize, proc: &Process, clicks: &mut Vec<usize>, edits: &mut Vec<(usize, bool, Option<PriceMode>)>) {
        let firm = self.state.actors.firms.get(&firm_id);
        let market = &self.state.market;
        ui.label("Outputs");
        egui::Grid::new(format!("out_{}", proc.id)).striped(true).show(ui, |ui| {
            ui.label("Good");
            ui.label("Held");
            ui.label("Change");
            ui.label("Ask");
            ui.label("Final");
            ui.label("Produced");
            ui.label("Sold");
            ui.end_row();
            let mut market_rev = 0.0;
            let mut ask_rev = 0.0;
            for output in &proc.outputs {
                let name = self.state.factuals.get_good(output.good).map(|g| g.name.clone()).unwrap_or_default();
                let (held, produced, sold) = firm.map(|f| {
                    let row = f.property.get(&output.good);
                    (row.map(|r| r.quantity).unwrap_or(0.0), row.map(|r| r.made).unwrap_or(0.0), row.map(|r| r.sold).unwrap_or(0.0))
                }).unwrap_or((0.0, 0.0, 0.0));
                let throughput = sold - produced;
                if ui.link(&name).clicked() {
                    clicks.push(output.good);
                }
                ui.label(format!("{:.1}", held));
                self.colored_num(ui, throughput, true);
                let mode = firm.and_then(|f| f.price_modes.get(&output.good).and_then(|m| m.ask));
                if let Some(new_mode) = self.price_editor(ui, output.good, proc.id, mode, false, true) {
                    edits.push((output.good, false, new_mode));
                }
                let final_ask = mode.map(|m| self.mode_price(output.good, m, firm_id)).unwrap_or(market.price(output.good));
                ui.label(format!("{:.2}", final_ask));
                self.colored_num(ui, produced, true);
                self.colored_num(ui, sold, true);
                ui.end_row();
                let mp = market.price(output.good);
                let ask = firm.and_then(|f| f.deal.ask_abs.get(&output.good).copied()).unwrap_or(mp);
                market_rev += sold * mp;
                ask_rev += sold * ask;
            }
            ui.label("Revenue");
            ui.colored_label(egui::Color32::GREEN, format!("Mkt: {:.1}", market_rev));
            ui.colored_label(egui::Color32::GREEN, format!("Ask: {:.1}", ask_rev));
            ui.label("");
            ui.end_row();
        });
    }




    fn income_chart(&mut self, ui: &mut egui::Ui, firm_id: usize) {
        use super::charts::{ChartSpec, Series};
        let hist = self.firm_history.get(&firm_id);
        let (income, expenses): (Vec<_>, Vec<_>) = hist.map(|h| {
            (h.iter().map(|d| (d.day, d.income)).collect(), h.iter().map(|d| (d.day, d.expenses)).collect())
        }).unwrap_or_default();
        if income.is_empty() { return; }
        let spec = ChartSpec::lines("player/income", "Income vs Expense", vec![
            Series::new(0, "Income", income).colored(super::charts::FIRM),
            Series::new(1, "Expenses", expenses).colored(super::charts::EXPENSES),
        ]).size(egui::vec2(300.0, 120.0));
        self.chart(ui, spec);
    }

    fn budget_breakdown(&self, ui: &mut egui::Ui, firm_id: usize) {
        let firm = self.state.actors.firms.get(&firm_id);
        let pay = firm.map(|f| f.owner_pay).unwrap_or(0.0);
        let mut input_cost = 0.0;
        let mut revenue = 0.0;
        if let Some(f) = firm {
            for line in f.production_lines() {
                if let Some(proc) = self.state.factuals.get_process(line.process) {
                    for input in &proc.inputs {
                        if input.good == simpler_economy::game::good::TIME { continue; }
                        let bought = f.day_bought.get(&input.good).copied().unwrap_or(0.0);
                        input_cost += bought * self.state.market.price(input.good);
                    }
                    for output in &proc.outputs {
                        let sold = f.property.get(&output.good).map(|r| r.sold).unwrap_or(0.0);
                        revenue += sold * self.state.market.price(output.good);
                    }
                }
            }
        }
        let dividend = firm.map(|f| f.budget.dividend).unwrap_or(0.0);
        egui::Grid::new("budget").striped(true).show(ui, |ui| {
            ui.label("");
            ui.label("Amount");
            ui.end_row();
            ui.label("Revenue");
            self.colored_num(ui, revenue, true);
            ui.end_row();
            ui.label("Inputs");
            self.colored_num(ui, input_cost, false);
            ui.end_row();
            ui.label("Owner pay");
            self.colored_num(ui, pay, false);
            ui.end_row();
            ui.label("Dividend");
            self.colored_num(ui, dividend, false);
            ui.end_row();
            ui.label("Net");
            self.colored_num(ui, revenue - input_cost - pay - dividend, true);
            ui.end_row();
        });
    }


    fn line_chart(&mut self, ui: &mut egui::Ui, firm_id: usize, process: usize) {
        use super::charts::{ChartSpec, Series};
        let hist = self.line_history.get(&(firm_id, process));
        let Some(h) = hist else { return };
        if h.is_empty() { return; }
        let rev: Vec<_> = h.iter().map(|(d, r, _)| (*d, *r)).collect();
        let cost: Vec<_> = h.iter().map(|(d, _, c)| (*d, *c)).collect();
        let profit: Vec<_> = h.iter().map(|(d, r, c)| (*d, r - c)).collect();
        let spec = ChartSpec::lines(format!("line/{firm_id}/{process}"), "Line budget", vec![
            Series::new(0, "Revenue", rev).colored(super::charts::FIRM),
            Series::new(1, "Expenses", cost).colored(super::charts::EXPENSES),
            Series::new(2, "Profit", profit).colored(super::charts::LINE),
        ]).size(egui::vec2(400.0, 150.0));
        self.chart(ui, spec);
    }

    fn line_summary(&self, ui: &mut egui::Ui, firm_id: usize, proc: &Process) {
        let firm = self.state.actors.firms.get(&firm_id);
        let market = &self.state.market;
        let mut est_cost = 0.0;
        let mut est_rev = 0.0;
        let mut yest_cost = 0.0;
        let mut yest_rev = 0.0;
        for input in &proc.inputs {
            if input.good == simpler_economy::game::good::TIME { continue; }
            let mode = firm.and_then(|f| f.price_modes.get(&input.good).and_then(|m| m.bid));
            let price = mode.map(|m| self.mode_price(input.good, m, firm_id)).unwrap_or(market.price(input.good));
            est_cost += input.amount * price;
            let bought = firm.and_then(|f| f.day_bought.get(&input.good).copied()).unwrap_or(0.0);
            yest_cost += bought * market.price(input.good);
        }
        for output in &proc.outputs {
            let mode = firm.and_then(|f| f.price_modes.get(&output.good).and_then(|m| m.ask));
            let price = mode.map(|m| self.mode_price(output.good, m, firm_id)).unwrap_or(market.price(output.good));
            est_rev += output.amount * price;
            let sold = firm.and_then(|f| f.property.get(&output.good).map(|r| r.sold)).unwrap_or(0.0);
            yest_rev += sold * market.price(output.good);
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Estimate:");
            ui.colored_label(egui::Color32::RED, format!("cost {:.1}", est_cost));
            ui.colored_label(egui::Color32::GREEN, format!("rev {:.1}", est_rev));
            let margin = est_rev - est_cost;
            ui.colored_label(if margin >= 0.0 { egui::Color32::GREEN } else { egui::Color32::RED }, format!("margin {:.1}", margin));
            ui.separator();
            ui.label("Yesterday:");
            ui.colored_label(egui::Color32::RED, format!("cost {:.1}", yest_cost));
            ui.colored_label(egui::Color32::GREEN, format!("rev {:.1}", yest_rev));
            let ymargin = yest_rev - yest_cost;
            ui.colored_label(if ymargin >= 0.0 { egui::Color32::GREEN } else { egui::Color32::RED }, format!("margin {:.1}", ymargin));
        });
    }

    fn price_mode_panel(&mut self, ui: &mut egui::Ui, firm_id: usize) {
        // Auto-add needed goods to the price list.
        let needed: Vec<usize> = self.state.actors.firms.get(&firm_id).map(|f| {
            let mut n = Vec::new();
            for line in f.production_lines() {
                if let Some(proc) = self.state.factuals.get_process(line.process) {
                    for i in &proc.inputs {
                        if self.state.factuals.get_good(i.good).is_some_and(|g| g.is_buyable()) && !n.contains(&i.good) {
                            n.push(i.good);
                        }
                    }
                    for o in &proc.outputs {
                        if self.state.factuals.get_good(o.good).is_some_and(|g| g.is_buyable()) && !n.contains(&o.good) {
                            n.push(o.good);
                        }
                    }
                }
            }
            if let Some(mgmt) = simpler_economy::game::econ_module::managerial_work_good(&self.state.factuals) {
                if !n.contains(&mgmt) { n.push(mgmt); }
            }
            n
        }).unwrap_or_default();
        if let Some(firm) = self.state.actors.firms.get_mut(&firm_id) {
            for good in &needed {
                firm.price_modes.entry(*good).or_default();
            }
        }
        ui.label("Price modes");
        let coin_id = self.state.market.principal();
        if let Some(coin) = coin_id {
            let held = self.state.actors.firms.get(&firm_id)
                .and_then(|f| f.property.get(&coin).map(|r| r.quantity))
                .unwrap_or(0.0);
            let name = self.state.factuals.get_good(coin).map(|g| g.name.clone()).unwrap_or_else(|| "Coin".into());
            ui.label(format!("{name}: {:.2}", held));
            ui.separator();
        }
        // Determine inputs, outputs, and other needed goods.
        let (inputs, outputs, needed, is_merchant) = self.state.actors.firms.get(&firm_id).map(|f| {
            let mut ins = std::collections::HashSet::new();
            let mut outs = std::collections::HashSet::new();
            let mut need = std::collections::HashSet::new();
            for line in f.production_lines() {
                if let Some(proc) = self.state.factuals.get_process(line.process) {
                    for i in &proc.inputs { ins.insert(i.good); need.insert(i.good); }
                    for o in &proc.outputs { outs.insert(o.good); }
                }
            }
            // Management work is always needed.
            if let Some(mgmt) = simpler_economy::game::econ_module::managerial_work_good(&self.state.factuals) {
                need.insert(mgmt);
            }
            (ins, outs, need, f.is_border_merchant())
        }).unwrap_or_default();
        let existing: Vec<usize> = self.state.actors.firms.get(&firm_id)
            .map(|f| f.price_modes.keys().copied().filter(|&g| Some(g) != coin_id).collect())
            .unwrap_or_default();
        let mut to_update: Vec<(usize, GoodPriceModes)> = Vec::new();
        egui::Grid::new("price_grid").striped(true).show(ui, |ui| {
            ui.label("Good");
            ui.label("Held");
            ui.label("Bid");
            ui.label("Bid value");
            ui.label("Final");
            ui.label("Ask");
            ui.label("Ask value");
            ui.label("Final");
            ui.label("Bought");
            ui.label("Sold");
            ui.label("Offered");
            ui.label("Sought");
            ui.label("Net");
            ui.end_row();
            for good in &existing {
                let modes = self.state.actors.firms.get(&firm_id)
                    .and_then(|f| f.price_modes.get(good).copied())
                    .unwrap_or_default();
                let gname = self.state.factuals.get_good(*good).map(|g| g.name.clone()).unwrap_or_default();
                let can_bid = is_merchant || inputs.contains(good) || needed.contains(good);
                let can_ask = is_merchant || outputs.contains(good);
                if ui.link(&gname).clicked() {
                    if !self.popups.iter().any(|p| matches!(p, Popup::GoodDetail(g) if *g == *good)) {
                        self.popups.push(Popup::GoodDetail(*good));
                    }
                }
                let held = self.state.actors.firms.get(&firm_id)
                    .and_then(|f| f.property.get(good).map(|r| r.quantity))
                    .unwrap_or(0.0);
                ui.label(format!("{:.1}", held));
                let mut new_modes = modes;
                if can_bid {
                    let sel = match modes.bid {
                        Some(PriceMode::Absolute(_)) => "Abs",
                        Some(PriceMode::Relative(_)) => "Rel%",
                        Some(PriceMode::Cost(_)) => "Cost%",
                        None => "-",
                    };
                    egui::ComboBox::from_id_salt(("bid", *good)).selected_text(sel).width(60.0).show_ui(ui, |ui| {
                        if ui.selectable_label(modes.bid.is_none(), "-").clicked() { new_modes.bid = None; }
                        if ui.selectable_label(matches!(modes.bid, Some(PriceMode::Absolute(_))), "Abs").clicked() {
                            new_modes.bid = Some(PriceMode::Absolute(modes.bid.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(1.0)));
                        }
                        if ui.selectable_label(matches!(modes.bid, Some(PriceMode::Relative(_))), "Rel%").clicked() {
                            new_modes.bid = Some(PriceMode::Relative(modes.bid.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0)));
                        }
                        // Cost% only for goods the firm produces (outputs) or merchants.
                        if can_ask || is_merchant {
                            if ui.selectable_label(matches!(modes.bid, Some(PriceMode::Cost(_))), "Cost%").clicked() {
                                new_modes.bid = Some(PriceMode::Cost(modes.bid.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0)));
                            }
                        }
                    });
                    let mut val = modes.bid.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0);
                    let is_pct = matches!(modes.bid, Some(PriceMode::Relative(_)) | Some(PriceMode::Cost(_)));
                    let step = if is_pct { 1.0 } else { 0.01 };
                    if self.stepper(ui, &mut val, step, -100.0, 10000.0) {
                        new_modes.bid = match new_modes.bid {
                            Some(PriceMode::Absolute(_)) => Some(PriceMode::Absolute(val)),
                            Some(PriceMode::Relative(_)) => Some(PriceMode::Relative(val)),
                            Some(PriceMode::Cost(_)) => Some(PriceMode::Cost(val)),
                            None => None,
                        };
                    }
                    let final_bid = modes.bid.map(|m| self.mode_price(*good, m, firm_id)).unwrap_or(self.state.market.price(*good));
                    ui.label(format!("{:.2}", final_bid));
                } else {
                    ui.label("-");
                    ui.label("-");
                    ui.label("-");
                }
                if can_ask {
                    let sel = match modes.ask {
                        Some(PriceMode::Absolute(_)) => "Abs",
                        Some(PriceMode::Relative(_)) => "Rel%",
                        Some(PriceMode::Cost(_)) => "Cost%",
                        None => "-",
                    };
                    egui::ComboBox::from_id_salt(("ask", *good)).selected_text(sel).width(60.0).show_ui(ui, |ui| {
                        if ui.selectable_label(modes.ask.is_none(), "-").clicked() { new_modes.ask = None; }
                        if ui.selectable_label(matches!(modes.ask, Some(PriceMode::Absolute(_))), "Abs").clicked() {
                            new_modes.ask = Some(PriceMode::Absolute(modes.ask.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(1.0)));
                        }
                        if ui.selectable_label(matches!(modes.ask, Some(PriceMode::Relative(_))), "Rel%").clicked() {
                            new_modes.ask = Some(PriceMode::Relative(modes.ask.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0)));
                        }
                        if ui.selectable_label(matches!(modes.ask, Some(PriceMode::Cost(_))), "Cost%").clicked() {
                            new_modes.ask = Some(PriceMode::Cost(modes.ask.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0)));
                        }
                    });
                    let mut val = modes.ask.map(|m| match m { PriceMode::Absolute(v) | PriceMode::Relative(v) | PriceMode::Cost(v) => v }).unwrap_or(0.0);
                    let is_pct = matches!(modes.ask, Some(PriceMode::Relative(_)) | Some(PriceMode::Cost(_)));
                    let step = if is_pct { 1.0 } else { 0.01 };
                    if self.stepper(ui, &mut val, step, -100.0, 10000.0) {
                        new_modes.ask = match new_modes.ask {
                            Some(PriceMode::Absolute(_)) => Some(PriceMode::Absolute(val)),
                            Some(PriceMode::Relative(_)) => Some(PriceMode::Relative(val)),
                            Some(PriceMode::Cost(_)) => Some(PriceMode::Cost(val)),
                            None => None,
                        };
                    }
                    let final_ask = modes.ask.map(|m| self.mode_price(*good, m, firm_id)).unwrap_or(self.state.market.price(*good));
                    ui.label(format!("{:.2}", final_ask));
                } else {
                    ui.label("-");
                    ui.label("-");
                    ui.label("-");
                }
                // Bought/sold/offered/sought/net.
                let (bought, sold, offered, sought) = self.state.actors.firms.get(&firm_id).map(|f| {
                    let bought = f.day_bought.get(good).copied().unwrap_or(0.0);
                    let sold = f.property.get(good).map(|r| r.sold).unwrap_or(0.0);
                    let offered = f.day_offered.get(good).copied().unwrap_or(0.0);
                    let sought = f.day_sought.get(good).copied().unwrap_or(0.0);
                    (bought, sold, offered, sought)
                }).unwrap_or((0.0, 0.0, 0.0, 0.0));
                let mp = self.state.market.price(*good);
                let net = sold * mp - bought * mp;
                self.colored_num(ui, bought, true);
                self.colored_num(ui, sold, true);
                ui.label(format!("{:.1}", offered));
                ui.label(format!("{:.1}", sought));
                self.colored_num(ui, net, true);
                ui.end_row();
                if new_modes != modes { to_update.push((*good, new_modes)); }
            }
        });
        if let Some(firm) = self.state.actors.firms.get_mut(&firm_id) {
            for (good, modes) in to_update { firm.price_modes.insert(good, modes); }
        }
        // Dropdown of tradeable goods not already selected, excluding coin.
        let mut available: Vec<(usize, String)> = self.state.factuals.goods.iter()
            .filter(|(gid, g)| g.is_buyable() && Some(**gid) != coin_id && !existing.contains(gid))
            .map(|(&gid, g)| (gid, g.name.clone()))
            .collect();
        if self.goods_sort == 0 { available.sort_by(|a, b| a.1.cmp(&b.1)); }
        else { available.sort_by_key(|a| a.0); }
        ui.horizontal(|ui| {
            if ui.selectable_label(self.goods_sort == 0, "A-Z").clicked() { self.goods_sort = 0; }
            if ui.selectable_label(self.goods_sort == 1, "ID").clicked() { self.goods_sort = 1; }
            let selected = self.player_good_selected.and_then(|gid| {
                available.iter().find(|(g, _)| *g == gid).map(|(_, n)| n.clone())
            }).unwrap_or_else(|| "Add good...".into());
            egui::ComboBox::from_id_salt("good_select")
                .selected_text(&selected)
                .width(160.0)
                .show_ui(ui, |ui| {
                    for (gid, name) in &available {
                        if ui.selectable_label(self.player_good_selected == Some(*gid), name).clicked() {
                            self.player_good_selected = Some(*gid);
                        }
                    }
                    if available.is_empty() { ui.label("None available."); }
                });
            let can_add = self.player_good_selected.is_some_and(|gid| available.iter().any(|(g, _)| *g == gid));
            if ui.add_enabled(can_add, egui::Button::new("Add")).clicked() {
                if let Some(gid) = self.player_good_selected {
                    if let Some(firm) = self.state.actors.firms.get_mut(&firm_id) {
                        firm.price_modes.entry(gid).or_default();
                    }
                    self.player_good_selected = None;
                }
            }
        });
    }

}
