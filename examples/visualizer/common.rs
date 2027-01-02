//! Small shared readouts for the visualizer: share holders of every actor
//! type, firm structure and role names, and the five personality axes.

use super::*;
use simpler_economy::game::firm_structure::FirmStructure;
use simpler_economy::game::personality::Personality;
use simpler_economy::game::share::share_id;

/// One holder of a firm's shares.
#[derive(Clone)]
pub(super) struct ShareHolder {
    pub actor: Actor,
    pub units: f64,
    /// The firm itself, holding its own shares as treasury.
    pub treasury: bool,
}

/// Every holder of a firm's shares: pops, other firms, nations, and
/// institutions, plus the firm's own treasury shares. Largest holding first.
/// Returns the holders, total shares outstanding, and treasury shares.
pub(super) fn share_holders(state: &PlayState, firm_id: usize) -> (Vec<ShareHolder>, f64, f64) {
    let sid = share_id(firm_id);
    let mut holders = Vec::new();
    let a = &state.actors;
    for (&id, pop) in &a.pops {
        let held = pop.holding(sid);
        if held >= 1.0 {
            holders.push(ShareHolder { actor: Actor::Pop(id), units: held, treasury: false });
        }
    }
    let mut treasury = 0.0;
    for (&id, firm) in &a.firms {
        let held = firm.holding(sid);
        if held < 1.0 {
            continue;
        }
        if id == firm_id {
            treasury = held;
        }
        holders.push(ShareHolder { actor: Actor::Firm(id), units: held, treasury: id == firm_id });
    }
    for (&id, nation) in &a.nations {
        let held = nation.holding(sid);
        if held >= 1.0 {
            holders.push(ShareHolder { actor: Actor::Nation(id), units: held, treasury: false });
        }
    }
    for (&id, inst) in &a.institutions {
        let held = inst.holding(sid);
        if held >= 1.0 {
            holders.push(ShareHolder { actor: Actor::Institution(id), units: held, treasury: false });
        }
    }
    holders.sort_by(|x, y| y.units.total_cmp(&x.units).then(x.actor.cmp(&y.actor)));
    let outstanding: f64 = holders.iter().map(|h| h.units).sum();
    (holders, outstanding, treasury)
}

/// "pop 3 name", "firm 7 name", ... with "(treasury)" for the firm's own shares.
pub(super) fn holder_label(state: &PlayState, actor: Actor, treasury: bool) -> String {
    let (kind, id) = match actor {
        Actor::Pop(id) => ("pop", id),
        Actor::Firm(id) => ("firm", id),
        Actor::Nation(id) => ("nation", id),
        Actor::Institution(id) => ("institution", id),
    };
    if treasury {
        return format!("{kind} {id} (treasury)");
    }
    let name = actor_name(state, actor);
    if name.is_empty() {
        format!("{kind} {id}")
    } else {
        format!("{kind} {id} {name}")
    }
}

/// Short name of a firm structure.
pub(super) fn structure_name(s: FirmStructure) -> &'static str {
    match s {
        FirmStructure::Standard => "Standard",
        FirmStructure::Cooperative => "Cooperative",
        FirmStructure::Partnership => "Partnership",
        FirmStructure::Association => "Association",
        FirmStructure::Trust => "Trust",
        FirmStructure::Guild => "Guild",
    }
}

/// Short badge for a firm on the canvas or in tables: its structure when not
/// Standard, else its module role (Bank, Merchant, Border).
pub(super) fn firm_badge(firm: &Firm) -> Option<&'static str> {
    match firm.structure {
        FirmStructure::Cooperative => return Some("Coop"),
        FirmStructure::Partnership => return Some("Part"),
        FirmStructure::Association => return Some("Assoc"),
        FirmStructure::Trust => return Some("Trust"),
        FirmStructure::Guild => return Some("Guild"),
        FirmStructure::Standard => {}
    }
    if firm.is_bank() {
        Some("Savings")
    } else if firm.is_domestic_merchant() {
        Some("Merch")
    } else if firm.is_border_merchant() {
        Some("Border")
    } else {
        None
    }
}

/// All five personality axes on one line.
pub(super) fn personality_line(p: &Personality) -> String {
    format!(
        "Aggression {:+.2} | Novelty {:+.2} | Centralization {:+.2} | Intervention {:+.2} | Cooperation {:+.2}",
        p.aggression, p.novelty, p.centralization, p.intervention, p.cooperation
    )
}

/// A fresh ownership graph for display, so the view is right even before the
/// first turn.
pub(super) fn ownership_graph(state: &PlayState) -> simpler_economy::game::ownership_graph::OwnershipGraph {
    simpler_economy::game::ownership_graph::OwnershipGraph::build_from_maps(
        &state.market,
        &state.actors.pops,
        &state.actors.firms,
    )
}

/// Live (not dead) firm ids, sorted.
pub(super) fn live_firms(state: &PlayState) -> Vec<usize> {
    let mut ids: Vec<usize> = state
        .actors
        .firms
        .iter()
        .filter(|(_, f)| !f.dead)
        .map(|(id, _)| *id)
        .collect();
    ids.sort_unstable();
    ids
}

/// "id name" for a firm.
pub(super) fn firm_name(state: &PlayState, id: usize) -> String {
    state
        .actors
        .firms
        .get(&id)
        .map(|f| format!("{id} {}", f.name))
        .unwrap_or_else(|| format!("{id} (gone)"))
}
