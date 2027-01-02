//! Popup content: actor summaries, inventories, details, shareholders, structure, landmarks.

use super::*;

pub(crate) fn show_pop_summary(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(pop) = state.actors.pops.get(&id) else {
        ui.label("This pop is no longer in the market.");
        return;
    };
    ui.label(format!("Households: {:.2}", pop.demographics.household.count));
    ui.label(format!("SOL: {:.2}", pop.recorded_living().unwrap_or(0.0)));
    ui.label(format!("Savings value: {:.2}", savings_value(state, pop)));
    ui.label(format!("Subsistence rate: {:.2}", pop.subsistence_rate));
    let (craft, labor) = job_names(state, id);
    ui.label(format!("Craft: {}", craft));
    ui.label(format!("Labor: {}", labor));
    // Note firm ownership so empty-job owner pops are visible as such.
    let owns: Vec<usize> = state.actors.firms.keys().copied().filter(|&fid| {
        state.market.ownership_of(OwnershipSubject::Firm(fid), Actor::Pop(id)) > 0.0
    }).collect();
    if !owns.is_empty() {
        ui.label(format!("Owner of firm(s): {}", owns.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(", ")));
    }
}

pub(crate) fn show_firm_summary(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(firm) = state.actors.firms.get(&id) else {
        ui.label("This firm is no longer in the market.");
        return;
    };
    ui.label(format!("Name: {}", firm.name));
    ui.label(format!("Wealth: {:.2}", firm_wealth(state, firm)));
    ui.label(format!("Today sold: {:.2}", firm.budget.sold_value));
    ui.label(format!("Today input: {:.2}", firm.budget.input_cost));
    ui.label(format!("Wage paid: {:.2}", firm.budget.wage));
    ui.label(format!("Dividend: {:.2}", firm.budget.dividend));
    ui.label(format!("Dead: {}", firm.dead));
    // Production lines are listed with the firm's lines, not here.
    let other_modules: Vec<_> = firm
        .econ_modules
        .iter()
        .filter(|module| !matches!(module, simpler_economy::game::econ_module::EconomicModule::Production(_)))
        .collect();
    if !other_modules.is_empty() {
        ui.label("Economic modules:");
        for module in other_modules {
            ui.label(format!("  {}: {}", module.label(), module.summary()));
        }
    }
    ui.separator();
    show_share_holders(ui, state, id);
}

/// Shareholders of a firm of every actor type (pops, firms, nations,
/// institutions, and the firm's own treasury), with units and stake.
pub(crate) fn show_share_holders(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let (holders, outstanding, treasury) = common::share_holders(state, id);
    ui.label(format!("Shares outstanding: {outstanding:.0} (treasury {treasury:.0})"));
    if holders.is_empty() {
        ui.label("No shareholders.");
        return;
    }
    ui.label("Shareholders:");
    for h in &holders {
        let pct = if outstanding > 0.0 { h.units / outstanding * 100.0 } else { 0.0 };
        ui.label(format!(
            "  {}: {:.0} ({pct:.0}%)",
            common::holder_label(state, h.actor, h.treasury),
            h.units
        ));
    }
}

/// Structure, ownership links, management, modules, relations, and personality
/// of one firm, shown in its popup.
pub(crate) fn show_firm_structure(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(firm) = state.actors.firms.get(&id) else { return };
    ui.separator();
    let badge = common::firm_badge(firm).map(|b| format!(" [{b}]")).unwrap_or_default();
    ui.label(format!("Structure: {}{badge}", common::structure_name(firm.structure)));
    ui.label(common::personality_line(&firm.personality));
    let graph = common::ownership_graph(state);
    ui.label(format!(
        "Controlling parent: {}",
        graph.controlling_parent_of(id).map(|p| common::firm_name(state, p)).unwrap_or_else(|| "none".to_string())
    ));
    let parents = graph.parents_of(id);
    if !parents.is_empty() {
        ui.label(format!(
            "Firm parents: {}",
            parents.iter().map(|(p, s, c)| format!("{} ({:.0}%, control {:.0}%)", common::firm_name(state, *p), s * 100.0, c * 100.0)).collect::<Vec<_>>().join(", ")
        ));
    }
    let children = graph.children_of(id);
    if !children.is_empty() {
        ui.label(format!(
            "Children: {}",
            children.iter().map(|(c, s, e)| format!("{} ({:.0}%, control {:.0}%)", common::firm_name(state, *c), s * 100.0, e * 100.0)).collect::<Vec<_>>().join(", ")
        ));
    }
    let cx = simpler_economy::game::econ_module::complexity(firm, &state.factuals, None);
    let mg = &firm.management;
    ui.label(format!(
        "Complexity {:.2} (base {:.2}, coordination x{:.2}, modules {}) | Oversight {:.2}",
        cx.total, cx.base_scale, cx.coord_mult, cx.modules, mg.oversight_complexity
    ));
    ui.label(format!(
        "Management: need {:.2}, paid today {:.2}, filled {:.0}%, short {}d, overhead spent {:.2}",
        mg.work_need, mg.paid_today, mg.fulfillment * 100.0, mg.short_days, mg.spent_total
    ));
    if firm.is_group_firm() {
        let members = simpler_economy::game::mutual::group_member_firms(id, &state.factuals, &state.market, &state.actors.firms);
        ui.label(format!(
            "Members ({}): {}",
            members.len(),
            if members.is_empty() { "(none)".to_string() } else { members.iter().map(|&m| common::firm_name(state, m)).collect::<Vec<_>>().join(", ") }
        ));
    }
    let partners: Vec<String> = state.market.active_partnerships.iter()
        .filter_map(|&(a, b)| if a == id { Some(b) } else if b == id { Some(a) } else { None })
        .map(|p| common::firm_name(state, p))
        .collect();
    if !partners.is_empty() {
        ui.label(format!("Partners: {}", partners.join(", ")));
    }
    let rel = &state.market.relations;
    let me = Actor::Firm(id);
    ui.label(format!(
        "Reputation: local {:.3} (effective {:.3}), foreign {:.3} (effective {:.3}) | Market trust {:+.3}",
        rel.local_reputation(me), rel.effective_local_reputation(me), rel.foreign_reputation(me), rel.effective_foreign_reputation(me), rel.market_trust
    ));
    if let Some(tilt) = state.market.special_offer_tilt.get(&id) {
        ui.label(format!("Special-offer tilt: {tilt:+.3}"));
    }
    let mut ties: Vec<(Actor, f64, f64)> = rel.relations.keys()
        .filter_map(|&(a, b)| {
            if a == me && !matches!(b, Actor::Pop(_)) { Some((b, rel.relation(a, b), rel.relation(b, a))) }
            else if b == me && !matches!(a, Actor::Pop(_)) && !rel.relations.contains_key(&(me, a)) { Some((a, rel.relation(me, a), rel.relation(a, me))) }
            else { None }
        })
        .collect();
    ties.sort_by(|x, y| y.1.max(y.2).total_cmp(&x.1.max(x.2)));
    if !ties.is_empty() {
        ui.label("Relations (this firm -> other / other -> this firm):");
        for (other, out, back) in ties.iter().take(8) {
            ui.label(format!("  {}: {out:+.2} / {back:+.2}", common::holder_label(state, *other, false)));
        }
    }
    if let Some(b) = firm.bank() {
        ui.separator();
        ui.label(egui::RichText::new("Savings Bank").strong());
        ui.label(format!(
            "Deposits {:.1} ({} depositors) | Loans {:.1} ({} loans) | Reserve ratio {:.1}%",
            b.total_deposits(), b.deposits.len(), b.total_loans(), b.loans.len(), b.reserve_ratio * 100.0
        ));
        ui.label(format!(
            "Rates: deposit {:.3}%/d, loan {:.3}%/d, bond {:.3}%/d | Defaults: loans {:.2}, bonds {:.2}",
            b.deposit_rate * 100.0, b.loan_rate * 100.0, b.bond_rate() * 100.0, b.stats.loan_defaults, b.stats.bond_defaults
        ));
        for loan in b.loans.iter().take(12) {
            ui.label(format!(
                "  {} {:?} principal {:.2} @ {:.3}%/d, age {}/{}d, arrears {}d",
                common::holder_label(state, loan.borrower, false), loan.kind, loan.principal, loan.rate * 100.0, loan.age, loan.term_days, loan.arrears
            ));
        }
    }
}

/// Summary of a canvas landmark: a nation, an institution, or the foreign market.
pub(crate) fn show_landmark_summary(ui: &mut egui::Ui, state: &PlayState, key: ActorKey) {
    let rel = &state.market.relations;
    match key {
        ActorKey::Nation(id) => {
            let Some(n) = state.actors.nations.get(&id) else {
                ui.label("This nation is gone.");
                return;
            };
            ui.label(format!("{} (id {id})", n.name));
            ui.label(format!("Legitimacy {:.2} | Authority {:.2}", n.legitimacy, n.authority));
            ui.label(format!(
                "Debt {:.1} [bonds {:.1} | foreign {:.1} @ {:.3}%/d | printed {:.1}]",
                n.total_debt(), n.bonds_principal(), n.foreign_debt, n.foreign_rate * 100.0, n.debt
            ));
            ui.label(format!("Foreign risk multiplier {:.3}", n.foreign_risk_multiplier()));
            ui.label(common::personality_line(&n.personality));
            ui.label(format!("Modules / laws: {}", n.modules.len()));
            let a = Actor::Nation(id);
            ui.label(format!("Reputation: local {:.3}, foreign {:.3}", rel.local_reputation(a), rel.foreign_reputation(a)));
        }
        ActorKey::Institution(id) => {
            ui.label(institution_name(state, id));
            if let Some(data) = state.factuals.institutions.get(&id) {
                ui.label(format!("Kind: {}", institution_kind_name(data.kind)));
                ui.label(format!("Tithe {:.1}%", data.tithe_rate * 100.0));
            }
            if let Some(inst) = state.actors.institutions.get(&id) {
                ui.label(format!(
                    "Last day: income {:.1}, believers {:.0} households",
                    inst.last_day.tithe + inst.last_day.charity_income, inst.last_day.believer_households
                ));
            }
            let a = Actor::Institution(id);
            ui.label(format!("Reputation: local {:.3}, foreign {:.3}", rel.local_reputation(a), rel.foreign_reputation(a)));
        }
        _ => {
            match &state.market.external {
                Some(ext) => {
                    ui.label(format!("External market: {} goods, {} days traded", ext.goods.len(), ext.days));
                    ui.label(format!(
                        "Today: imports {:.1} units ({:.1} coin), exports {:.1} units ({:.1} coin)",
                        ext.today.import_units, ext.today.import_value, ext.today.export_units, ext.today.export_value
                    ));
                    ui.label(format!("Trade imbalance {:.2}", ext.trade_imbalance));
                }
                None => {
                    ui.label("The external market is not open yet.");
                }
            }
            let border = state.actors.firms.values().filter(|f| !f.dead && f.is_border_merchant()).count();
            ui.label(format!("Border merchants: {border}"));
            ui.label(format!("Market trust {:+.3}", rel.market_trust));
        }
    }
}

impl Visualizer {
    pub(crate) fn show_inventory_ui(&mut self, ui: &mut egui::Ui, id: usize, is_firm: bool, adds: &mut Vec<(usize, bool, usize, f64, bool)>) {
        let coin_id = self.state.market.principal();
        // Coin box at top.
        if let Some(coin) = coin_id {
            let current = if is_firm {
                self.state.actors.firms.get(&id).and_then(|f| f.property.get(&coin).map(|r| r.quantity)).unwrap_or(0.0)
            } else {
                self.state.actors.pops.get(&id).and_then(|p| p.property.get(&coin).map(|r| r.quantity)).unwrap_or(0.0)
            };
            ui.horizontal(|ui| {
                ui.label(format!("Coin: {:.2}", current));
                let mut add = 0.0;
                ui.add(egui::DragValue::new(&mut add).speed(1.0).range(0.0..=10000.0));
                if ui.button("Add coin").clicked() && add > 0.0 {
                    adds.push((id, is_firm, coin, add, true));
                }
            });
            ui.separator();
        }
        // Filter and sort.
        ui.horizontal(|ui| {
            ui.label("Filter:");
            ui.text_edit_singleline(&mut self.inventory_filter);
            if ui.selectable_label(self.inventory_sort == 0, "Name").clicked() {
                if self.inventory_sort == 0 { self.inventory_sort_asc = !self.inventory_sort_asc; }
                else { self.inventory_sort = 0; }
            }
            if ui.selectable_label(self.inventory_sort == 1, "Qty").clicked() {
                if self.inventory_sort == 1 { self.inventory_sort_asc = !self.inventory_sort_asc; }
                else { self.inventory_sort = 1; }
            }
        });
        // Collect inventory.
        let filter = self.inventory_filter.to_lowercase();
        let mut rows: Vec<(usize, String, f64)> = if is_firm {
            self.state.actors.firms.get(&id).map(|f| f.property.iter()
                .filter(|(_, r)| r.quantity > 0.0)
                .map(|(&g, r)| (g, self.state.factuals.get_good(g).map(|x| x.name.clone()).unwrap_or_default(), r.quantity))
                .collect()).unwrap_or_default()
        } else {
            self.state.actors.pops.get(&id).map(|p| p.property.iter()
                .filter(|(_, r)| r.quantity > 0.0)
                .map(|(&g, r)| (g, self.state.factuals.get_good(g).map(|x| x.name.clone()).unwrap_or_default(), r.quantity))
                .collect()).unwrap_or_default()
        };
        rows.retain(|(_, name, _)| name.to_lowercase().contains(&filter));
        rows.sort_by(|a, b| {
            let ord = if self.inventory_sort == 0 { a.1.cmp(&b.1) } else { a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal) };
            if self.inventory_sort_asc { ord } else { ord.reverse() }
        });
        // Table.
        egui::Grid::new("inventory_grid").striped(true).show(ui, |ui| {
            ui.label("Good");
            ui.label("Qty");
            ui.label("Add");
            ui.end_row();
            for (good, name, qty) in &rows {
                ui.label(name);
                ui.label(format!("{:.2}", qty));
                let mut add = 0.0;
                if ui.add(egui::DragValue::new(&mut add).speed(0.1).range(0.0..=1000.0)).lost_focus() && add > 0.0 {
                    adds.push((id, is_firm, *good, add, false));
                }
                ui.end_row();
            }
        });
        // Add new good.
        ui.horizontal(|ui| {
            ui.label("Add good:");
            let mut new_id = 0usize;
            ui.add(egui::DragValue::new(&mut new_id).range(0..=10000));
            let mut qty = 1.0;
            ui.add(egui::DragValue::new(&mut qty).speed(0.1).range(0.0..=1000.0));
            if ui.button("Add").clicked() && new_id > 0 && qty > 0.0 {
                adds.push((id, is_firm, new_id, qty, false));
            }
        });
    }

    pub(crate) fn add_good(&mut self, id: usize, is_firm: bool, good: usize, amount: f64) {
        if is_firm {
            if let Some(firm) = self.state.actors.firms.get_mut(&id) {
                let row = firm.property.entry(good).or_insert_with(|| simpler_economy::game::firm::FirmPRow::new());
                row.quantity += amount;
            }
        } else if let Some(pop) = self.state.actors.pops.get_mut(&id) {
            let row = pop.property.entry(good).or_default();
            row.quantity += amount;
        }
    }

    pub(crate) fn add_coin(&mut self, id: usize, is_firm: bool, coin: usize, amount: f64) {
        self.add_good(id, is_firm, coin, amount);
        // Track as printed in the ledger.
        if let Some(day) = self.state.ledger.days.last_mut() {
            day.coins.entry(coin).or_default().printed += amount;
        }
    }
}

pub(crate) fn show_pop_details(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(pop) = state.actors.pops.get(&id) else { return; };
    ui.label(format!("SOL (recorded): {:.2}", pop.recorded_living().unwrap_or(0.0)));
    ui.label(format!("Goal: {:?}", pop.goal));
    ui.label(format!("Day {}/{}", pop.goal_elapsed, pop.goal_span));
    ui.label(common::personality_line(&pop.personality));
    let w = simpler_economy::game::personality::pop_goal_weights(&pop.personality);
    let names = ["gather", "reserve", "savings", "reduce", "party"];
    ui.label("Next draw:");
    for (name, weight) in names.iter().zip(w.iter()) {
        ui.label(format!("  {name}: {weight:.2}"));
    }
    ui.separator();
    ui.label("Desires:");
    for (tier, tier_desires) in pop.desires.iter().enumerate() {
        let tier_name = match tier { 0 => "basic", 1 => "common", 2 => "luxury", _ => "other" };
        for desire in tier_desires {
            let name = desire_name(state, desire);
            let filled: f64 = desire.last_fill.iter().map(|(good, units)| {
                let eff = desire.target.iter().find(|t| t.good == *good).map(|t| t.efficiency).unwrap_or(1.0);
                units * eff
            }).sum();
            let pct = if desire.amount > 0.0 { (filled / desire.amount * 100.0).min(999.0) } else { 0.0 };
            if pct > 0.5 {
                ui.label(format!("{}  {}   {:.0}% of {:.1}", tier_name, name, pct, desire.amount));
            } else {
                ui.label(format!("{}  {}   {:.1}", tier_name, name, desire.amount));
            }
            let total: f64 = desire.last_fill.iter().map(|(_, u)| *u).sum();
            if total > 0.0 {
                for (good, units) in &desire.last_fill {
                    let share = units / total * 100.0;
                    ui.label(format!("    {}  {:.0}%", good_name(state, *good), share));
                }
            }
        }
    }
}

pub(crate) fn desire_name(state: &PlayState, desire: &simpler_economy::game::desire::Desire) -> String {
    let names: Vec<String> = desire.target.iter().take(3).map(|t| good_name(state, t.good)).collect();
    if names.is_empty() { "desire".into() } else { names.join(" / ") }
}

pub(crate) fn show_firm_details(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(firm) = state.actors.firms.get(&id) else { return; };
    ui.heading("Plan");
    let span = simpler_economy::game::personality::plan_days(&firm.personality);
    if let Some(step) = firm.plan.active() {
        ui.label(format!("Goal: {:?}", step));
        let (have, need, unit) = match step {
            simpler_economy::game::personality::FirmGoal::SaveFor { days } => {
                let cost = firm.day_cost().unwrap_or(1.0);
                (firm.plan.fund, days * cost, "coin")
            }
            simpler_economy::game::personality::FirmGoal::AddLine { process } | simpler_economy::game::personality::FirmGoal::DropLine { process } => {
                let ended = firm.production_lines().find(|l| l.process == *process).map(|l| if l.completed > 0.0 { l.completed } else { l.attempted }).unwrap_or(0.0);
                (ended, firm.plan.aim, "runs")
            }
            simpler_economy::game::personality::FirmGoal::Gather { good, target } => {
                (firm.holding(*good), *target, "units")
            }
            simpler_economy::game::personality::FirmGoal::PriceTarget { good, target } => {
                (state.market.price(*good), *target, "price")
            }
            simpler_economy::game::personality::FirmGoal::SalesTarget { good, per_day } => {
                let sold = state.market.goods.get(good).map(|r| r.volume).unwrap_or(0.0);
                (sold, *per_day, "sold/day")
            }
            _ => (firm.plan.fund, firm.plan.aim.max(1.0), "fund"),
        };
        let pct = if need.abs() > 1e-9 { (have / need * 100.0).clamp(0.0, 999.0) } else { 0.0 };
        ui.label(format!("Toward goal: {have:.1} / {need:.1} {unit} ({pct:.0}%)"));
        ui.label(format!("Day {}/{}    Fund {:.0}", firm.plan.elapsed, span, firm.plan.fund));
    } else {
        ui.label("No active goal.");
    }
    ui.label(common::personality_line(&firm.personality));
    ui.label(format!("Research budget {:.2} a day", firm.research_budget));
    ui.separator();
    ui.label("Next draw weights:");
    let base = simpler_economy::game::personality::firm_step_weights(&firm.personality);
    let w = simpler_economy::game::personality::leaned_weights(base, true, firm.starve_days > 0, firm.plan.last_kind);
    let names = ["save", "add line", "drop line", "gather", "price", "sales", "cut cost", "buyback", "reissue", "acquire", "research"];
    for (name, weight) in names.iter().zip(w.iter()) {
        ui.label(format!("  {name}: {weight:.2}"));
    }
    ui.separator();
    ui.label(format!("Strategy mode: {:?}    Intent: {:?}", firm.strategy.mode, firm.strategy.intent));
    ui.separator();
    ui.label("Production lines:");
    for line in firm.production_lines() {
        let name = state.factuals.get_process(line.process).map(|p| p.name.as_str()).unwrap_or("?");
        let target = line.target.map(|t| format!("{:.1}", t)).unwrap_or_else(|| "open".to_string());
        ui.label(format!("{}  target={}  completed={:.1}/{:.1}", name, target, line.completed, line.attempted));
    }
    if let Some(margin) = firm.average_margin() {
        ui.label(format!("Average margin: {:.2}", margin));
    }
}

pub(crate) fn show_owner_link(ui: &mut egui::Ui, state: &PlayState, pop_id: usize, firm_id: usize) {
    let fraction = state.market.ownership_of(OwnershipSubject::Firm(firm_id), Actor::Pop(pop_id));
    ui.label(format!("Ownership fraction: {:.3}", fraction));
    if let Some(firm) = state.actors.firms.get(&firm_id) {
        ui.label(format!("Owner wage (this firm): {:.2}", firm.budget.wage));
        ui.label(format!("Normal profit (sold - input - wage): {:.2}",
            firm.budget.sold_value - firm.budget.input_cost - firm.budget.wage));
        ui.label(format!("Excess / dividend: {:.2}", firm.budget.dividend));
    }
    if let Some(pop) = state.actors.pops.get(&pop_id) {
        ui.label(format!("Owner pop recorded owner_pay: {:.2}", pop.records.owner_pay));
    }
}

pub(crate) fn tier_fills(pop: &simpler_economy::game::pop::Pop) -> (f64, f64, f64) {
    let mut out = [0.0; 3];
    for (tier, desires) in pop.desires.iter().enumerate().take(3) {
        if desires.is_empty() { continue; }
        let mut sum = 0.0;
        for desire in desires {
            let filled: f64 = desire.last_fill.iter().map(|(good, units)| {
                let eff = desire.target.iter().find(|t| t.good == *good).map(|t| t.efficiency).unwrap_or(1.0);
                units * eff
            }).sum();
            let pct = if desire.amount > 0.0 { (filled / desire.amount).min(1.5) } else { 0.0 };
            sum += pct;
        }
        out[tier] = sum / desires.len() as f64;
    }
    (out[0], out[1], out[2])
}

pub(crate) fn job_names(state: &PlayState, id: usize) -> (String, String) {
    let Some(pop) = state.actors.pops.get(&id) else {
        return ("—".into(), "—".into());
    };
    let mut craft = "—".to_string();
    let mut labor = "—".to_string();
    for line in &pop.job.lines {
        if line.process == 0 && line.completed == 0.0 && line.target.is_none() {
            continue;
        }
        let Some(proc) = state.factuals.get_process(line.process) else { continue; };
        if proc.is_labor() && labor == "—" {
            labor = proc.name.clone();
        } else if proc.is_craft() && craft == "—" {
            craft = proc.name.clone();
        }
    }
    (craft, labor)
}
