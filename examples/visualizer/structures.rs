//! Firms & Structures window: firm structures, the ownership tree,
//! managerial complexity, partnerships, and group members.

use super::*;
use simpler_economy::game::firm_structure::FirmStructure;
use simpler_economy::game::mutual;

impl Visualizer {
    pub(super) fn show_structures_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_structures;
        egui::Window::new("Firms & Structures")
            .open(&mut open)
            .default_width(980.0)
            .default_height(680.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("structures_body")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.structures_body(ui));
            });
        self.show_structures = open;
    }

    fn structures_body(&mut self, ui: &mut egui::Ui) {
        let state = &self.state;
        let graph = common::ownership_graph(state);
        let live = common::live_firms(state);

        ui.strong("Structure counts (live firms)");
        let mut counts = [0usize; 6];
        for &id in &live {
            let i = match state.actors.firms[&id].structure {
                FirmStructure::Standard => 0,
                FirmStructure::Cooperative => 1,
                FirmStructure::Partnership => 2,
                FirmStructure::Association => 3,
                FirmStructure::Trust => 4,
                FirmStructure::Guild => 5,
            };
            counts[i] += 1;
        }
        ui.label(format!(
            "Standard {} | Cooperative {} | Partnership {} | Association {} | Trust {} | Guild {}",
            counts[0], counts[1], counts[2], counts[3], counts[4], counts[5]
        ));

        let ms = &state.market.mutual_stats;
        ui.strong("Mutual structures today");
        ui.label(format!(
            "Active: partnerships {} | associations {} | trusts {} | guilds {} | cooperatives {}",
            ms.active_partnerships, ms.active_associations, ms.active_trusts, ms.active_guilds, ms.active_cooperatives
        ));
        ui.label(format!(
            "Dues: {} payments, {:.2} coin | Support: {} payments, {:.2} coin | Price nudges {} | Partnership mergers {} | Associations co-founded {}",
            ms.dues_payments, ms.dues_coin, ms.support_payments, ms.support_coin, ms.price_nudges, ms.partnership_mergers, ms.associations_cofounded
        ));
        let ss = &state.market.subfirm_stats;
        ui.strong("Subfirms and holding companies today");
        ui.label(format!(
            "Spinoffs {} | Direct foundings {} | Rescues: rescued {}, merged {}, liquidated {} ({:.1} coin) | Bailouts {} ({:.1} coin)",
            ss.spinoffs, ss.direct_foundings, ss.rescue_rescued, ss.rescue_merged, ss.rescue_liquidated, ss.rescue_coin, ss.bailouts, ss.bailout_coin
        ));
        ui.label(format!(
            "Parent-collapse absorptions {} ({:.1} coin, cascades {}) | Internal transfers {} | First-dibs trades {} ({:.1} units, {:.1} coin)",
            ss.parent_collapse_absorptions, ss.parent_collapse_coin, ss.parent_collapse_cascades, ss.internal_transfers, ss.first_dibs_trades, ss.internal_trade_units, ss.internal_trade_coin
        ));

        ui.separator();
        ui.strong(format!("Active partnerships ({})", state.market.active_partnerships.len()));
        if state.market.active_partnerships.is_empty() {
            ui.label("  (none)");
        }
        for &(a, b) in &state.market.active_partnerships {
            let rel = &state.market.relations;
            ui.label(format!(
                "  {}  <->  {}   relation {:.2} / {:.2}",
                common::firm_name(state, a),
                common::firm_name(state, b),
                rel.relation(Actor::Firm(a), Actor::Firm(b)),
                rel.relation(Actor::Firm(b), Actor::Firm(a)),
            ));
        }

        ui.separator();
        ui.strong("Live firms");
        let mut open_firm: Option<usize> = None;
        egui::Grid::new("structures_grid").striped(true).show(ui, |ui| {
            for h in ["Firm", "Structure", "Badge", "Controlling parent", "Parents", "Children", "Complexity", "Oversight", "Mgmt need", "Mgmt filled", "Cooperation"] {
                ui.strong(h);
            }
            ui.end_row();
            for &id in &live {
                let f = &state.actors.firms[&id];
                if ui.link(common::firm_name(state, id)).clicked() {
                    open_firm = Some(id);
                }
                ui.label(common::structure_name(f.structure));
                ui.label(common::firm_badge(f).unwrap_or(""));
                ui.label(match graph.controlling_parent_of(id) {
                    Some(p) => common::firm_name(state, p),
                    None => "-".to_string(),
                });
                let parents = graph.parents_of(id);
                ui.label(if parents.is_empty() {
                    "-".to_string()
                } else {
                    parents.iter().map(|(p, s, c)| format!("{p} ({:.0}%, ctrl {:.0}%)", s * 100.0, c * 100.0)).collect::<Vec<_>>().join(", ")
                });
                let children = graph.children_of(id);
                ui.label(if children.is_empty() {
                    "-".to_string()
                } else {
                    children.iter().map(|(c, s, e)| format!("{c} ({:.0}%, ctrl {:.0}%)", s * 100.0, e * 100.0)).collect::<Vec<_>>().join(", ")
                });
                let cx = simpler_economy::game::econ_module::complexity(f, &state.factuals, None);
                ui.label(format!("{:.2}", cx.total)).on_hover_text(format!(
                    "base scale {:.2}, coordination x{:.2}, modules {}",
                    cx.base_scale, cx.coord_mult, cx.modules
                ));
                ui.label(format!("{:.2}", f.management.oversight_complexity));
                ui.label(format!("{:.2}", f.management.work_need));
                ui.label(format!("{:.0}%", f.management.fulfillment * 100.0));
                ui.label(format!("{:+.2}", f.personality.cooperation));
                ui.end_row();
            }
        });

        ui.separator();
        ui.strong("Ownership tree (top-level firms and their controlled children)");
        let tops: Vec<usize> = live.iter().copied().filter(|id| graph.controlling_parent_of(*id).is_none()).collect();
        let mut shown_any = false;
        for top in tops {
            if graph.children_of(top).is_empty() {
                continue;
            }
            shown_any = true;
            self.tree_lines(ui, &graph, top, 0, &mut Vec::new());
        }
        if !shown_any {
            ui.label("  (no parent/child firm links)");
        }

        ui.separator();
        ui.strong("Groups: Associations, Trusts, Guilds, Cooperatives, Partnerships");
        let groups: Vec<usize> = live
            .iter()
            .copied()
            .filter(|id| state.actors.firms[id].structure != FirmStructure::Standard)
            .collect();
        if groups.is_empty() {
            ui.label("  (none)");
        }
        for g in groups {
            let f = &state.actors.firms[&g];
            let (holders, outstanding, treasury) = common::share_holders(state, g);
            ui.label(egui::RichText::new(format!(
                "{} — {} (shares {:.0} outstanding, {:.0} treasury, max per member {:.0})",
                common::firm_name(state, g),
                common::structure_name(f.structure),
                outstanding,
                treasury,
                f.max_shares_per_member
            )).strong());
            if f.is_group_firm() {
                let members = mutual::group_member_firms(g, &state.factuals, &state.market, &state.actors.firms);
                ui.label(format!(
                    "  Member firms ({}): {}",
                    members.len(),
                    if members.is_empty() { "(none)".to_string() } else { members.iter().map(|&m| common::firm_name(state, m)).collect::<Vec<_>>().join(", ") }
                ));
            }
            let list: Vec<String> = holders
                .iter()
                .filter(|h| !h.treasury)
                .map(|h| {
                    let pct = if outstanding > 0.0 { h.units / outstanding * 100.0 } else { 0.0 };
                    format!("{} {:.0} ({pct:.0}%)", common::holder_label(state, h.actor, false), h.units)
                })
                .collect();
            ui.label(format!("  Holders: {}", if list.is_empty() { "(none)".to_string() } else { list.join(", ") }));
            if f.structure == FirmStructure::Partnership {
                let partners: Vec<String> = state
                    .market
                    .active_partnerships
                    .iter()
                    .filter_map(|&(a, b)| if a == g { Some(b) } else if b == g { Some(a) } else { None })
                    .map(|p| common::firm_name(state, p))
                    .collect();
                ui.label(format!("  Partners: {}", if partners.is_empty() { "(none active)".to_string() } else { partners.join(", ") }));
            }
        }

        if let Some(id) = open_firm {
            self.open_firm_popup(id);
        }
    }

    fn tree_lines(
        &self,
        ui: &mut egui::Ui,
        graph: &simpler_economy::game::ownership_graph::OwnershipGraph,
        id: usize,
        depth: usize,
        seen: &mut Vec<usize>,
    ) {
        if seen.contains(&id) || depth > 12 {
            return;
        }
        seen.push(id);
        if depth == 0 {
            let f = self.state.actors.firms.get(&id);
            let tag = f.and_then(common::firm_badge).map(|b| format!(" [{b}]")).unwrap_or_default();
            ui.label(format!("{}{tag}", common::firm_name(&self.state, id)));
        }
        for (child, stake, ctrl) in graph.children_of(id) {
            if seen.contains(&child) {
                continue;
            }
            let f = self.state.actors.firms.get(&child);
            let tag = f.and_then(common::firm_badge).map(|b| format!(" [{b}]")).unwrap_or_default();
            let controlling = if graph.controlling_parent_of(child) == Some(id) { ", controlling" } else { "" };
            ui.label(format!(
                "{}- {}{tag} ({:.0}% stake, {:.0}% control{controlling})",
                "    ".repeat(depth + 1),
                common::firm_name(&self.state, child),
                stake * 100.0,
                ctrl * 100.0
            ));
            self.tree_lines(ui, graph, child, depth + 1, seen);
        }
    }

    /// Opens the firm popup for a firm unless it is already open.
    pub(super) fn open_firm_popup(&mut self, id: usize) {
        if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, true) if *a == id)) {
            self.popups.push(Popup::Actor(id, true));
        }
        self.selected_actor = Some((id, true));
    }
}
