//! Actor Records window: pop and firm tables, detail charts, shareholders, foundings and deaths.

use super::*;

impl Visualizer {
    pub(super) fn show_actors_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_actors;
        egui::Window::new("Actor Records")
            .open(&mut open)
            .default_width(1100.0)
            .default_height(700.0)
            .show(ctx, |ui| {
                self.actors_body(ui, true);
            });
        self.show_actors = open;
    }

    pub(super) fn actors_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        egui::ScrollArea::vertical().id_salt("actors_body").auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.selectable_label(self.actor_tab == 0, "Pops").clicked() {
                self.actor_tab = 0;
            }
            if ui.selectable_label(self.actor_tab == 1, "Firms").clicked() {
                self.actor_tab = 1;
            }
            if allow_popout && ui.button("Pop out").on_hover_text("Move this window into its own OS window.").clicked() {
                self.actors_detached = true;
                self.show_actors = false;
            }
            if ui.selectable_label(self.hide_dead, "Hide dead").on_hover_text("Leave dead pops and firms out of the tables and charts.").clicked() {
                self.hide_dead = !self.hide_dead;
            }
            if ui.button("Show all").on_hover_text("Bring back every pop and firm hidden by a right-click.").clicked() {
                self.hidden_pops.clear();
                self.hidden_firms.clear();
            }
            self.chart_controls(ui, "actors");
        });
        ui.separator();
        let detail_shown = match self.selected_actor {
            Some((id, true)) => self.firm_history.contains_key(&id),
            Some((id, false)) => self.pop_history.contains_key(&id),
            None => false,
        };
        if detail_shown {
            let title = self.section_title("actors/detail");
            self.show_section(ui, "actors/detail", &title);
        }
        if self.actor_tab == 0 {
            self.show_section(ui, "actors/pop-charts", "Pop charts");
            self.show_section(ui, "actors/pop-table", "Pops");
        } else {
            self.show_section(ui, "actors/firm-charts", "Firm charts");
            self.show_section(ui, "actors/firm-table", "Firms");
        }
        self.show_section(ui, "actors/life", "Foundings and deaths");
        });
    }

    /// # Pop Chart
    ///
    /// One chart of every shown pop by `value`. Left-click selects a pop and
    /// right-click hides it.
    pub(super) fn pop_chart(&mut self, ui: &mut egui::Ui, name: &str, title: &str, size: egui::Vec2, value: impl Fn(&PopDay) -> f64) {
        let spec = ChartSpec::lines(format!("actors/pops/{name}"), title, self.pop_series(value))
            .size(size)
            .clickable();
        let action = self.chart(ui, spec);
        self.hide_actor(action);
    }

    /// # Firm Chart
    ///
    /// One chart of every shown firm by `value`, clicked like [`Self::pop_chart`].
    pub(super) fn firm_chart(&mut self, ui: &mut egui::Ui, name: &str, title: &str, size: egui::Vec2, value: impl Fn(&FirmDay) -> f64) {
        let spec = ChartSpec::lines(format!("actors/firms/{name}"), title, self.firm_series(value))
            .size(size)
            .clickable();
        let action = self.chart(ui, spec);
        self.hide_actor(action);
    }

    /// # Firm Detail Charts
    ///
    /// Wealth, reserve and budget for firm `id`.
    pub(super) fn firm_detail_charts(&mut self, ui: &mut egui::Ui, id: usize, size: egui::Vec2) {
        let Some(hist) = self.firm_history.get(&id) else { return };
        let line = |name: &str, title: &str, color, value: fn(&FirmDay) -> f64| {
            ChartSpec::lines(format!("actors/firm-detail/{name}"), title, vec![
                Series::new(id, title, hist.iter().map(|d| (d.day, value(d))).collect()).colored(color),
            ]).size(size)
        };
        let wealth = line("wealth", "Wealth (goods at market price)", charts::LINE, |d| d.savings);
        let reserve = line("reserve", "Reserve", charts::SAVINGS, |d| d.reserve_rate);
        let budget = ChartSpec::stack(
            "actors/firm-detail/budget", "Budget",
            hist.iter().map(|d| d.day).collect(),
            vec![
                Layer::new("income", charts::INCOME, Side::Up, hist.iter().map(|d| d.income)),
                Layer::new("coin", charts::INCOME, Side::Up, hist.iter().map(|d| d.coin)),
                Layer::new("assets", charts::SAVINGS, Side::Up, hist.iter().map(|d| d.assets)),
                Layer::new("expenses", charts::EXPENSES, Side::Down, hist.iter().map(|d| d.expenses)),
            ],
        ).size(egui::vec2(size.x * 2.0 + 20.0, size.y * 1.1)).symmetric();
        ui.horizontal(|ui| {
            self.chart(ui, wealth);
            self.chart(ui, reserve);
        });
        self.chart(ui, budget);
        self.shareholder_panel(ui, id);
    }

    /// # Pop Detail Charts
    ///
    /// Size, migration, time use, standard of living and budget for pop `id`.
    pub(super) fn pop_detail_charts(&mut self, ui: &mut egui::Ui, id: usize, size: egui::Vec2) {
        let Some(hist) = self.pop_history.get(&id) else { return };
        let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
        let line = |name: &str, title: &str, color, value: fn(&PopDay) -> f64| {
            ChartSpec::lines(format!("actors/pop-detail/{name}"), title, vec![
                Series::new(id, title, hist.iter().map(|d| (d.day, value(d))).collect()).colored(color),
            ]).size(size)
        };
        let pop_size = line("size", "Size", charts::LINE, |d| d.size);
        let migration = line("migration", "Migration", charts::LINE_ALT, |d| d.migration);
        // Subsistence, craft and labor are shares of the pop's time.
        let time = ChartSpec::stack("actors/pop-detail/time", "Time", days.clone(), vec![
            Layer::new("sub", charts::TIME_SUBSISTENCE, Side::Up, hist.iter().map(|d| d.subsistence_pct)),
            Layer::new("craft", charts::CRAFT, Side::Up, hist.iter().map(|d| d.craft_pct)),
            Layer::new("labor", charts::LABOR, Side::Up, hist.iter().map(|d| d.labor_pct)),
        ]).y_range(0.0, 1.0).percent().size(size);
        // Each tier fills to 1 at most, so the three stack to 3.
        let sol = ChartSpec::stack("actors/pop-detail/sol", "SOL", days.clone(), vec![
            Layer::new("basic", charts::TIER_BASIC, Side::Up, hist.iter().map(|d| d.basic)),
            Layer::new("common", charts::TIER_COMMON, Side::Up, hist.iter().map(|d| d.common)),
            Layer::new("luxury", charts::TIER_LUXURY, Side::Up, hist.iter().map(|d| d.luxury)),
        ]).y_range(0.0, 3.0).total("SOL").size(size);
        let budget = ChartSpec::stack("actors/pop-detail/budget", "Budget", days, vec![
            Layer::new("income", charts::INCOME, Side::Up, hist.iter().map(|d| d.income)),
            Layer::new("subsistence", charts::SUBSISTENCE, Side::Up, hist.iter().map(|d| d.subsistence_income)),
            Layer::new("coin", charts::INCOME, Side::Up, hist.iter().map(|d| d.coin)),
            Layer::new("assets", charts::SAVINGS, Side::Up, hist.iter().map(|d| d.assets)),
            Layer::new("expenses", charts::EXPENSES, Side::Down, hist.iter().map(|d| d.expenses)),
        ]).size(size).symmetric();
        ui.horizontal(|ui| {
            self.chart(ui, pop_size);
            self.chart(ui, migration);
        });
        ui.horizontal(|ui| {
            self.chart(ui, time);
            self.chart(ui, sol);
            self.chart(ui, budget);
        });
        self.pop_ownership_panel(ui, id);
    }

    /// Shareholders of firm `id`: who holds its share good and how many.
    /// Shareholders of a firm, of every actor type, with a link to pop and firm popups.
    pub(super) fn shareholder_panel(&mut self, ui: &mut egui::Ui, firm_id: usize) {
        let (holders, outstanding, treasury) = common::share_holders(&self.state, firm_id);
        ui.separator();
        ui.label(format!("Shares: {outstanding:.0} outstanding, {treasury:.0} treasury"));
        if holders.is_empty() {
            ui.label("No shareholders.");
            return;
        }
        let mut open: Option<(usize, bool)> = None;
        for h in &holders {
            let pct = if outstanding > 0.0 { h.units / outstanding * 100.0 } else { 0.0 };
            let label = common::holder_label(&self.state, h.actor, h.treasury);
            ui.horizontal(|ui| {
                match h.actor {
                    Actor::Pop(pid) if ui.small_button(&label).clicked() => open = Some((pid, false)),
                    Actor::Firm(fid) if !h.treasury && ui.small_button(&label).clicked() => open = Some((fid, true)),
                    Actor::Pop(_) | Actor::Firm(_) => {}
                    _ => {
                        ui.label(&label);
                    }
                }
                ui.label(format!("{:.0} shares ({pct:.0}%)", h.units));
            });
        }
        if let Some((id, is_firm)) = open {
            if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == id && *f == is_firm)) {
                self.popups.push(Popup::Actor(id, is_firm));
            }
            self.selected_actor = Some((id, is_firm));
        }
    }

    /// Auction goods and shares this pop holds.
    pub(super) fn pop_table(&mut self, ui: &mut egui::Ui) {
        let mut rows: Vec<(usize, f64, f64, f64, f64, f64, f64, f64, f64)> = self.pop_history.iter().filter_map(|(id, h)| {
            h.back().map(|d| (*id, d.income, d.expenses, d.savings, d.size, d.growth, d.migration, d.subsistence_pct, d.subsistence_income))
        }).collect();
        if self.hide_dead {
            rows.retain(|(id, ..)| self.state.actors.pops.contains_key(id));
        }
        rows.retain(|(id, ..)| !self.hidden_pops.contains(id));
        let asc = self.actor_sort_asc;
        // Sort keys follow the header positions, which lead with Pop, Status, Craft, Labor.
        let names: HashMap<usize, (String, String)> = rows.iter()
            .map(|r| (r.0, job_names(&self.state, r.0)))
            .collect();
        let alive_of = |id: usize| self.state.actors.pops.contains_key(&id);
        rows.sort_by(|a, b| {
            let ord = match self.actor_sort {
                1 => alive_of(a.0).cmp(&alive_of(b.0)),
                2 => names[&a.0].0.cmp(&names[&b.0].0),
                3 => names[&a.0].1.cmp(&names[&b.0].1),
                4 => a.1.total_cmp(&b.1),
                5 => a.2.total_cmp(&b.2),
                6 => a.3.total_cmp(&b.3),
                7 => a.4.total_cmp(&b.4),
                8 => a.5.total_cmp(&b.5),
                9 => a.6.total_cmp(&b.6),
                10 => a.7.total_cmp(&b.7),
                11 => a.8.total_cmp(&b.8),
                _ => std::cmp::Ordering::Equal,
            }.then(a.0.cmp(&b.0));
            if asc { ord } else { ord.reverse() }
        });
        let mut click = None;
        egui::ScrollArea::vertical().id_salt("pop_table").auto_shrink([false, false]).max_height(ui.available_height().max(80.0)).show(ui, |ui| {
            egui::Grid::new("pop_grid").striped(true).min_col_width(90.0).show(ui, |ui| {
                for (i, h) in ["Pop", "Status", "Craft", "Labor", "Income", "Expenses", "Savings", "Size", "Growth", "Migr.", "Sub %", "Sub Inc", ""].iter().enumerate() {
                    if *h == "" {
                        ui.label("");
                        continue;
                    }
                    let arrow = if self.actor_sort == i { if self.actor_sort_asc { " ↑" } else { " ↓" } } else { "" };
                    if ui.button(format!("{}{}", h, arrow)).clicked() {
                        click = Some(i);
                    }
                }
                ui.end_row();
                let mut open_id = None;
                for (id, income, expenses, savings, size, growth, migration, sub_pct, sub_inc) in &rows {
                    let alive = self.state.actors.pops.contains_key(id);
                    let id_resp = ui.add(egui::Label::new(format!("{}", id)).sense(egui::Sense::click()));
                    if id_resp.clicked() {
                        self.selected_actor = Some((*id, false));
                    }
                    if id_resp.secondary_clicked() {
                        self.hidden_pops.insert(*id);
                    }
                    let owns = self.entities.get(&ActorKey::Pop(*id)).and_then(|e| e.owns);
                    let status = if !alive {
                        "dead".to_string()
                    } else if let Some(fid) = owns {
                        format!("alive (owner of {})", fid)
                    } else {
                        "alive".to_string()
                    };
                    ui.label(status);
                    let (craft, labor) = job_names(&self.state, *id);
                    ui.label(craft);
                    ui.label(labor);
                    ui.label(format!("{:.4}", income));
                    ui.label(format!("{:.4}", expenses));
                    ui.label(format!("{:.4}", savings));
                    ui.label(format!("{:.2}", size));
                    ui.label(format!("{:.3}", growth));
                    ui.label(format!("{:.2}", migration));
                    ui.label(format!("{:.0}%", sub_pct * 100.0));
                    ui.label(format!("{:.4}", sub_inc));
                    if ui.button("Details").clicked() {
                        open_id = Some(*id);
                    }
                    ui.end_row();
                }
                if let Some(id) = open_id {
                    if !self.popups.iter().any(|p| matches!(p, Popup::Actor(pid, false) if *pid == id)) {
                        self.popups.push(Popup::Actor(id, false));
                    }
                }
            });
        });
        if let Some(i) = click {
            if self.actor_sort == i { self.actor_sort_asc = !self.actor_sort_asc; }
            else { self.actor_sort = i; self.actor_sort_asc = true; }
        }
    }

    pub(super) fn firm_table(&mut self, ui: &mut egui::Ui) {
        let mut rows: Vec<(usize, f64, f64, f64, f64, f64)> = self.firm_history.iter().filter_map(|(id, h)| {
            h.back().map(|d| (*id, d.income, d.expenses, d.savings, d.reserve_rate, d.profits))
        }).collect();
        if self.hide_dead {
            rows.retain(|(id, ..)| self.state.actors.firms.get(id).is_some_and(|f| !f.dead));
        }
        rows.retain(|(id, ..)| !self.hidden_firms.contains(id));
        let asc = self.actor_sort_asc;
        // Sort keys follow the header positions, which lead with Firm, Status.
        let alive_of = |id: usize| self.state.actors.firms.get(&id).is_some_and(|f| !f.dead);
        rows.sort_by(|a, b| {
            let ord = match self.actor_sort {
                1 => alive_of(a.0).cmp(&alive_of(b.0)),
                2 => a.1.total_cmp(&b.1),
                3 => a.2.total_cmp(&b.2),
                4 => a.3.total_cmp(&b.3),
                5 => a.4.total_cmp(&b.4),
                6 => a.5.total_cmp(&b.5),
                _ => std::cmp::Ordering::Equal,
            }.then(a.0.cmp(&b.0));
            if asc { ord } else { ord.reverse() }
        });
        let mut click = None;
        egui::ScrollArea::vertical().id_salt("firm_table").auto_shrink([false, false]).max_height(ui.available_height().max(80.0)).show(ui, |ui| {
            egui::Grid::new("firm_grid").striped(true).min_col_width(100.0).show(ui, |ui| {
                for (i, h) in ["Firm", "Status", "Income", "Expenses", "Wealth", "Reserve", "Profits", "Structure", "Role", "Complexity", ""].iter().enumerate() {
                    if *h == "" {
                        ui.label("");
                        continue;
                    }
                    let arrow = if self.actor_sort == i { if self.actor_sort_asc { " ↑" } else { " ↓" } } else { "" };
                    if ui.button(format!("{}{}", h, arrow)).clicked() {
                        click = Some(i);
                    }
                }
                ui.end_row();
                let mut open_id = None;
                for (id, income, expenses, savings, reserve, profits) in &rows {
                    let alive = self.state.actors.firms.get(id).is_some_and(|f| !f.dead);
                    let id_resp = ui.add(egui::Label::new(format!("{}", id)).sense(egui::Sense::click()));
                    if id_resp.clicked() {
                        self.selected_actor = Some((*id, true));
                    }
                    if id_resp.secondary_clicked() {
                        self.hidden_firms.insert(*id);
                    }
                    ui.label(if alive { "alive" } else { "dead" });
                    ui.label(format!("{:.4}", income));
                    ui.label(format!("{:.4}", expenses));
                    ui.label(format!("{:.4}", savings));
                    ui.label(format!("{:.4}", reserve));
                    ui.label(format!("{:.4}", profits));
                    let firm = self.state.actors.firms.get(id);
                    ui.label(firm.map(|f| common::structure_name(f.structure)).unwrap_or("-"));
                    ui.label(firm.and_then(common::firm_badge).unwrap_or(""));
                    ui.label(firm.map(|f| format!("{:.2}", f.management.complexity)).unwrap_or_else(|| "-".to_string()));
                    if ui.button("Details").clicked() {
                        open_id = Some(*id);
                    }
                    ui.end_row();
                }
                if let Some(id) = open_id {
                    if !self.popups.iter().any(|p| matches!(p, Popup::Actor(pid, true) if *pid == id)) {
                        self.popups.push(Popup::Actor(id, true));
                    }
                }
            });
        });
        if let Some(i) = click {
            if self.actor_sort == i { self.actor_sort_asc = !self.actor_sort_asc; }
            else { self.actor_sort = i; self.actor_sort_asc = true; }
        }
    }

    /// # Actor Detail Section
    ///
    /// The detail charts of the selected pop or firm.
    pub(super) fn actor_detail_section(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 160.0 * self.chart_scale);
        if let Some((id, firm)) = self.selected_actor {
            ui.horizontal(|ui| {
                let label = if firm { format!("Firm {id}") } else { format!("Pop {id}") };
                ui.label(label);
                if firm {
                    if let Some(f) = self.state.actors.firms.get(&id) {
                        if let Some(step) = f.plan.active() {
                            ui.label(format!("{:?}  day {}/{}", step, f.plan.elapsed, simpler_economy::game::personality::plan_days(&f.personality)));
                        }
                    }
                } else if let Some(pop) = self.state.actors.pops.get(&id) {
                    ui.label(format!("{:?}  day {}/{}", pop.goal, pop.goal_elapsed, pop.goal_span));
                }
                if ui.button("Details").on_hover_text("Open the full detail window for this actor.").clicked() {
                    if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == id && *f == firm)) {
                        self.popups.push(Popup::Actor(id, firm));
                    }
                }
            });
        }
        match self.selected_actor {
            Some((id, true)) if self.firm_history.contains_key(&id) => self.firm_detail_charts(ui, id, size),
            Some((id, false)) if self.pop_history.contains_key(&id) => self.pop_detail_charts(ui, id, size),
            _ => {
                ui.label("Click a pop or firm id in a table to see its detail.");
            }
        }
    }

    /// # Pop Charts Section
    ///
    /// The charts that compare every shown pop.
    pub(super) fn pop_charts_section(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 150.0 * self.chart_scale);
        ui.horizontal(|ui| {
            self.pop_chart(ui, "income", "Income", size, |d| d.income);
            self.pop_chart(ui, "expenses", "Expenses", size, |d| d.expenses);
            self.pop_chart(ui, "coin", "Coin savings", size, |d| d.coin);
            self.pop_chart(ui, "assets", "Asset savings", size, |d| d.assets);
        });
        ui.horizontal(|ui| {
            self.pop_chart(ui, "sol", "SOL", size, |d| d.sol);
            self.pop_chart(ui, "size", "Size", size, |d| d.size);
            self.pop_chart(ui, "growth", "Growth", size, |d| d.growth);
        });
    }

    /// # Firm Charts Section
    ///
    /// The charts that compare every shown firm.
    pub(super) fn firm_charts_section(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(300.0 * self.chart_scale, 150.0 * self.chart_scale);
        ui.horizontal(|ui| {
            self.firm_chart(ui, "income", "Income", size, |d| d.income);
            self.firm_chart(ui, "expenses", "Expenses", size, |d| d.expenses);
            self.firm_chart(ui, "pnl", "P&L", size, |d| d.profits);
        });
        ui.horizontal(|ui| {
            self.firm_chart(ui, "coin", "Coin", size, |d| d.coin);
            self.firm_chart(ui, "assets", "Assets", size, |d| d.assets);
            self.firm_chart(ui, "reserve", "Reserve", size, |d| d.reserve_rate);
        });
    }


    /// # Life Table
    ///
    /// Founding and death days for pops or firms, matching the current tab.
    pub(super) fn life_table(&mut self, ui: &mut egui::Ui) {
        let want = if self.actor_tab == 0 { "pop" } else { "firm" };
        let mut ids: Vec<usize> = self.life_events.iter()
            .filter(|e| e.actor == want)
            .map(|e| e.id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        egui::ScrollArea::vertical()
            .id_salt("actor_events")
            .auto_shrink([false, false])
            .max_height(ui.available_height().max(80.0))
            .show(ui, |ui| {
                egui::Grid::new("life_grid").striped(true).min_col_width(100.0).show(ui, |ui| {
                    ui.strong("ID");
                    ui.strong("Founded");
                    ui.strong("Died");
                    ui.end_row();
                    for id in ids {
                        let founded = self.life_events.iter()
                            .find(|e| e.actor == want && e.id == id && e.kind == "founded")
                            .map(|e| e.day);
                        let died = self.life_events.iter()
                            .find(|e| e.actor == want && e.id == id && e.kind == "died")
                            .map(|e| e.day);
                        ui.label(format!("{}", id));
                        ui.label(founded.map(|d| d.to_string()).unwrap_or_else(|| "—".into()));
                        ui.label(died.map(|d| d.to_string()).unwrap_or_else(|| "—".into()));
                        ui.end_row();
                    }
                });
            });
    }
}
