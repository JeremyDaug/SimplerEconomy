//! Canvas entities: spawning, syncing, action stepping, and chart selection.

use super::*;

impl Visualizer {
    /// # Consume Events
    ///
    /// Plays the turn's events on screen and queues action-step steps.
    ///
    /// Trades merge by buyer, seller and good, summing their money, so a
    /// pair that trades several goods keeps one step per good. Buyer and
    /// seller are keyed with their firm flags because pop and firm ids overlap.
    pub(super) fn consume_events(&mut self, events: Vec<SimEvent>) {
        let mut grouped: Vec<SimEvent> = Vec::new();
        let mut trade_at: HashMap<(usize, bool, usize, bool, usize), usize> = HashMap::new();
        for ev in events {
            if let SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, good, money } = &ev {
                let key = (*buyer, *buyer_firm, *seller, *seller_firm, *good);
                if let Some(&at) = trade_at.get(&key) {
                    if let SimEvent::Trade { money: total, .. } = &mut grouped[at] {
                        *total += *money;
                    }
                    continue;
                }
                trade_at.insert(key, grouped.len());
            }
            grouped.push(ev);
        }
        let day = self.state.turn;
        for ev in &grouped {
            if let SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, .. } = ev {
                let a = if *buyer_firm { ActorKey::Firm(*buyer) } else { ActorKey::Pop(*buyer) };
                let b = if *seller_firm { ActorKey::Firm(*seller) } else { ActorKey::Pop(*seller) };
                self.note_trade_link(a, b);
            }
        }
        for ev in &grouped {
            match ev {
                SimEvent::Split { parent, child } => {
                    if self.state.actors.pops.contains_key(child) {
                        self.spawn_from(ActorKey::Pop(*parent), ActorKey::Pop(*child), false);
                    }
                }
                SimEvent::FoundFirm { pop, firm } => {
                    if self.state.actors.firms.contains_key(firm) {
                        self.spawn_from(ActorKey::Pop(*pop), ActorKey::Firm(*firm), true);
                    }
                }
                SimEvent::DiePop { id } => self.mark_dying(ActorKey::Pop(*id)),
                SimEvent::DieFirm { id } => self.mark_dying(ActorKey::Firm(*id)),
                _ => {}
            }
            if matches!(ev, SimEvent::Split { .. } | SimEvent::FoundFirm { .. } | SimEvent::DiePop { .. } | SimEvent::DieFirm { .. }) {
                self.action_done.push((day, ev.clone()));
            }
        }
        if self.action_mode {
            self.action_queue.extend(grouped.into_iter().filter(|e| matches!(e, SimEvent::Trade { .. } | SimEvent::Migration { .. } | SimEvent::Dividend { .. })).map(|e| (day, e)));
        }
        self.trim_done();
        // firms that flipped dead
        let dead_firms: Vec<usize> = self.state.actors.firms.iter().filter(|(_, f)| f.dead).map(|(id, _)| *id).collect();
        for id in dead_firms {
            self.mark_dying(ActorKey::Firm(id));
        }
        self.sync_entities();
    }

    pub(super) fn sync_entities(&mut self) {
        let pop_ids: Vec<usize> = self.state.actors.pops.keys().copied().collect();
        for id in pop_ids {
            let key = ActorKey::Pop(id);
            if !self.entities.contains_key(&key) {
                self.spawn_from(ActorKey::Pop(id), key, false);
            }
        }
        let firm_ids: Vec<usize> = self.state.actors.firms.iter()
            .filter(|(_, f)| !f.dead)
            .map(|(id, _)| *id)
            .collect();
        for id in firm_ids {
            let key = ActorKey::Firm(id);
            if !self.entities.contains_key(&key) {
                // Appear beside the owner pop. Without one, the spawn point is the view default.
                let parent = self.owner_pop_of(id).unwrap_or(usize::MAX);
                self.spawn_from(ActorKey::Pop(parent), key, true);
            }
        }
        self.sync_landmarks();
        self.entities.retain(|key, ent| {
            if ent.dying.is_some() { return true; }
            match key {
                ActorKey::Pop(id) => self.state.actors.pops.contains_key(id),
                ActorKey::Firm(id) => self.state.actors.firms.get(id).is_some_and(|f| !f.dead),
                ActorKey::Nation(id) => self.state.actors.nations.contains_key(id),
                ActorKey::Institution(id) => self.state.actors.institutions.contains_key(id),
                ActorKey::Foreign => true,
            }
        });
    }

    /// # Owner Pop Of
    ///
    /// The first pop, by id, that holds shares of firm `firm`.
    pub(super) fn owner_pop_of(&self, firm: usize) -> Option<usize> {
        let mut ids: Vec<usize> = self.state.actors.pops.keys().copied().collect();
        ids.sort_unstable();
        ids.into_iter().find(|&id| {
            self.state.market.ownership_of(OwnershipSubject::Firm(firm), Actor::Pop(id)) > 0.0
        })
    }

    pub(super) fn spawn_from(&mut self, parent: ActorKey, child: ActorKey, firm: bool) {
        let origin = self.entities.get(&parent).map(|e| e.pos).unwrap_or(egui::pos2(400.0, 300.0));
        self.entities.entry(child).or_insert(Entity {
            pos: origin,
            angle: 0.0,
            radius: if firm { 0.0 } else { 30.0 },
            vel: egui::vec2(60.0, 0.0),
            force: egui::Vec2::ZERO,
            force_timer: 2.0,
            dragging: false,
            owns: None,
            dying: None,
            firm,
        });
        self.seed_actor(child);
        if let Some(p) = self.entities.get_mut(&parent) {
            p.vel += egui::vec2(-40.0, 0.0);
        }
        self.anims.push(Anim { kind: AnimKind::Birth { parent, child }, life: 1.4 });
    }

    pub(super) fn seed_actor(&mut self, key: ActorKey) {
        let day = self.state.turn;
        match key {
            ActorKey::Pop(id) => {
                if self.pop_history.contains_key(&id) { return; }
                let Some(pop) = self.state.actors.pops.get(&id) else { return; };
                self.pop_history.entry(id).or_default().push_back(PopDay {
                    day,
                    income: 0.0,
                    expenses: 0.0,
                    savings: savings_value(&self.state, pop), coin: pop_coin(&self.state, pop), assets: pop_assets(&self.state, pop),
                    size: pop.demographics.household.count,
                    growth: 0.0,
                    migration: 0.0,
                    subsistence_pct: pop.subsistence_rate,
                    subsistence_income: 0.0,
                    craft_pct: 0.0,
                    labor_pct: 0.0,
                    sol: 0.0,
                    basic: 0.0,
                    common: 0.0,
                    luxury: 0.0,
                });
            }
            ActorKey::Firm(id) => {
                if self.firm_history.contains_key(&id) { return; }
                let Some(firm) = self.state.actors.firms.get(&id) else { return; };
                self.firm_history.entry(id).or_default().push_back(FirmDay {
                    day,
                    income: 0.0,
                    expenses: 0.0,
                    savings: firm_wealth(&self.state, firm), coin: firm_coin(&self.state, firm), assets: firm_assets(&self.state, firm),
                    reserve_rate: firm.last_reserve_rate,
                    profits: 0.0,
                });
            }
            _ => {}
        }
    }

    pub(super) fn mark_dying(&mut self, key: ActorKey) {
        if let Some(ent) = self.entities.get_mut(&key) {
            if ent.dying.is_none() {
                ent.dying = Some(1.2);
            }
        }
    }

    pub(super) fn play_action(&mut self) {
        if self.action_queue.is_empty() {
            self.advance();
        }
        self.step_action();
    }

    pub(super) fn trim_done(&mut self) {
        let cutoff = self.state.turn.saturating_sub(10);
        self.action_done.retain(|(day, _)| *day >= cutoff);
    }

    pub(super) fn step_action(&mut self) {
        if let Some((day, ev)) = self.action_queue.first().cloned() {
            self.action_queue.remove(0);
            match &ev {
                SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, .. } => {
                    let a = if *buyer_firm { ActorKey::Firm(*buyer) } else { ActorKey::Pop(*buyer) };
                    let b = if *seller_firm { ActorKey::Firm(*seller) } else { ActorKey::Pop(*seller) };
                    self.tug(a, b, true);
                }
                SimEvent::Dividend { firm, pop, .. } => self.tug(ActorKey::Firm(*firm), ActorKey::Pop(*pop), true),
                SimEvent::Migration { from, to, .. } => self.tug(ActorKey::Pop(*from), ActorKey::Pop(*to), false),
                _ => {}
            }
            self.action_done.push((day, ev));
            self.trim_done();
        }
    }

    pub(super) fn tug(&mut self, a: ActorKey, b: ActorKey, money: bool) {
        let pa = self.entities.get(&a).map(|e| e.pos);
        let pb = self.entities.get(&b).map(|e| e.pos);
        let (Some(pa), Some(pb)) = (pa, pb) else {
            // still nudge whichever side we have
            if let Some(ea) = self.entities.get_mut(&a) {
                ea.vel += egui::vec2(12.0, 0.0);
            }
            if let Some(eb) = self.entities.get_mut(&b) {
                eb.vel += egui::vec2(-12.0, 0.0);
            }
            return;
        };
        let toward = pb - pa;
        let len = toward.length().max(1.0);
        let dir = toward / len;
        let scale = (len / 180.0).clamp(0.6, 2.4);
        let step = 22.0 * scale;
        let bias = egui::vec2(14.0 * scale.min(1.4), 0.0);
        // buyer (a) steps toward seller and a bit right
        if let Some(ea) = self.entities.get_mut(&a) {
            let kick = dir * step + bias;
            if ea.firm { ea.pos += kick; } else { ea.vel += kick * 3.0; }
        }
        // seller (b) steps toward buyer and a bit left
        if let Some(eb) = self.entities.get_mut(&b) {
            let kick = -dir * step - bias;
            if eb.firm { eb.pos += kick; } else { eb.vel += kick * 3.0; }
        }
        self.anims.push(Anim { kind: AnimKind::Tug { a, b, money }, life: 1.2 });
    }

    pub(super) fn refresh_ownership(&mut self) {
        let firm_ids: Vec<usize> = self.state.actors.firms.keys().copied().collect();
        for (key, ent) in self.entities.iter_mut() {
            if let ActorKey::Pop(id) = *key {
                ent.owns = firm_ids.iter().find(|&&fid| {
                    self.state.market.ownership_of(OwnershipSubject::Firm(fid), Actor::Pop(id)) > 0.0
                }).copied();
            }
        }
    }

    pub(super) fn popup_open_for(&self, key: ActorKey) -> bool {
        let id = key.id();
        let is_firm = key.is_firm();
        self.popups.iter().any(|p| match p {
            Popup::Actor(pid, firm) => *pid == id && *firm == is_firm,
            Popup::Inventory(pid, firm) => *pid == id && *firm == is_firm,
            Popup::PopDetails(pid) => !is_firm && *pid == id,
            Popup::FirmDetails(pid) => is_firm && *pid == id,
            Popup::OwnerLink(pop, firm) => (!is_firm && *pop == id) || (is_firm && *firm == id),
            Popup::Landmark(k) => *k == key,
            Popup::GoodDetail(_) => false,
        })
    }

    pub(super) fn close_top_popup(&mut self) {
        self.popups.pop();
    }

    pub(super) fn tag_hidden(&self, id: usize) -> bool {
        let Some(good) = self.state.factuals.goods.get(&id) else { return false; };
        good.tags.iter().any(|t| self.tag_hide.contains(&tag_name(t)))
    }

    pub(super) fn handle_chart(&mut self, action: Option<ChartAction>) {
        match action {
            Some(ChartAction::Select(id)) => self.selected_good = Some(id),
            Some(ChartAction::Hide(id)) => {
                self.hidden_goods.insert(id);
                if self.selected_good == Some(id) {
                    self.selected_good = None;
                }
            }
            None => {}
        }
    }

    pub(super) fn hide_actor(&mut self, action: Option<ChartAction>) {
        match action {
            Some(ChartAction::Hide(id)) => {
                if self.actor_tab == 0 {
                    self.hidden_pops.insert(id);
                } else {
                    self.hidden_firms.insert(id);
                }
            }
            Some(ChartAction::Select(id)) => {
                self.selected_actor = Some((id, self.actor_tab == 1));
            }
            None => {}
        }
    }
}
