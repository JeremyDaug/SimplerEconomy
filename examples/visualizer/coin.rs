//! Goods window: the coin held section and its actor coin panel.

use super::*;

impl Visualizer {
    /// # Coin Section
    ///
    /// Charts the principal currency's total, who holds it, and what the
    /// ledger minted and removed each day.
    ///
    /// The goods table's supply for a currency is only what pops offer for
    /// sale, so it moves when coin changes hands. These charts count the coin
    /// itself.
    pub(super) fn coin_section(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let name = self.state.market.principal()
            .map(|c| good_name(&self.state, c))
            .unwrap_or_else(|| "coin".to_string());
        ui.add(egui::Label::new(format!(
            "{} held. The goods table's supply for it is only what pops offer for sale, not what is held.",
            name
        )).wrap());
        let days: Vec<u64> = self.coin_history.iter().map(|d| d.day).collect();
        let coin = &self.coin_history;
        let held = ChartSpec::stack("goods/coin/held", "Held by actors", days, vec![
            Layer::new("pop", charts::POP, Side::Up, coin.iter().map(|d| d.pops)),
            Layer::new("firm", charts::FIRM, Side::Up, coin.iter().map(|d| d.firms)),
            Layer::new("institution", charts::INSTITUTION, Side::Up, coin.iter().map(|d| d.institutions)),
            Layer::new("nation", charts::NATION, Side::Up, coin.iter().map(|d| d.nations)),
        ]).total("total").size(size);
        let line = |key: &str, title: &str, color, value: fn(&CoinDay) -> f64| {
            ChartSpec::lines(key, title, vec![
                Series::new(0, title, coin.iter().map(|d| (d.day, value(d))).collect()).colored(color),
            ]).size(size)
        };
        let total = line("goods/coin/total", "Total held", charts::SAVINGS, |d| d.pops + d.firms);
        let minted = line("goods/coin/minted", "Minted by production (ledger)", charts::INCOME, |d| d.minted);
        let removed = line("goods/coin/removed", "Removed: destroyed, decayed, pruned (ledger)", charts::EXPENSES, |d| d.removed);
        // The charts and the pooling panel sit side by side. Until the user
        // drags the bar between them, the panel uses the leftover width of
        // the row, so its notes wrap and the table stays on screen. A stored
        // width is used only after a drag.
        let stored_panel = self.section_size.get("goods/coin/panel")
            .map(|v| v.x)
            .filter(|&w| w > 0.0)
            .map(|w| w.clamp(240.0, 1600.0));
        let mut panel_changed = false;
        let mut panel_next = stored_panel.unwrap_or(0.0);
        let mut clear_panel = false;
        ui.horizontal_top(|ui| {
            let charts = ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    self.chart(ui, held);
                    self.chart(ui, total);
                });
                ui.horizontal(|ui| {
                    self.chart(ui, minted);
                    self.chart(ui, removed);
                });
            });
            let split_h = charts.response.rect.height().max(80.0);
            let (handle, resp) = ui.allocate_exact_size(egui::vec2(SECTION_HANDLE, split_h), egui::Sense::click_and_drag());
            let hover = resp.hovered() || resp.dragged();
            if hover {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            let color = if hover {
                ui.visuals().widgets.active.bg_fill
            } else {
                ui.visuals().widgets.noninteractive.bg_stroke.color
            };
            let mid = handle.center();
            ui.painter().vline(mid.x, mid.y - 18.0..=mid.y + 18.0, egui::Stroke::new(2.0, color));
            let leftover = ui.available_width().max(SECTION_MIN_W);
            let panel_w = stored_panel.unwrap_or(leftover);
            ui.allocate_ui_with_layout(
                egui::vec2(panel_w, split_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_max_width(panel_w);
                    ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                    egui::ScrollArea::vertical()
                        .id_salt("coin_panel_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_max_width(panel_w);
                            self.coin_panel(ui);
                        });
                },
            );
            if resp.double_clicked() {
                clear_panel = true;
            } else if resp.dragged() {
                panel_next = (panel_w - resp.drag_delta().x).clamp(240.0, 1600.0);
                panel_changed = true;
            }
            resp.on_hover_text("Drag to change the width of the coin panel. Double-click to restore its natural width.");
        });
        if clear_panel {
            self.section_size.remove("goods/coin/panel");
        } else if panel_changed {
            self.section_size.insert("goods/coin/panel".to_string(), egui::vec2(panel_next, 0.0));
        }
    }

    /// # Coin Panel
    ///
    /// The ten actors holding the most coin, and why it is not leaving them.
    ///
    /// Above the table is what the ten hold together, raw and as a share of
    /// all coin (pops plus firms, the total the charts count), and what they
    /// took in and spent today. Each row has the actor, its coin and share,
    /// today's coin from sales, which is craft and labor combined, today's
    /// owner pay (pops) or other flow (firms), coin spent, how much is held
    /// back and how much is loose, and why it stopped buying or spending.
    /// A click on the actor selects it.
    pub(super) fn coin_panel(&mut self, ui: &mut egui::Ui) {
        let Some(currency) = self.state.market.principal() else {
            ui.label("No principal currency.");
            return;
        };
        let mut rows: Vec<(bool, usize, f64)> = Vec::new();
        for (&id, pop) in &self.state.actors.pops {
            rows.push((false, id, pop.holding(currency)));
        }
        for (&id, firm) in &self.state.actors.firms {
            rows.push((true, id, firm.holding(currency)));
        }
        let pops_total: f64 = rows.iter().filter(|r| !r.0).map(|r| r.2).sum();
        let firms_total: f64 = rows.iter().filter(|r| r.0).map(|r| r.2).sum();
        let inst_total: f64 = self.state.actors.institutions.values().map(|i| i.holding(currency)).sum();
        let nation_total: f64 = self.state.actors.nations.values().map(|n| n.holding(currency)).sum();
        let all: f64 = pops_total + firms_total + inst_total + nation_total;
        rows.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
        rows.truncate(10);
        let top: f64 = rows.iter().map(|r| r.2).sum();
        let pct = |v: f64| if all > 0.0 { v / all * 100.0 } else { 0.0 };
        // Notes wrap to the panel's width so they cannot widen it and push
        // the table sideways. The table, if still wider, scrolls on its own.
        let wrap = |ui: &mut egui::Ui, text: egui::WidgetText| {
            ui.add(egui::Label::new(text).wrap());
        };
        wrap(ui, egui::RichText::new("Who holds the coin").strong().into());
        wrap(ui, format!(
            "The top {} pops/firms hold {:.0} coin between them, {:.1}% of all {:.0} (pops {:.0}, firms {:.0}, institutions {:.0}, nations {:.0}).",
            rows.len(), top, pct(top), all, pops_total, firms_total, inst_total, nation_total
        ).into());
        let flows: Vec<CoinFlow> = rows.iter().map(|r| self.coin_flow.get(&(r.0, r.1)).copied().unwrap_or_default()).collect();
        let sales: f64 = flows.iter().map(|f| f.sales_in).sum();
        let spent: f64 = flows.iter().map(|f| f.spent).sum();
        let owner: f64 = rows.iter().filter(|r| !r.0)
            .filter_map(|r| self.state.actors.pops.get(&r.1)).map(|p| p.records.owner_pay).sum();
        wrap(ui, format!(
            "Last turn they took in {:.1} from sales (craft and labor), {:.1} as owner pay (pops), and spent {:.1}.",
            sales, owner, spent
        ).into());
        let mut kinds: Vec<(&'static str, usize)> = Vec::new();
        for (firm, id, _) in &rows {
            let kind = self.coin_stop_kind(*firm, *id);
            match kinds.iter_mut().find(|k| k.0 == kind) {
                Some(k) => k.1 += 1,
                None => kinds.push((kind, 1)),
            }
        }
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        wrap(ui, format!(
            "Stopped by: {}.",
            kinds.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")
        ).into());
        let mut short_of: Vec<(String, usize)> = Vec::new();
        for (firm, id, _) in &rows {
            let Some(pop) = (!*firm).then(|| self.state.actors.pops.get(id)).flatten() else { continue };
            let ShopStop::Short { tier } = pop.shop_stop else { continue };
            let mut seen: HashSet<String> = HashSet::new();
            for (goods, _, offered) in self.unfilled_desires(pop, tier) {
                let Some(first) = goods.first() else { continue };
                let name = format!("{}{}", good_name(&self.state, *first), if offered <= 0.0 { " (none offered)" } else { "" });
                if seen.insert(name.clone()) {
                    match short_of.iter_mut().find(|k| k.0 == name) {
                        Some(k) => k.1 += 1,
                        None => short_of.push((name, 1)),
                    }
                }
            }
        }
        short_of.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        if !short_of.is_empty() {
            wrap(ui, format!(
                "Unfilled desires of the short ones (pops): {}.",
                short_of.iter().take(8).map(|(k, n)| format!("{k} ×{n}")).collect::<Vec<_>>().join(", ")
            ).into());
        }
        ui.add_space(4.0);
        let mut select = None;
        // Horizontal scroll stays on the table alone, so a wide row cannot
        // drag the notes or the rest of the box sideways.
        egui::ScrollArea::horizontal()
            .id_salt("coin_pool_table")
            .auto_shrink([false, true])
            .show(ui, |ui| {
        egui::Grid::new("coin_pool_grid").striped(true).min_col_width(32.0).spacing([6.0, 2.0]).show(ui, |ui| {
            for (head, tip) in [
                ("actor", "Click to select. Pops and firms together."),
                ("role", "Pop: owner of a firm, craft and labor job. Firm: its owner pop and strategy."),
                ("coin", "Coin held, loose and saved, as the charts count it."),
                ("%", "Share of all coin."),
                ("sales", "Coin received last turn for goods and labor sold. This is craft and labor combined."),
                ("pay", "Pop: owner wage and dividends received. Firm: change in coin that trades do not explain (owner pay out is negative; minted coin and capital are positive)."),
                ("spent", "Coin paid to sellers last turn."),
                ("held", "Pop: coin parked as savings. Firm: the dividend buffer plus unreleased founding capital."),
                ("loose", "Coin not held back."),
                ("stopped", "Pop: where the last shop walk stopped. Firm: why the coin was not spent. Hover for more."),
            ] {
                ui.label(head).on_hover_text(tip);
            }
            ui.end_row();
            for (i, (firm, id, coin)) in rows.iter().enumerate() {
                let (firm, id, coin) = (*firm, *id, *coin);
                let name = if firm { format!("firm {id}") } else { format!("pop {id}") };
                if ui.small_button(name).clicked() {
                    select = Some((id, firm));
                }
                let (role, held_back, pay, stop, detail) = self.coin_row_facts(firm, id, currency, coin, &flows[i]);
                ui.allocate_ui(egui::vec2(120.0, ui.spacing().interact_size.y), |ui| {
                    ui.add(egui::Label::new(&role).truncate()).on_hover_text(&role);
                });
                ui.label(format!("{coin:.0}"));
                ui.label(format!("{:.1}%", pct(coin)));
                ui.label(format!("{:.1}", flows[i].sales_in));
                ui.label(format!("{pay:.1}"));
                ui.label(format!("{:.1}", flows[i].spent));
                ui.label(format!("{held_back:.0}"));
                ui.label(format!("{:.0}", (coin - held_back).max(0.0)));
                ui.allocate_ui(egui::vec2(90.0, ui.spacing().interact_size.y), |ui| {
                    ui.add(egui::Label::new(&stop).truncate()).on_hover_text(&detail);
                });
                ui.end_row();
            }
        });
            });
        if let Some((id, firm)) = select {
            if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == id && *f == firm)) {
                self.popups.push(Popup::Actor(id, firm));
            }
            self.selected_actor = Some((id, firm));
        }
    }

    /// # Unfilled Desires
    ///
    /// The desires of `tier` that `pop` did not fill last turn.
    ///
    /// Each is the goods that can fill it, the share filled, and the units of
    /// those goods offered on the market last turn. An offer of 0 means no one
    /// was selling it.
    pub(super) fn unfilled_desires(&self, pop: &Pop, tier: u8) -> Vec<(Vec<usize>, f64, f64)> {
        let Some(desires) = pop.desires.get(tier as usize) else { return Vec::new() };
        desires.iter().filter_map(|desire| {
            let filled: f64 = desire.last_fill.iter().map(|(good, units)| {
                let eff = desire.target.iter().find(|t| t.good == *good).map(|t| t.efficiency).unwrap_or(1.0);
                units * eff
            }).sum();
            if desire.amount <= 0.0 || filled + 1e-9 >= desire.amount {
                return None;
            }
            let goods: Vec<usize> = desire.target.iter().map(|t| t.good).collect();
            let offered: f64 = goods.iter()
                .filter_map(|g| self.state.market.goods.get(g)).map(|row| row.offered).sum();
            Some((goods, filled / desire.amount, offered))
        }).collect()
    }

    /// # Coin Stop Kind
    ///
    /// One word for why the actor is not spending its coin, to count rows by.
    pub(super) fn coin_stop_kind(&self, firm: bool, id: usize) -> &'static str {
        if firm {
            let Some(f) = self.state.actors.firms.get(&id) else { return "gone" };
            return if f.dead {
                "dead"
            } else if f.purse_cut > 1e-9 {
                "purse-capped"
            } else {
                match f.strategy.mode {
                    StrategyMode::Hold => "hold",
                    StrategyMode::Grow => "grow",
                    StrategyMode::Shrink => "shrink",
                }
            };
        }
        match self.state.actors.pops.get(&id).map(|p| p.shop_stop) {
            Some(ShopStop::Idle) => "idle",
            Some(ShopStop::Finished) => "finished",
            Some(ShopStop::Purse { .. }) => "purse",
            Some(ShopStop::Transport { .. }) => "transport",
            Some(ShopStop::Short { .. }) => "short",
            Some(ShopStop::Savings { .. }) => "savings",
            None => "gone",
        }
    }

    /// # Coin Row Facts
    ///
    /// The role, the coin held back, the owner pay or other flow, the short
    /// stop text and the long stop text for one row of [`Self::coin_panel`].
    ///
    /// A pop holds back its saved coin. A firm holds back the dividend buffer
    /// (`dividend_buffer_days` of its running cost) and the founding capital
    /// not yet released, each capped by the coin it has.
    pub(super) fn coin_row_facts(&self, firm: bool, id: usize, currency: usize, coin: f64, flow: &CoinFlow) -> (String, f64, f64, String, String) {
        let state = &self.state;
        if !firm {
            let Some(pop) = state.actors.pops.get(&id) else {
                return ("gone".into(), 0.0, 0.0, "gone".into(), String::new());
            };
            let (craft, labor) = job_names(state, id);
            let owns = self.entities.get(&ActorKey::Pop(id)).and_then(|e| e.owns);
            let role = match owns {
                Some(fid) => format!("owner of firm {fid}; {craft}/{labor}"),
                None => format!("{craft}/{labor}"),
            };
            let saved = pop.savings().get(&currency).copied().unwrap_or(0.0).min(coin);
            let target = pop.records.save_target;
            let day_cost = pop.day_savings(&state.market);
            let name = |g: usize| good_name(state, g);
            let mut stop = pop.shop_stop.label(name);
            let mut unfilled_text = String::new();
            if let ShopStop::Short { tier } = pop.shop_stop {
                let unfilled = self.unfilled_desires(pop, tier);
                if let Some((goods, _, offered)) = unfilled.first() {
                    let names: Vec<String> = goods.iter().take(2).map(|g| good_name(state, *g)).collect();
                    stop = format!("{stop}: {}{}", names.join("/"), if *offered <= 0.0 { " (none offered)" } else { "" });
                }
                for (goods, frac, offered) in unfilled.iter().take(6) {
                    let names: Vec<String> = goods.iter().take(3).map(|g| good_name(state, *g)).collect();
                    unfilled_text.push_str(&format!("\n  {} filled {:.0}%, {:.1} offered on the market", names.join("/"), frac * 100.0, offered));
                }
                if !unfilled_text.is_empty() {
                    unfilled_text = format!("\nDesires not filled:{unfilled_text}");
                }
            }
            let why = match pop.shop_stop {
                ShopStop::Idle => "Did not shop.".to_string(),
                ShopStop::Finished => "Bought every tier it wants, including the top luxury level, and reached its top savings target. The rest of its coin has nothing left to buy.".to_string(),
                ShopStop::Purse { good } => format!("Its loose coin could not pay for the next unit of {}. It is out of budget; the saved coin is not spent.", name(good)),
                ShopStop::Transport { good } => format!("Its transport cover could not move the next unit of {}.", name(good)),
                ShopStop::Short { tier } => format!("Stopped on the {} desire tier with coin left. The goods it wants are not on offer in enough supply: a shortage, not a budget limit.", match tier { 0 => "basic", 1 => "common", _ => "luxury" }),
                ShopStop::Savings { days } => format!("Buying done up to the savings phase, which wants {days} days of basic desires saved. It is still short of that target and holds its coin."),
            };
            let detail = format!(
                "{why}{unfilled_text}\nSavings target {target:.0} coin (one day of basic desires costs {day_cost:.1}). Saved {saved:.0}, loose {:.0}.",
                (coin - saved).max(0.0)
            );
            return (role, saved, pop.records.owner_pay, stop, detail);
        }
        let Some(f) = state.actors.firms.get(&id) else {
            return ("gone".into(), 0.0, 0.0, "gone".into(), String::new());
        };
        let config = &state.factuals.config.firm;
        let owner = self.owner_pop_of(id).map(|p| format!("pop {p}")).unwrap_or_else(|| "no owner".into());
        let mode = match f.strategy.mode {
            StrategyMode::Hold => "hold",
            StrategyMode::Grow => "grow",
            StrategyMode::Shrink => "shrink",
        };
        let role = format!("owner {owner}; {mode}");
        let buffer = config.dividend_buffer_days * f.buffer_cost;
        let start = if config.found_hold_days > 0 {
            f.starting_capital.unwrap_or(0.0) * f.held_days.min(config.found_hold_days) as f64 / config.found_hold_days as f64
        } else {
            0.0
        };
        let held_back = (buffer + start).min(coin);
        let mut parts: Vec<String> = Vec::new();
        if f.dead {
            parts.push("dead".into());
        }
        if f.purse_cut > 1e-9 {
            parts.push(format!("plan cut {:.1} runs by purse", f.purse_cut));
        }
        parts.push(format!("mode {mode}"));
        if held_back > 0.0 {
            parts.push(format!("buffer {held_back:.0} held"));
        }
        let excess = (coin - held_back).max(0.0);
        let stop = parts.join(", ");
        let span = simpler_economy::game::personality::plan_days(&f.personality);
        let plan = if let Some(step) = f.plan.active() {
            format!("Step: {:?}\nFund {:.0}  aim {:.1}  day {}/{}\n", step, f.plan.fund, f.plan.aim, f.plan.elapsed, span)
        } else {
            "Plan: none\n".to_string()
        };
        let base = simpler_economy::game::personality::firm_step_weights(&f.personality);
        let w = simpler_economy::game::personality::leaned_weights(base, true, f.starve_days > 0, f.plan.last_kind);
        let names = ["save", "add", "drop", "gather", "price", "sales", "cut-cost", "buyback", "reissue", "acquire", "research"];
        let weights: String = names.iter().zip(w.iter()).map(|(n, v)| format!("{n} {v:.1}")).collect::<Vec<_>>().join(", ");
        let detail = format!(
            "{}Strategy mode {mode}; intent {:?}.\n{plan}Aggression {:.2}  novelty {:.2}  centralization {:.2}  intervention {:.2}  cooperation {:.2}\nNext: {weights}\nPlan capped by purse: {:.2} runs cut last planning.\nDividend buffer {:.0} ({} days of running cost {:.1}) plus unreleased founding capital {:.0}. Coin above that, {excess:.0}, pays out up to {:.1}x the recent margin a day, or a share of it from {:.0}% that grows with the purse and its {} days over, as a dividend.\nOther flow last turn is the change in coin that trades do not explain: owner pay out is negative, minted coin and capital positive.",
            if f.dead { "Dead: it could not fund one run of its first line, so it neither shops nor pays. Its coin sits.\n" } else { "" },
            f.strategy.intent, f.personality.aggression, f.personality.novelty, f.personality.centralization, f.personality.intervention, f.personality.cooperation, f.purse_cut, buffer, config.dividend_buffer_days, f.buffer_cost, start, config.excess_profit_multiple, config.excess_share_base * 100.0, f.days_over
        );
        (role, held_back, flow.other_net, stop, detail)
    }
}
