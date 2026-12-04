//! Market visualizer.
//!
//! Loads `data/world` then the firm-tester scenario (pops + firms + owners)
//! and opens an interactive window. Pops are circles, firms are squares.
//! Data refreshes after each completed turn.
//!
//! ```text
//! cargo run --example visualizer
//! ```

mod load;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use simpler_economy::game::actor::Actor;
use simpler_economy::game::actors::Actors;
use simpler_economy::game::factuals::Factuals;
use simpler_economy::game::firm::Firm;
use simpler_economy::game::good::TIME;
use simpler_economy::game::ledger::CoinLedger;
use simpler_economy::game::market::OwnershipSubject;
use simpler_economy::game::pop::{market_price, Pop};
use simpler_economy::playstate::PlayState;

use load::load_scenario;

const WORLD_DIR: &str = "world";
const SCENARIO_DIR: &str = "firm_tester";

/// How fast the simulation should run.
#[derive(Clone, Copy, PartialEq)]
enum Speed {
    VerySlow,  // 10 s / turn
    Slow,      // 5 s / turn
    Normal,    // 1 s / turn
    Fast,      // 2 turns / s
    VeryFast,  // 5 turns / s
    Blazing,   // as fast as possible
}

impl Speed {
    fn interval(&self) -> Option<Duration> {
        match self {
            Speed::VerySlow => Some(Duration::from_secs(10)),
            Speed::Slow => Some(Duration::from_secs(5)),
            Speed::Normal => Some(Duration::from_secs(1)),
            Speed::Fast => Some(Duration::from_millis(500)),
            Speed::VeryFast => Some(Duration::from_millis(200)),
            Speed::Blazing => None,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Speed::VerySlow => "very slow",
            Speed::Slow => "slow",
            Speed::Normal => "normal",
            Speed::Fast => "fast",
            Speed::VeryFast => "very fast",
            Speed::Blazing => "blazing",
        }
    }
}

/// Screen position and motion state for one actor.
#[derive(Clone)]
struct Entity {
    pos: egui::Pos2,
    /// Orbit angle in radians. Only used by pops.
    angle: f64,
    /// Orbit radius. Owners use a small radius around their firm.
    radius: f32,
    /// True while the user is dragging this actor.
    dragging: bool,
    /// Which firm this pop owns, if any. Used for the connecting line.
    owns: Option<usize>,
}

/// Which popup is open.
#[derive(Clone, Copy, PartialEq)]
enum Popup {
    Actor(usize, bool), // id, is_firm
    OwnerLink(usize, usize), // pop, firm
    Inventory(usize, bool),
    PopDetails(usize),
    FirmDetails(usize),
}

struct Visualizer {
    state: PlayState,
    entities: HashMap<usize, Entity>,
    /// True = firm, false = pop. Keyed by id (ids are unique across both in practice).
    is_firm: HashMap<usize, bool>,
    playing: bool,
    speed: Speed,
    last_tick: Instant,
    popups: Vec<Popup>,
    /// Id currently being dragged, if any.
    drag_id: Option<usize>,
    drag_offset: egui::Vec2,
}

impl Visualizer {
    fn new() -> Self {
        let state = stand_up(SCENARIO_DIR);
        let mut entities = HashMap::new();
        let mut is_firm = HashMap::new();

        // Place firms in a loose grid first.
        let mut firm_ids: Vec<usize> = state.actors.firms.keys().copied().collect();
        firm_ids.sort_unstable();
        for (i, &id) in firm_ids.iter().enumerate() {
            let col = (i % 5) as f32;
            let row = (i / 5) as f32;
            entities.insert(
                id,
                Entity {
                    pos: egui::pos2(180.0 + col * 160.0, 140.0 + row * 140.0),
                    angle: 0.0,
                    radius: 0.0,
                    dragging: false,
                    owns: None,
                },
            );
            is_firm.insert(id, true);
        }

        // Place pops. Owners orbit their firm; others orbit a loose center.
        let mut pop_ids: Vec<usize> = state.actors.pops.keys().copied().collect();
        pop_ids.sort_unstable();
        for (i, &id) in pop_ids.iter().enumerate() {
            let owns = firm_ids.iter().find(|&&fid| {
                state.market.ownership_of(OwnershipSubject::Firm(fid), Actor::Pop(id)) > 0.0
            }).copied();

            let (base, radius) = if let Some(fid) = owns {
                (entities[&fid].pos, 48.0)
            } else {
                let col = (i % 8) as f32;
                let row = (i / 8) as f32;
                (egui::pos2(120.0 + col * 90.0, 420.0 + row * 80.0), 60.0 + (i % 3) as f32 * 12.0)
            };

            entities.insert(
                id,
                Entity {
                    pos: base + egui::vec2(radius, 0.0),
                    angle: (i as f64) * 0.7,
                    radius,
                    dragging: false,
                    owns,
                },
            );
            is_firm.insert(id, false);
        }

        Self {
            state,
            entities,
            is_firm,
            playing: false,
            speed: Speed::Normal,
            last_tick: Instant::now(),
            popups: Vec::new(),
            drag_id: None,
            drag_offset: egui::Vec2::ZERO,
        }
    }

    fn advance(&mut self) {
        self.state.advance_turn();
        // Ownership can change (founding, splits). Refresh the owns links.
        self.refresh_ownership();
    }

    fn refresh_ownership(&mut self) {
        for (id, ent) in self.entities.iter_mut() {
            if self.is_firm.get(id).copied().unwrap_or(false) {
                continue;
            }
            ent.owns = self.state.actors.firms.keys().find(|&&fid| {
                self.state.market.ownership_of(OwnershipSubject::Firm(fid), Actor::Pop(*id)) > 0.0
            }).copied();
        }
    }

    fn popup_open_for(&self, id: usize) -> bool {
        self.popups.iter().any(|p| match p {
            Popup::Actor(pid, _) | Popup::Inventory(pid, _) | Popup::PopDetails(pid) | Popup::FirmDetails(pid) => *pid == id,
            Popup::OwnerLink(pop, firm) => *pop == id || *firm == id,
        })
    }

    fn close_top_popup(&mut self) {
        self.popups.pop();
    }
}

impl eframe::App for Visualizer {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Keyboard
        ctx.input(|i| {
            if i.key_pressed(egui::Key::Escape) {
                if self.popups.is_empty() {
                    self.playing = false; // pause only, never unpause
                } else {
                    self.close_top_popup();
                }
            }
            if i.key_pressed(egui::Key::Space) && !i.modifiers.alt {
                self.playing = !self.playing;
            }
            if i.key_pressed(egui::Key::Space) && i.modifiers.alt {
                if self.playing {
                    self.playing = false;
                }
                self.advance();
                self.playing = true; // un-pause after the step
            }
        });

        // Advance turns according to speed while playing
        if self.playing {
            match self.speed.interval() {
                None => {
                    // blazing: step a few times per frame so the UI stays responsive
                    for _ in 0..8 {
                        self.advance();
                    }
                }
                Some(interval) => {
                    if self.last_tick.elapsed() >= interval {
                        self.advance();
                        self.last_tick = Instant::now();
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Top control bar
        egui::Panel::top("controls").show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("+1 Turn").clicked() {
                    self.advance();
                }
                if ui.button(if self.playing { "Pause" } else { "Play" }).clicked() {
                    self.playing = !self.playing;
                    self.last_tick = Instant::now();
                }
                ui.separator();
                for s in [Speed::VerySlow, Speed::Slow, Speed::Normal, Speed::Fast, Speed::VeryFast, Speed::Blazing] {
                    let selected = self.speed == s;
                    if ui.selectable_label(selected, s.label()).clicked() {
                        self.speed = s;
                        self.last_tick = Instant::now();
                    }
                }
                ui.separator();
                ui.label(format!("Turn {}", self.state.turn));
                if self.playing {
                    ui.label(format!("({})", self.speed.label()));
                } else {
                    ui.label("(paused)");
                }
            });
        });

        // Main canvas
        egui::CentralPanel::default().show(ui, |ui| {
            let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
            let _rect = response.rect;

            // Update orbits (only pops whose details window is closed and not being dragged)
            let dt = 0.016;
            let firm_pos: HashMap<usize, egui::Pos2> = self.entities.iter()
                .filter(|(id, _)| self.is_firm.get(id).copied().unwrap_or(false))
                .map(|(id, ent)| (*id, ent.pos))
                .collect();
            let frozen: std::collections::HashSet<usize> = self.entities.keys()
                .filter(|id| self.popup_open_for(**id))
                .copied()
                .collect();
            for (id, ent) in self.entities.iter_mut() {
                if self.is_firm.get(id).copied().unwrap_or(false) {
                    continue;
                }
                if ent.dragging || frozen.contains(id) {
                    continue;
                }
                ent.angle += dt * 0.4;
                let center = if let Some(fid) = ent.owns {
                    firm_pos.get(&fid).copied().unwrap_or(ent.pos)
                } else {
                    ent.pos - egui::vec2(ent.radius * ent.angle.cos() as f32, ent.radius * ent.angle.sin() as f32)
                };
                ent.pos = center + egui::vec2(
                    ent.radius * ent.angle.cos() as f32,
                    ent.radius * ent.angle.sin() as f32,
                );
            }

            // Draw owner lines first (under the shapes)
            for (id, ent) in &self.entities {
                if let Some(fid) = ent.owns {
                    if let Some(firm_ent) = self.entities.get(&fid) {
                        let line = [ent.pos, firm_ent.pos];
                        painter.line_segment(line, egui::Stroke::new(2.0, egui::Color32::from_gray(90)));
                        // click detection for the line
                        if response.clicked() {
                            if let Some(pointer) = response.interact_pointer_pos() {
                                let dist = point_to_segment(pointer, line[0], line[1]);
                                if dist < 8.0 {
                                    self.popups.push(Popup::OwnerLink(*id, fid));
                                }
                            }
                        }
                    }
                }
            }

            // Draw actors
            for (id, ent) in &self.entities {
                let is_firm = self.is_firm.get(id).copied().unwrap_or(false);
                let color = if is_firm {
                    egui::Color32::from_rgb(70, 130, 180)
                } else {
                    egui::Color32::from_rgb(60, 180, 90)
                };
                let frozen = !is_firm && self.popup_open_for(*id);
                let stroke = if frozen {
                    egui::Stroke::new(2.5, egui::Color32::WHITE)
                } else {
                    egui::Stroke::new(1.5, egui::Color32::from_gray(40))
                };

                if is_firm {
                    let half = 22.0;
                    let r = egui::Rect::from_center_size(ent.pos, egui::vec2(half * 2.0, half * 2.0));
                    painter.rect_filled(r, 3.0, color);
                    painter.rect_stroke(r, 3.0, stroke, egui::StrokeKind::Inside);
                } else {
                    painter.circle_filled(ent.pos, 18.0, color);
                    painter.circle_stroke(ent.pos, 18.0, stroke);
                }

                // ID always
                painter.text(
                    ent.pos + egui::vec2(0.0, -28.0),
                    egui::Align2::CENTER_BOTTOM,
                    format!("{}", id),
                    egui::FontId::proportional(12.0),
                    egui::Color32::WHITE,
                );

                // Key numbers
                let label = if is_firm {
                    firm_label(&self.state, *id)
                } else {
                    pop_label(&self.state, *id)
                };
                painter.text(
                    ent.pos + egui::vec2(0.0, 26.0),
                    egui::Align2::CENTER_TOP,
                    label,
                    egui::FontId::proportional(10.0),
                    egui::Color32::from_gray(220),
                );
            }

            // Interaction: drag and click
            if let Some(pointer) = response.interact_pointer_pos() {
                // start drag
                if response.drag_started() {
                    if let Some(id) = hit_test(&self.entities, &self.is_firm, pointer) {
                        self.drag_id = Some(id);
                        if let Some(ent) = self.entities.get_mut(&id) {
                            ent.dragging = true;
                            self.drag_offset = pointer - ent.pos;
                        }
                    }
                }
                // continue drag
                if response.dragged() {
                    if let Some(id) = self.drag_id {
                        if let Some(ent) = self.entities.get_mut(&id) {
                            ent.pos = pointer - self.drag_offset;
                        }
                    }
                }
                // end drag
                if response.drag_stopped() {
                    if let Some(id) = self.drag_id.take() {
                        if let Some(ent) = self.entities.get_mut(&id) {
                            ent.dragging = false;
                        }
                    }
                }
                // click (not a drag) opens details
                if response.clicked() && self.drag_id.is_none() {
                    if let Some(id) = hit_test(&self.entities, &self.is_firm, pointer) {
                        let firm = self.is_firm.get(&id).copied().unwrap_or(false);
                        self.popups.push(Popup::Actor(id, firm));
                    }
                }
            }
        });

        // Popups
        let mut to_close = Vec::new();
        let mut to_open = Vec::new();
        for (idx, popup) in self.popups.iter().enumerate() {
            let title = match popup {
                Popup::Actor(id, true) => format!("Firm {}", id),
                Popup::Actor(id, false) => format!("Pop {}", id),
                Popup::OwnerLink(pop, firm) => format!("Ownership {} → {}", pop, firm),
                Popup::Inventory(id, true) => format!("Firm {} inventory", id),
                Popup::Inventory(id, false) => format!("Pop {} inventory", id),
                Popup::PopDetails(id) => format!("Pop {} SOL / reservations", id),
                Popup::FirmDetails(id) => format!("Firm {} plans", id),
            };
            let mut open = true;
            egui::Window::new(title)
                .id(egui::Id::unique(("popup", idx)))
                .open(&mut open)
                .show(&ctx, |ui| {
                    match popup {
                        Popup::Actor(id, is_firm) => {
                            if *is_firm {
                                show_firm_summary(ui, &self.state, *id);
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
                            show_inventory(ui, &self.state, *id, *is_firm);
                        }
                        Popup::PopDetails(id) => {
                            show_pop_details(ui, &self.state, *id);
                        }
                        Popup::FirmDetails(id) => {
                            show_firm_details(ui, &self.state, *id);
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
        for p in to_open {
            self.popups.push(p);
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

fn stand_up(scenario: &str) -> PlayState {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data");
    let world = root.join(WORLD_DIR);
    let mut factuals = Factuals::load_from_path(&world).expect("world load");
    let scenario_path = root.join(scenario);
    let loaded = load_scenario(&scenario_path, &mut factuals).expect("scenario load");
    for species in loaded.species {
        factuals.species.insert(species.id, species);
    }
    for culture in loaded.cultures {
        factuals.cultures.insert(culture.id, culture);
    }
    let mut actors = Actors::new();
    for pop in loaded.pops {
        actors.pops.insert(pop.id, pop);
    }
    for firm in loaded.firms {
        actors.firms.insert(firm.id, firm);
    }
    PlayState {
        factuals,
        market: loaded.market,
        actors,
        ledger: CoinLedger::default(),
        turn: 0,
        is_paused: false,
    }
}

fn pop_label(state: &PlayState, id: usize) -> String {
    let Some(pop) = state.actors.pops.get(&id) else {
        return String::new();
    };
    let size = pop.demographics.household.count;
    let sol = pop.recorded_living().unwrap_or(0.0);
    let savings = savings_value(state, pop);
    format!("n={:.1}  SOL={:.1}\nsav={:.1}", size, sol, savings)
}

fn firm_label(state: &PlayState, id: usize) -> String {
    let Some(firm) = state.actors.firms.get(&id) else {
        return String::new();
    };
    let wealth = firm_wealth(state, firm);
    let pnl = firm.budget.sold_value - firm.budget.input_cost - firm.budget.wage;
    format!("w={:.0}\np/l={:.0}", wealth, pnl)
}

fn savings_value(state: &PlayState, pop: &Pop) -> f64 {
    let mut total = 0.0;
    for (&good, &amount) in pop.savings() {
        total += amount * market_price(Some(&state.market), good);
    }
    for &currency in &state.market.currencies {
        total += pop.holding(currency) * market_price(Some(&state.market), currency);
    }
    total
}

fn firm_wealth(state: &PlayState, firm: &Firm) -> f64 {
    let mut total = 0.0;
    for (&good, row) in &firm.property {
        if good == TIME {
            continue;
        }
        total += row.quantity * market_price(Some(&state.market), good);
    }
    total
}

fn show_pop_summary(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(pop) = state.actors.pops.get(&id) else { return; };
    ui.label(format!("Households: {:.2}", pop.demographics.household.count));
    ui.label(format!("SOL: {:.2}", pop.recorded_living().unwrap_or(0.0)));
    ui.label(format!("Savings value: {:.2}", savings_value(state, pop)));
    ui.label(format!("Subsistence rate: {:.2}", pop.subsistence_rate));
}

fn show_firm_summary(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(firm) = state.actors.firms.get(&id) else { return; };
    ui.label(format!("Name: {}", firm.name));
    ui.label(format!("Wealth: {:.2}", firm_wealth(state, firm)));
    ui.label(format!("Today sold: {:.2}", firm.budget.sold_value));
    ui.label(format!("Today input: {:.2}", firm.budget.input_cost));
    ui.label(format!("Wage paid: {:.2}", firm.budget.wage));
    ui.label(format!("Dividend: {:.2}", firm.budget.dividend));
    ui.label(format!("Dead: {}", firm.dead));
}

fn show_inventory(ui: &mut egui::Ui, state: &PlayState, id: usize, is_firm: bool) {
    if is_firm {
        let Some(firm) = state.actors.firms.get(&id) else { return; };
        for (&good, row) in &firm.property {
            if row.quantity <= 0.0 { continue; }
            let name = state.factuals.get_good(good).map(|g| g.name.as_str()).unwrap_or("?");
            ui.label(format!("{}: {:.2}", name, row.quantity));
        }
    } else {
        let Some(pop) = state.actors.pops.get(&id) else { return; };
        for (&good, row) in &pop.property {
            if row.quantity <= 0.0 { continue; }
            let name = state.factuals.get_good(good).map(|g| g.name.as_str()).unwrap_or("?");
            ui.label(format!("{}: {:.2}", name, row.quantity));
        }
        if !pop.savings().is_empty() {
            ui.separator();
            ui.label("Savings:");
            for (&good, &amount) in pop.savings() {
                let name = state.factuals.get_good(good).map(|g| g.name.as_str()).unwrap_or("?");
                ui.label(format!("{}: {:.2}", name, amount));
            }
        }
    }
}

fn show_pop_details(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(pop) = state.actors.pops.get(&id) else { return; };
    ui.label(format!("SOL (recorded): {:.2}", pop.recorded_living().unwrap_or(0.0)));
    ui.separator();
    ui.label("Desires:");
    for (tier, tier_desires) in pop.desires.iter().enumerate() {
        let tier_name = match tier { 0 => "basic", 1 => "common", 2 => "luxury", _ => "other" };
        for desire in tier_desires {
            ui.label(format!("{} desire amount {:.2} sat {:.2}", tier_name, desire.amount, desire.satisfaction));
        }
    }
}

fn show_firm_details(ui: &mut egui::Ui, state: &PlayState, id: usize) {
    let Some(firm) = state.actors.firms.get(&id) else { return; };
    ui.label(format!("Strategy mode: {:?}", firm.strategy.mode));
    ui.label(format!("Intent: {:?}", firm.strategy.intent));
    ui.separator();
    ui.label("Production lines:");
    for line in &firm.production_line {
        let name = state.factuals.get_process(line.process).map(|p| p.name.as_str()).unwrap_or("?");
        let target = line.target.map(|t| format!("{:.1}", t)).unwrap_or_else(|| "open".to_string());
        ui.label(format!("{}  target={}  completed={:.1}/{:.1}", name, target, line.completed, line.attempted));
    }
    if let Some(margin) = firm.average_margin() {
        ui.label(format!("Average margin: {:.2}", margin));
    }
}

fn show_owner_link(ui: &mut egui::Ui, state: &PlayState, pop_id: usize, firm_id: usize) {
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

fn hit_test(entities: &HashMap<usize, Entity>, is_firm: &HashMap<usize, bool>, pointer: egui::Pos2) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (id, ent) in entities {
        let firm = is_firm.get(id).copied().unwrap_or(false);
        let radius = if firm { 22.0 } else { 18.0 };
        let d = pointer.distance(ent.pos);
        if d <= radius {
            if best.map(|(_, bd)| d < bd).unwrap_or(true) {
                best = Some((*id, d));
            }
        }
    }
    best.map(|(id, _)| id)
}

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

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Market Visualizer",
        options,
        Box::new(|_cc| Ok(Box::new(Visualizer::new()))),
    )
}
