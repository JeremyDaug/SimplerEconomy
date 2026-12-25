//! Names, labels, value helpers, hit testing, and module summaries.

use super::*;

pub(crate) fn pop_label(state: &PlayState, id: usize) -> String {
    let Some(pop) = state.actors.pops.get(&id) else {
        return String::new();
    };
    let size = pop.demographics.household.count;
    let sol = pop.recorded_living().unwrap_or(0.0);
    let savings = savings_value(state, pop);
    format!("n={:.1}  SOL={:.1}\nsav={:.1}", size, sol, savings)
}

pub(crate) fn firm_label(state: &PlayState, id: usize) -> String {
    let Some(firm) = state.actors.firms.get(&id) else {
        return String::new();
    };
    let wealth = firm_wealth(state, firm);
    let pnl = firm.budget.sold_value - firm.budget.input_cost - firm.budget.wage;
    format!("wealth={:.0}\np/l={:.0}", wealth, pnl)
}

pub(crate) fn pop_coin(state: &PlayState, pop: &Pop) -> f64 {
    state.market.currencies.iter().map(|&c| pop.holding(c) * market_price(Some(&state.market), c)).sum()
}
pub(crate) fn pop_assets(state: &PlayState, pop: &Pop) -> f64 {
    pop.savings().iter().map(|(&g, &a)| a * market_price(Some(&state.market), g)).sum()
}
pub(crate) fn firm_coin(state: &PlayState, firm: &Firm) -> f64 {
    state.market.currencies.iter().map(|&c| firm.holding(c) * market_price(Some(&state.market), c)).sum()
}
pub(crate) fn firm_assets(state: &PlayState, firm: &Firm) -> f64 {
    firm.property.iter().filter(|(g, _)| **g != simpler_economy::game::good::TIME && !state.market.currencies.contains(g))
        .map(|(&g, r)| r.quantity * market_price(Some(&state.market), g)).sum()
}
pub(crate) fn savings_value(state: &PlayState, pop: &Pop) -> f64 {
    let mut total = 0.0;
    for (&good, &amount) in pop.savings() {
        total += amount * market_price(Some(&state.market), good);
    }
    for &currency in &state.market.currencies {
        total += pop.holding(currency) * market_price(Some(&state.market), currency);
    }
    total
}

pub(crate) fn firm_wealth(state: &PlayState, firm: &Firm) -> f64 {
    let mut total = 0.0;
    for (&good, row) in &firm.property {
        if good == TIME {
            continue;
        }
        total += row.quantity * market_price(Some(&state.market), good);
    }
    total
}

pub(crate) fn event_label(state: &PlayState, ev: &SimEvent) -> String {
    match ev {
        SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, good, money } => {
            let b = if *buyer_firm { format!("Firm {}", buyer) } else { format!("Pop {}", buyer) };
            let s = if *seller_firm { format!("Firm {}", seller) } else { format!("Pop {}", seller) };
            format!("{} bought {:.2} {} from {}", b, money, good_name(state, *good), s)
        }
        SimEvent::Dividend { firm, pop, amount } => format!("Firm {} dividend {:.2} to Pop {}", firm, amount, pop),
        SimEvent::Migration { from, to, households } => format!("{:.1} households  Pop {} → Pop {}", households, from, to),
        SimEvent::Split { parent, child } => format!("Pop {} split off Pop {}", parent, child),
        SimEvent::FoundFirm { pop, firm } => format!("Pop {} founded Firm {}", pop, firm),
        SimEvent::DiePop { id } => format!("Pop {} died", id),
        SimEvent::DieFirm { id } => format!("Firm {} died", id),
    }
}

pub(crate) fn producers_of(state: &PlayState, good: usize) -> Vec<(usize, bool, f64, f64, f64)> {
    let mut out = Vec::new();
    let makes = |process: usize| -> bool {
        state.factuals.get_process(process).is_some_and(|p| p.outputs.iter().any(|o| o.good == good))
    };
    for (id, pop) in &state.actors.pops {
        if pop.job.lines.iter().any(|line| makes(line.process)) {
            let offered = pop.offer_records.get(&good).map(|r| r.last_offered).unwrap_or(0.0);
            let produced = pop.job.lines.iter().enumerate()
                .filter(|(_, line)| makes(line.process))
                .map(|(index, _)| pop.line_made.get(index).copied().unwrap_or(0.0))
                .sum::<f64>();
            let sold = pop.property.get(&good).map(|r| r.sold).unwrap_or(0.0);
            out.push((*id, false, offered, produced, sold));
        }
    }
    for (id, firm) in &state.actors.firms {
        if firm.production_lines().any(|line| makes(line.process)) {
            let offered = firm.day_offered.get(&good).copied().unwrap_or(0.0);
            let produced = firm.property.get(&good).map(|r| r.made).unwrap_or(0.0);
            let sold = firm.property.get(&good).map(|r| r.sold).unwrap_or(0.0);
            out.push((*id, true, offered, produced, sold));
        }
    }
    out.sort_by(|a, b| b.4.partial_cmp(&a.4).unwrap_or(std::cmp::Ordering::Equal));
    out
}

pub(crate) fn buyers_of(state: &PlayState, good: usize) -> Vec<(usize, bool, f64, f64)> {
    let mut out = Vec::new();
    for (id, pop) in &state.actors.pops {
        let sought = pop.day_sought.get(&good).copied().unwrap_or(0.0);
        let got = pop.day_bought.get(&good).copied().unwrap_or(0.0);
        if sought > 0.0 || got > 0.0 {
            out.push((*id, false, sought, got));
        }
    }
    for (id, firm) in &state.actors.firms {
        let sought = firm.day_sought.get(&good).copied().unwrap_or(0.0);
        let got = firm.day_bought.get(&good).copied().unwrap_or(0.0);
        if sought > 0.0 || got > 0.0 {
            out.push((*id, true, sought, got));
        }
    }
    out.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    out
}

pub(crate) fn good_name(state: &PlayState, id: usize) -> String {
    if id == SUBSISTENCE_SERIES {
        "Subsistence wage (value per hour)".to_string()
    } else {
        state.factuals.goods.get(&id)
            .map(|g| g.name.clone())
            .unwrap_or_else(|| format!("Good {}", id))
    }
}

pub(crate) fn tag_name(tag: &GoodTag) -> String {
    match tag {
        GoodTag::Restricted => "Restricted".into(),
        GoodTag::Immobile => "Immobile".into(),
        GoodTag::Exposure => "Exposure".into(),
        GoodTag::Untradeable => "Untradeable".into(),
        GoodTag::Auctioned => "Auctioned".into(),
        GoodTag::Skill => "Skill".into(),
        GoodTag::Industrial => "Industrial".into(),
        GoodTag::Research => "Research".into(),
        GoodTag::LandUse => "LandUse".into(),
        GoodTag::Share => "Share".into(),
        GoodTag::Money => "Money".into(),
        GoodTag::Token(_) => "Token".into(),
        GoodTag::Credit(_) => "Credit".into(),
        GoodTag::Transport(_) => "Transport".into(),
        GoodTag::Weapon => "Weapon".into(),
        GoodTag::Armor => "Armor".into(),
        GoodTag::MilitarySupply => "MilitarySupply".into(),
    }
}

pub(crate) fn hit_test(entities: &HashMap<ActorKey, Entity>, world: egui::Pos2) -> Option<ActorKey> {
    let mut best: Option<(ActorKey, f32)> = None;
    for (key, ent) in entities {
        let radius = key.hit_radius();
        let d = world.distance(ent.pos);
        if d <= radius {
            if best.map(|(_, bd)| d < bd).unwrap_or(true) {
                best = Some((*key, d));
            }
        }
    }
    best.map(|(key, _)| key)
}

/// Draws text with a dark outline so it stays readable on any background.
pub(crate) fn outlined_text(painter: &egui::Painter, pos: egui::Pos2, text: String, font: egui::FontId) {
    let outline = egui::Color32::from_black_alpha(220);
    for off in [egui::vec2(-1.0, 0.0), egui::vec2(1.0, 0.0), egui::vec2(0.0, -1.0), egui::vec2(0.0, 1.0)] {
        painter.text(pos + off, egui::Align2::CENTER_TOP, &text, font.clone(), outline);
    }
    painter.text(pos, egui::Align2::CENTER_TOP, text, font, egui::Color32::WHITE);
}

pub(crate) #[allow(dead_code)]
fn point_to_segment(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let ap = p - a;
    let len2 = ab.length_sq();
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = (ap.dot(ab) / len2).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.distance(proj)
}

pub(crate) fn religion_name(state: &PlayState, id: usize) -> String {
    state
        .factuals
        .religions
        .get(&id)
        .map(|r| r.name.clone())
        .unwrap_or_else(|| format!("Religion {id}"))
}

pub(crate) fn process_name(state: &PlayState, id: usize) -> String {
    state
        .factuals
        .processes
        .get(&id)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| format!("Process {id}"))
}

pub(crate) fn institution_name(state: &PlayState, id: usize) -> String {
    state
        .factuals
        .institutions
        .get(&id)
        .map(|d| d.name.clone())
        .unwrap_or_else(|| format!("Institution {id}"))
}

pub(crate) fn nation_name(state: &PlayState, id: usize) -> String {
    state
        .actors
        .nations
        .get(&id)
        .map(|n| n.name.clone())
        .unwrap_or_else(|| format!("Nation {id}"))
}

pub(crate) fn institution_kind_name(kind: simpler_economy::game::institution::InstitutionKind) -> &'static str {
    use simpler_economy::game::institution::InstitutionKind;
    match kind {
        InstitutionKind::Church => "Church",
    }
}

pub(crate) fn actor_name(state: &PlayState, actor: simpler_economy::game::actor::Actor) -> String {
    use simpler_economy::game::actor::Actor;
    match actor {
        Actor::Pop(id) => format!("Pop {id}"),
        Actor::Firm(id) => state
            .actors
            .firms
            .get(&id)
            .map(|f| f.name.clone())
            .unwrap_or_else(|| format!("Firm {id}")),
        Actor::Institution(id) => institution_name(state, id),
        Actor::Nation(id) => nation_name(state, id),
    }
}

pub(crate) fn format_price(price: &simpler_economy::game::module::Price, as_percent: bool) -> String {
    use simpler_economy::game::module::{Price, PriceUnit};
    match price {
        Price::Static(v) if as_percent => format!("{:.1}%", v * 100.0),
        Price::Static(v) => format!("{:.2}", v),
        Price::Unit { amount, unit: PriceUnit::DaysNeeds } => format!("{:.2}× days' needs", amount),
    }
}

pub(crate) fn format_good_target(state: &PlayState, target: &simpler_economy::game::module::GoodTarget) -> String {
    let mut parts: Vec<String> = Vec::new();
    for &g in &target.goods {
        parts.push(good_name(state, g));
    }
    for cat in &target.categories {
        parts.push(format!("#{cat}"));
    }
    let base = if parts.is_empty() { "all goods".to_string() } else { parts.join(", ") };
    if target.require_categories.is_empty() {
        base
    } else {
        format!("{base} (requiring {})", target.require_categories.join(" & "))
    }
}

pub(crate) fn format_public_pricing(pricing: &simpler_economy::game::module::PublicPricing) -> String {
    use simpler_economy::game::module::PublicPricing;
    match pricing {
        PublicPricing::Competitive => "competitive".to_string(),
        PublicPricing::Margin(m) => format!("{:+.0}% margin", m * 100.0),
        PublicPricing::Fixed(p) => format!("fixed {}", format_price(p, false)),
        PublicPricing::Free => "free".to_string(),
    }
}

/// Firms a charter's holders cover besides themselves: controlled children and
/// grandchildren, and members of a holder Association, Trust, or Guild and
/// their children. Empty when no holder covers anyone else.
pub(crate) fn charter_coverage(state: &PlayState, holders: &[Actor]) -> String {
    let graph = common::ownership_graph(state);
    let mut parts = Vec::new();
    for holder in holders {
        let Actor::Firm(fid) = *holder else { continue };
        let covered: Vec<String> = graph
            .charter_covered_firms(fid)
            .into_iter()
            .filter(|&id| id != fid)
            .map(|id| common::firm_name(state, id))
            .collect();
        if !covered.is_empty() {
            parts.push(format!("{} covers {}", common::firm_name(state, fid), covered.join(", ")));
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" [coverage: {}]", parts.join("; "))
    }
}

pub(crate) fn module_summary(state: &PlayState, module: &simpler_economy::game::module::Module) -> String {
    use simpler_economy::game::module::{Module, TaxKind};
    match module {
        Module::Produce { good, price, .. } => {
            let p = price.as_ref().map(|p| format_price(p, false)).unwrap_or_else(|| "free".to_string());
            format!("Produce {} ({})", good_name(state, *good), p)
        }
        Module::Services { process, .. } => format!("Services: {}", process_name(state, *process)),
        Module::Research { per_time } => format!("Research: {:.2} exp/time", per_time),
        Module::Festival { reserve_per_household, per_household } => {
            format!("Festival: {:.1}/hh (reserve {:.1}/hh)", per_household, reserve_per_household)
        }
        Module::SalesTax { target, rate, kind, .. } => {
            let is_pct = matches!(kind, TaxKind::Percent);
            format!("Sales tax {} on {}", format_price(rate, is_pct), format_good_target(state, target))
        }
        Module::Charter { target, holders } => {
            let who = if holders.is_empty() {
                "no holders".to_string()
            } else {
                holders.iter().map(|&a| actor_name(state, a)).collect::<Vec<_>>().join(", ")
            };
            format!(
                "Charter on {} ({}){}",
                format_good_target(state, target),
                who,
                charter_coverage(state, holders)
            )
        }
        Module::MonopolyCharter { target, holder } => {
            format!(
                "Monopoly on {} ({}){}",
                format_good_target(state, target),
                actor_name(state, *holder),
                charter_coverage(state, &[*holder])
            )
        }
        Module::Ban { target, .. } => format!("Ban on {}", format_good_target(state, target)),
        Module::WealthTax { target, rate, floor, .. } => {
            format!("Wealth tax {} on {} (floor {:.1})", format_price(rate, true), format_good_target(state, target), floor)
        }
        Module::IncomeTax { rate } => format!("Income tax {}", format_price(rate, true)),
        Module::Vat { rate } => format!("VAT {}", format_price(rate, true)),
        Module::PollTax { rate, .. } => format!("Poll tax {}/target", format_price(rate, false)),
        Module::BabyTax { rate } => format!("Baby tax {}/birth", format_price(rate, false)),
        Module::Tariff { good, rate, import, export } => {
            let scope = good.map_or("all goods".to_string(), |g| good_name(state, g));
            let way = match (import, export) {
                (true, true) => "import & export",
                (true, false) => "import",
                (false, true) => "export",
                (false, false) => "none",
            };
            format!("Tariff {:.1}% on {scope} ({way})", rate * 100.0)
        }
        Module::Subvention { good, rate, import, export } => {
            let scope = good.map_or("all goods".to_string(), |g| good_name(state, g));
            let way = match (import, export) {
                (true, true) => "import & export",
                (true, false) => "import",
                (false, true) => "export",
                (false, false) => "none",
            };
            format!("Subvention {:.1}% on {scope} ({way})", rate * 100.0)
        }
        Module::PublicProvision { good, target_units, pricing, owned_firm, .. } => {
            let mode = match owned_firm {
                Some(fid) => format!("owned {}", actor_name(state, simpler_economy::game::actor::Actor::Firm(*fid))),
                None => "buy & resell".to_string(),
            };
            format!(
                "Public provision: {} (target {:.0}, {}, {})",
                good_name(state, *good),
                target_units,
                format_public_pricing(pricing),
                mode
            )
        }
    }
}
