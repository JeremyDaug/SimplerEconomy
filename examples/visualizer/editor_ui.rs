//! Sandbox Editor window and the pause-gated edit entry point.

use simpler_economy::game::actor::Actor;
use simpler_economy::game::firm_structure::FirmStructure;
use simpler_economy::game::personality::Personality;

use crate::editor_ops as ops;
use crate::load::actor_text;
use crate::Visualizer;

const STRUCTURES: [FirmStructure; 6] = [
    FirmStructure::Standard,
    FirmStructure::Cooperative,
    FirmStructure::Partnership,
    FirmStructure::Association,
    FirmStructure::Trust,
    FirmStructure::Guild,
];

/// Editor window state: open flag, tab, picks and edit buffers.
pub(crate) struct EditorUi {
    pub(crate) open: bool,
    pub(crate) tab: usize,
    pub(crate) status: String,
    pub(crate) status_ok: bool,
    pub(crate) actor: Option<Actor>,
    pub(crate) firm: Option<usize>,
    pub(crate) nation: Option<usize>,
    pub(crate) good: usize,
    pub(crate) amount: f64,
    pub(crate) households: f64,
    pub(crate) new_firm_name: String,
    pub(crate) new_firm_owner: usize,
    pub(crate) new_firm_structure: FirmStructure,
    pub(crate) new_firm_coin: f64,
    pub(crate) new_firm_process: String,
    pub(crate) new_pop_households: f64,
    pub(crate) new_pop_coin: f64,
    pub(crate) structure: FirmStructure,
    pub(crate) max_shares: f64,
    pub(crate) holder: Option<Actor>,
    pub(crate) shares: f64,
    pub(crate) personality: Personality,
    pub(crate) personality_loaded: Option<Actor>,
    pub(crate) bank: [f64; 3],
    pub(crate) charter_holder: Option<Actor>,
    pub(crate) charter_good: usize,
    pub(crate) law_rates: Vec<f64>,
    pub(crate) legitimacy: f64,
    pub(crate) authority: f64,
    pub(crate) foreign_debt: f64,
    pub(crate) foreign_rate: f64,
    pub(crate) trust: f64,
    pub(crate) rep_actor: Option<Actor>,
    pub(crate) local_rep: f64,
    pub(crate) foreign_rep: f64,
    pub(crate) rel_from: Option<Actor>,
    pub(crate) rel_to: Option<Actor>,
    pub(crate) rel_value: f64,
}

impl Default for EditorUi {
    fn default() -> Self {
        Self {
            open: false,
            tab: 0,
            status: String::new(),
            status_ok: true,
            actor: None,
            firm: None,
            nation: None,
            good: 0,
            amount: 0.0,
            households: 1.0,
            new_firm_name: String::new(),
            new_firm_owner: 0,
            new_firm_structure: FirmStructure::Standard,
            new_firm_coin: 0.0,
            new_firm_process: String::new(),
            new_pop_households: 1.0,
            new_pop_coin: 0.0,
            structure: FirmStructure::Standard,
            max_shares: 0.0,
            holder: None,
            shares: 0.0,
            personality: Personality::drawn(1),
            personality_loaded: None,
            bank: [0.0; 3],
            charter_holder: None,
            charter_good: 0,
            law_rates: Vec::new(),
            legitimacy: 0.5,
            authority: 0.5,
            foreign_debt: 0.0,
            foreign_rate: 0.0,
            trust: 0.0,
            rep_actor: None,
            local_rep: 0.0,
            foreign_rep: 0.0,
            rel_from: None,
            rel_to: None,
            rel_value: 0.0,
        }
    }
}

impl Visualizer {
    /// # Apply Sandbox Edit
    ///
    /// Runs `edit` on the world. If the sim is playing, it pauses first and
    /// resumes after. Canvas entities and landmarks are re-synced, and the
    /// Editor status records `what` or the error.
    pub(crate) fn apply_sandbox_edit(
        &mut self,
        what: &str,
        edit: impl FnOnce(&mut simpler_economy::playstate::PlayState) -> Result<(), String>,
    ) -> bool {
        let was_playing = self.playing;
        if was_playing {
            self.playing = false;
        }
        let result = edit(&mut self.state);
        self.sync_entities();
        self.refresh_ownership();
        if was_playing {
            self.playing = true;
            self.last_tick = std::time::Instant::now();
        }
        match result {
            Ok(()) => {
                let note = if was_playing { " (auto-paused & resumed)" } else { "" };
                self.editor.status = format!("{what}{note}");
                self.editor.status_ok = true;
                true
            }
            Err(err) => {
                self.editor.status = format!("{what} failed: {err}");
                self.editor.status_ok = false;
                false
            }
        }
    }

    fn all_actors(&self) -> Vec<Actor> {
        let s = &self.state;
        let mut out: Vec<Actor> = s.actors.pops.keys().map(|id| Actor::Pop(*id)).collect();
        out.extend(s.actors.firms.iter().filter(|(_, f)| !f.dead).map(|(id, _)| Actor::Firm(*id)));
        out.extend(s.actors.nations.keys().map(|id| Actor::Nation(*id)));
        out.extend(s.actors.institutions.keys().map(|id| Actor::Institution(*id)));
        out
    }

    fn actor_label(&self, actor: Actor) -> String {
        match actor {
            Actor::Firm(id) => format!("firm:{id} {}", self.state.actors.firms.get(&id).map_or("", |f| f.name.as_str())),
            Actor::Nation(id) => format!("nation:{id} {}", self.state.actors.nations.get(&id).map_or("", |n| n.name.as_str())),
            other => actor_text(other),
        }
    }

    fn pick_actor(&self, ui: &mut egui::Ui, id: &str, pick: &mut Option<Actor>, list: &[Actor]) {
        let text = pick.map(|a| self.actor_label(a)).unwrap_or_else(|| "pick...".into());
        egui::ComboBox::from_id_salt(id).selected_text(text).show_ui(ui, |ui| {
            for a in list {
                ui.selectable_value(pick, Some(*a), self.actor_label(*a));
            }
        });
    }

    fn good_picker(&self, ui: &mut egui::Ui, id: &str, good: &mut usize) {
        let mut goods: Vec<(usize, String)> = self
            .state
            .factuals
            .goods
            .iter()
            .filter(|(g, _)| **g < simpler_economy::game::good::SHARE_BASE)
            .map(|(g, x)| (*g, x.name.clone()))
            .collect();
        goods.sort();
        let text = self.state.factuals.goods.get(good).map_or("pick...".to_string(), |g| g.name.clone());
        egui::ComboBox::from_id_salt(id).selected_text(text).show_ui(ui, |ui| {
            for (g, name) in goods {
                ui.selectable_value(good, g, format!("{g} {name}"));
            }
        });
    }

    /// # Editor Window
    pub(crate) fn editor_window(&mut self, ctx: &egui::Context) {
        if !self.editor.open {
            return;
        }
        let mut open = self.editor.open;
        egui::Window::new("Sandbox Editor")
            .open(&mut open)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, name) in ["Actors & Stock", "Ownership & Structures", "Personalities", "Econ Modules", "Laws & Nations", "Relations & Trust", "Config"].iter().enumerate() {
                        ui.selectable_value(&mut self.editor.tab, i, *name);
                    }
                });
                ui.label(if self.playing {
                    "Running: an edit pauses the sim, applies, then resumes."
                } else {
                    "Paused: edits apply while paused."
                });
                ui.separator();
                egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| match self.editor.tab {
                    0 => self.editor_actors(ui),
                    1 => self.editor_ownership(ui),
                    2 => self.editor_personalities(ui),
                    3 => self.editor_modules(ui),
                    4 => self.editor_laws(ui),
                    5 => self.editor_relations(ui),
                    _ => self.editor_config(ui),
                });
                if !self.editor.status.is_empty() {
                    ui.separator();
                    let color = if self.editor.status_ok { egui::Color32::from_rgb(120, 200, 120) } else { egui::Color32::from_rgb(230, 110, 100) };
                    ui.colored_label(color, &self.editor.status);
                }
            });
        self.editor.open = open;
    }
}

fn drag(ui: &mut egui::Ui, v: &mut f64) {
    ui.add(egui::DragValue::new(v).speed(0.1));
}

impl Visualizer {
    fn editor_actors(&mut self, ui: &mut egui::Ui) {
        let actors = self.all_actors();
        ui.horizontal(|ui| {
            ui.label("Actor:");
            let mut pick = self.editor.actor;
            self.pick_actor(ui, "ed_actor", &mut pick, &actors);
            self.editor.actor = pick;
        });
        if let Some(actor) = self.editor.actor {
            ui.horizontal(|ui| {
                ui.label("Good:");
                let mut g = self.editor.good;
                self.good_picker(ui, "ed_good", &mut g);
                self.editor.good = g;
                ui.label("Amount:");
                drag(ui, &mut self.editor.amount);
                if ui.button("Set").clicked() {
                    let (good, amount) = (self.editor.good, self.editor.amount);
                    let name = self.state.factuals.goods.get(&good).map_or(String::new(), |x| x.name.clone());
                    self.apply_sandbox_edit(&format!("Set {} {name} to {amount}", actor_text(actor)), |s| ops::set_holding(s, actor, good, amount));
                }
                if ui.button("Read").clicked() {
                    self.editor.amount = ops::holding(&self.state, actor, self.editor.good);
                }
            });
            if let Some(coin) = self.state.market.principal() {
                ui.label(format!("Coin held: {:.3}", ops::holding(&self.state, actor, coin)));
            }
            if let Actor::Pop(id) = actor {
                ui.horizontal(|ui| {
                    ui.label("Households:");
                    drag(ui, &mut self.editor.households);
                    if ui.button("Set households").clicked() {
                        let h = self.editor.households;
                        self.apply_sandbox_edit(&format!("Set pop {id} households to {h}"), |s| ops::set_households(s, id, h));
                    }
                });
            }
            if let Actor::Firm(id) = actor {
                if ui.button("Close this firm (liquidated next turn)").clicked() {
                    self.apply_sandbox_edit(&format!("Closed firm {id}"), |s| ops::close_firm(s, id));
                }
            }
        }
        ui.separator();
        ui.heading("Spawn firm");
        ui.horizontal(|ui| {
            ui.label("Name:");
            ui.text_edit_singleline(&mut self.editor.new_firm_name);
            ui.label("Owner pop:");
            ui.add(egui::DragValue::new(&mut self.editor.new_firm_owner));
        });
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("ed_new_structure").selected_text(format!("{:?}", self.editor.new_firm_structure)).show_ui(ui, |ui| {
                for s in STRUCTURES {
                    ui.selectable_value(&mut self.editor.new_firm_structure, s, format!("{s:?}"));
                }
            });
            ui.label("Coin:");
            drag(ui, &mut self.editor.new_firm_coin);
            ui.label("Process (name or id, optional):");
            ui.text_edit_singleline(&mut self.editor.new_firm_process);
        });
        if ui.button("Spawn firm").clicked() {
            let text = self.editor.new_firm_process.trim().to_string();
            let process = if text.is_empty() {
                Ok(None)
            } else if let Ok(id) = text.parse::<usize>() {
                Ok(Some(id))
            } else {
                self.state.factuals.processes.iter().find(|(_, p)| p.name == text).map(|(id, _)| Some(*id)).ok_or(format!("process {text} is not in the world"))
            };
            let (name, owner, structure, coin) = (self.editor.new_firm_name.clone(), self.editor.new_firm_owner, self.editor.new_firm_structure, self.editor.new_firm_coin);
            let mut new_id = 0;
            self.apply_sandbox_edit("Spawned firm", |s| {
                let process = process?;
                new_id = ops::spawn_firm(s, &name, owner, structure, coin, process)?;
                Ok(())
            });
            if self.editor.status_ok {
                self.editor.status = format!("Spawned firm {new_id}{}", if self.editor.status.ends_with(")") { " (auto-paused & resumed)" } else { "" });
            }
        }
        ui.separator();
        ui.heading("Spawn pop");
        ui.horizontal(|ui| {
            ui.label("Households:");
            drag(ui, &mut self.editor.new_pop_households);
            ui.label("Coin:");
            drag(ui, &mut self.editor.new_pop_coin);
            if ui.button("Spawn pop").clicked() {
                let (h, c) = (self.editor.new_pop_households, self.editor.new_pop_coin);
                self.apply_sandbox_edit("Spawned pop", |s| ops::spawn_pop(s, h, c).map(|_| ()));
            }
        });
    }

    fn firm_picker(&mut self, ui: &mut egui::Ui, id: &str) {
        let firms: Vec<Actor> = self.state.actors.firms.iter().filter(|(_, f)| !f.dead).map(|(id, _)| Actor::Firm(*id)).collect();
        let mut pick = self.editor.firm.map(Actor::Firm);
        self.pick_actor(ui, id, &mut pick, &firms);
        if let Some(Actor::Firm(f)) = pick {
            if self.editor.firm != Some(f) {
                self.editor.firm = Some(f);
                if let Some(firm) = self.state.actors.firms.get(&f) {
                    self.editor.structure = firm.structure;
                    self.editor.max_shares = firm.max_shares_per_member;
                }
                if let Some(b) = ops::bank_rates(&self.state, f) {
                    self.editor.bank = [b.0, b.1, b.2];
                }
            }
        }
    }

    fn editor_ownership(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Firm:");
            self.firm_picker(ui, "ed_own_firm");
        });
        let Some(firm) = self.editor.firm else { return };
        ui.horizontal(|ui| {
            ui.label("Structure:");
            egui::ComboBox::from_id_salt("ed_structure").selected_text(format!("{:?}", self.editor.structure)).show_ui(ui, |ui| {
                for s in STRUCTURES {
                    ui.selectable_value(&mut self.editor.structure, s, format!("{s:?}"));
                }
            });
            if ui.button("Apply structure").clicked() {
                let st = self.editor.structure;
                self.apply_sandbox_edit(&format!("Updated Firm #{firm} structure to {st:?}"), |s| ops::set_structure(s, firm, st));
            }
        });
        ui.horizontal(|ui| {
            ui.label("Max shares per member (0 = uncapped):");
            drag(ui, &mut self.editor.max_shares);
            if ui.button("Apply").clicked() {
                let m = self.editor.max_shares;
                self.apply_sandbox_edit(&format!("Set firm {firm} max shares per member to {m}"), |s| ops::set_max_shares(s, firm, m));
            }
        });
        ui.separator();
        ui.label("Shareholders (the firm itself is its treasury):");
        for (holder, units) in ops::shareholders(&self.state, firm) {
            ui.label(format!("  {} holds {units:.3}", actor_text(holder)));
        }
        let actors = self.all_actors();
        ui.horizontal(|ui| {
            ui.label("Holder:");
            let mut h = self.editor.holder;
            self.pick_actor(ui, "ed_holder", &mut h, &actors);
            self.editor.holder = h;
            ui.label("Shares:");
            drag(ui, &mut self.editor.shares);
        });
        if let Some(holder) = self.editor.holder {
            ui.horizontal(|ui| {
                if ui.button("Set / add shares").clicked() {
                    let u = self.editor.shares;
                    self.apply_sandbox_edit(&format!("Set {} shares of firm {firm} to {u}", actor_text(holder)), |s| ops::set_shares(s, firm, holder, u));
                }
                if ui.button("Remove holder").clicked() {
                    self.apply_sandbox_edit(&format!("Removed {} from firm {firm} shareholders", actor_text(holder)), |s| ops::set_shares(s, firm, holder, 0.0));
                }
            });
        }
    }

    fn editor_personalities(&mut self, ui: &mut egui::Ui) {
        let actors: Vec<Actor> = self.all_actors().into_iter().filter(|a| !matches!(a, Actor::Institution(_))).collect();
        ui.horizontal(|ui| {
            ui.label("Actor:");
            let mut pick = self.editor.personality_loaded;
            self.pick_actor(ui, "ed_pers", &mut pick, &actors);
            if pick != self.editor.personality_loaded {
                self.editor.personality_loaded = pick;
                if let Some(p) = pick.and_then(|a| ops::personality_of(&self.state, a)) {
                    self.editor.personality = p;
                }
            }
        });
        let p = &mut self.editor.personality;
        for (name, v) in [
            ("aggression", &mut p.aggression),
            ("novelty", &mut p.novelty),
            ("centralization", &mut p.centralization),
            ("intervention", &mut p.intervention),
            ("cooperation", &mut p.cooperation),
        ] {
            ui.add(egui::Slider::new(v, -1.0..=1.0).text(name));
        }
        if let Some(actor) = self.editor.personality_loaded {
            if ui.button("Apply personality").clicked() {
                let p = self.editor.personality;
                self.apply_sandbox_edit(&format!("Updated {} personality", actor_text(actor)), |s| ops::set_personality(s, actor, p));
            }
        }
    }

    fn editor_modules(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Firm:");
            self.firm_picker(ui, "ed_mod_firm");
        });
        let Some(firm) = self.editor.firm else { return };
        if let Some(f) = self.state.actors.firms.get(&firm) {
            for m in &f.econ_modules {
                ui.label(format!("  {}: {}", m.label(), m.summary()));
            }
        }
        for kind in [ops::ModuleKind::DomesticMerchant, ops::ModuleKind::BorderMerchant, ops::ModuleKind::Bank] {
            ui.horizontal(|ui| {
                ui.label(kind.label());
                if ui.button("Attach").clicked() {
                    self.apply_sandbox_edit(&format!("Attached {} to firm {firm}", kind.label()), |s| ops::attach_module(s, firm, kind));
                }
                if ui.button("Remove").clicked() {
                    self.apply_sandbox_edit(&format!("Removed {} from firm {firm}", kind.label()), |s| ops::remove_module(s, firm, kind));
                }
            });
        }
        if ops::bank_rates(&self.state, firm).is_some() {
            ui.separator();
            ui.label("Bank rates (daily) and reserve ratio:");
            ui.horizontal(|ui| {
                ui.label("deposit");
                drag(ui, &mut self.editor.bank[0]);
                ui.label("loan");
                drag(ui, &mut self.editor.bank[1]);
                ui.label("reserve");
                drag(ui, &mut self.editor.bank[2]);
                if ui.button("Apply bank").clicked() {
                    let [d, l, r] = self.editor.bank;
                    self.apply_sandbox_edit(&format!("Updated bank of firm {firm}"), |s| ops::set_bank_rates(s, firm, d, l, r));
                }
            });
        }
    }

    fn editor_laws(&mut self, ui: &mut egui::Ui) {
        let nations: Vec<Actor> = self.state.actors.nations.keys().map(|id| Actor::Nation(*id)).collect();
        ui.horizontal(|ui| {
            ui.label("Nation:");
            let mut pick = self.editor.nation.map(Actor::Nation);
            self.pick_actor(ui, "ed_nation", &mut pick, &nations);
            if let Some(Actor::Nation(n)) = pick {
                if self.editor.nation != Some(n) {
                    self.editor.nation = Some(n);
                    if let Some(nat) = self.state.actors.nations.get(&n) {
                        self.editor.legitimacy = nat.legitimacy;
                        self.editor.authority = nat.authority;
                        self.editor.foreign_debt = nat.foreign_debt;
                        self.editor.foreign_rate = nat.foreign_rate;
                    }
                }
            }
        });
        let Some(nation) = self.editor.nation else {
            ui.label("No nation yet. One is founded on the first turn.");
            return;
        };
        ui.horizontal(|ui| {
            ui.label("legitimacy");
            drag(ui, &mut self.editor.legitimacy);
            ui.label("authority");
            drag(ui, &mut self.editor.authority);
        });
        ui.horizontal(|ui| {
            ui.label("foreign debt");
            drag(ui, &mut self.editor.foreign_debt);
            ui.label("foreign rate");
            drag(ui, &mut self.editor.foreign_rate);
            if ui.button("Apply nation").clicked() {
                let (l, a, d, r) = (self.editor.legitimacy, self.editor.authority, self.editor.foreign_debt, self.editor.foreign_rate);
                self.apply_sandbox_edit(&format!("Updated nation {nation}"), |s| {
                    let n = s.actors.nations.get_mut(&nation).ok_or("nation is not here".to_string())?;
                    if ![l, a, d, r].iter().all(|v| v.is_finite()) {
                        return Err("values must be numbers".into());
                    }
                    n.legitimacy = l;
                    n.authority = a;
                    n.foreign_debt = d.max(0.0);
                    n.foreign_rate = r.max(0.0);
                    Ok(())
                });
            }
        });
        ui.separator();
        ui.label("Laws:");
        let laws: Vec<(usize, String, Option<f64>)> = self.state.actors.nations.get(&nation).map(|n| {
            n.modules.iter().enumerate().map(|(i, m)| (i, format!("{m:?}"), ops::law_rate(m))).collect()
        }).unwrap_or_default();
        if self.editor.law_rates.len() != laws.len() {
            self.editor.law_rates = laws.iter().map(|l| l.2.unwrap_or(0.0)).collect();
        }
        for (i, text, rate) in laws {
            ui.horizontal(|ui| {
                let short: String = text.chars().take(90).collect();
                ui.label(short);
                if rate.is_some() {
                    drag(ui, &mut self.editor.law_rates[i]);
                    if ui.button("Set rate").clicked() {
                        let r = self.editor.law_rates[i];
                        self.apply_sandbox_edit(&format!("Set nation {nation} law #{i} rate to {r}"), |s| ops::set_law_rate(s, nation, i, r));
                    }
                }
            });
        }
        ui.separator();
        ui.label("Charters:");
        let actors: Vec<Actor> = self.all_actors().into_iter().filter(|a| !matches!(a, Actor::Pop(_))).collect();
        ui.horizontal(|ui| {
            ui.label("Holder:");
            let mut h = self.editor.charter_holder;
            self.pick_actor(ui, "ed_charter_holder", &mut h, &actors);
            self.editor.charter_holder = h;
            ui.label("Good:");
            let mut g = self.editor.charter_good;
            self.good_picker(ui, "ed_charter_good", &mut g);
            self.editor.charter_good = g;
        });
        if let Some(holder) = self.editor.charter_holder {
            let good = self.editor.charter_good;
            ui.horizontal(|ui| {
                if ui.button("Grant charter").clicked() {
                    self.apply_sandbox_edit(&format!("Granted {} a charter on good {good}", actor_text(holder)), |s| ops::grant_charter(s, nation, holder, good, false));
                }
                if ui.button("Grant monopoly").clicked() {
                    self.apply_sandbox_edit(&format!("Granted {} a monopoly on good {good}", actor_text(holder)), |s| ops::grant_charter(s, nation, holder, good, true));
                }
                if ui.button("Revoke").clicked() {
                    self.apply_sandbox_edit(&format!("Revoked {} charter on good {good}", actor_text(holder)), |s| ops::revoke_charter(s, nation, holder, good));
                }
            });
        }
    }

    fn editor_relations(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!("market trust: {:.3}", self.state.market.relations.market_trust));
            ui.add(egui::Slider::new(&mut self.editor.trust, -1.0..=1.0).text("new"));
            if ui.button("Apply trust").clicked() {
                let t = self.editor.trust;
                self.apply_sandbox_edit(&format!("Set market trust to {t:.3}"), |s| {
                    ops::set_market_trust(s, t);
                    Ok(())
                });
            }
        });
        let actors = self.all_actors();
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Actor:");
            let mut a = self.editor.rep_actor;
            self.pick_actor(ui, "ed_rep", &mut a, &actors);
            self.editor.rep_actor = a;
        });
        ui.horizontal(|ui| {
            ui.label("local");
            drag(ui, &mut self.editor.local_rep);
            ui.label("foreign");
            drag(ui, &mut self.editor.foreign_rep);
            if let Some(actor) = self.editor.rep_actor {
                if ui.button("Apply reputation").clicked() {
                    let (l, f) = (self.editor.local_rep, self.editor.foreign_rep);
                    self.apply_sandbox_edit(&format!("Updated {} reputation", actor_text(actor)), |s| {
                        ops::set_reputation(s, actor, Some(l), Some(f));
                        Ok(())
                    });
                }
            }
        });
        ui.separator();
        let nonpop: Vec<Actor> = actors.into_iter().filter(|a| !matches!(a, Actor::Pop(_))).collect();
        ui.horizontal(|ui| {
            ui.label("From:");
            let mut a = self.editor.rel_from;
            self.pick_actor(ui, "ed_rel_from", &mut a, &nonpop);
            self.editor.rel_from = a;
            ui.label("To:");
            let mut b = self.editor.rel_to;
            self.pick_actor(ui, "ed_rel_to", &mut b, &nonpop);
            self.editor.rel_to = b;
            drag(ui, &mut self.editor.rel_value);
        });
        if let (Some(from), Some(to)) = (self.editor.rel_from, self.editor.rel_to) {
            if ui.button("Set relation").clicked() {
                let v = self.editor.rel_value;
                self.apply_sandbox_edit(&format!("Set relation {} -> {} to {v}", actor_text(from), actor_text(to)), |s| ops::set_relation(s, from, to, v));
            }
        }
        ui.separator();
        for ((from, to), v) in self.state.market.relations.relations.iter().take(40) {
            ui.label(format!("  {} -> {}: {v:.3}", actor_text(*from), actor_text(*to)));
        }
    }

    fn editor_config(&mut self, ui: &mut egui::Ui) {
        ui.label("Live config knobs. Scenario export writes the live config.");
        let c = &mut self.state.factuals.config;
        let mut edits: Vec<String> = Vec::new();
        ui.horizontal(|ui| {
            ui.label("pop.starting_coin_days");
            if ui.add(egui::DragValue::new(&mut c.pop.starting_coin_days).speed(0.5)).changed() {
                edits.push("pop.starting_coin_days".into());
            }
        });
        ui.horizontal(|ui| {
            ui.label("deal.enabled");
            if ui.checkbox(&mut c.deal.enabled, "").changed() {
                edits.push("deal.enabled".into());
            }
        });
        ui.horizontal(|ui| {
            ui.label("firm.stock_offer_share");
            if ui.add(egui::Slider::new(&mut c.firm.stock_offer_share, 0.0..=1.0)).changed() {
                edits.push("firm.stock_offer_share".into());
            }
        });
        if !edits.is_empty() {
            let was = self.playing;
            let name = edits.join(", ");
            self.apply_sandbox_edit(&format!("Updated config {name}"), |_| Ok(()));
            let _ = was;
        }
    }
}
