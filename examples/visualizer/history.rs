//! Per-turn history recording, advancing, and Reset.

use super::*;

impl Visualizer {
    /// # Seed Life Sets
    ///
    /// Takes the pops and live firms at load as the previous turn's actors.
    ///
    /// Turn 1 is the first turn recorded, so without this every starting
    /// actor would log as founded on it.
    pub(super) fn seed_life_sets(&mut self) {
        self.prev_pops = self.state.actors.pops.keys().copied().collect();
        self.prev_firms = self.live_firm_ids();
    }

    /// # Live Firm Ids
    ///
    /// Ids of the firms that are not flagged dead.
    ///
    /// A dead firm stays in `actors.firms`, so presence alone is not life.
    pub(super) fn live_firm_ids(&self) -> HashSet<usize> {
        self.state.actors.firms.iter()
            .filter(|(_, f)| !f.dead)
            .map(|(id, _)| *id)
            .collect()
    }

    /// # Reset
    ///
    /// Reloads the scenario at turn 0.
    ///
    /// The simulation, the actors on screen, every history and every popup
    /// start over. Window layout, speed, chart sizes, sort order and the
    /// goods and tags the user hid carry over.
    pub(super) fn reset(&mut self) {
        let mut fresh = Visualizer::new();
        fresh.speed = self.speed;
        fresh.charts = std::mem::take(&mut self.charts);
        fresh.hidden_goods = std::mem::take(&mut self.hidden_goods);
        fresh.goods_search = std::mem::take(&mut self.goods_search);
        fresh.show_goods = self.show_goods;
        fresh.show_actors = self.show_actors;
        fresh.show_institutions = self.show_institutions;
        fresh.show_government = self.show_government;
        fresh.institutions_detached = self.institutions_detached;
        fresh.government_detached = self.government_detached;
        fresh.actors_detached = self.actors_detached;
        fresh.goods_detached = self.goods_detached;
        fresh.actor_tab = self.actor_tab;
        fresh.goods_tab = self.goods_tab;
        fresh.actor_sort = self.actor_sort;
        fresh.actor_sort_asc = self.actor_sort_asc;
        fresh.hide_dead = self.hide_dead;
        fresh.floated = std::mem::take(&mut self.floated);
        fresh.sort_col = self.sort_col;
        fresh.sort_asc = self.sort_asc;
        fresh.chart_scale = self.chart_scale;
        fresh.section_size = std::mem::take(&mut self.section_size);
        fresh.tag_hide = std::mem::take(&mut self.tag_hide);
        fresh.action_mode = self.action_mode;
        fresh.zoom = self.zoom;
        *self = fresh;
    }

    /// # Swap State
    ///
    /// Puts `state` in place of the current world, paused, and starts the
    /// canvas entities, landmarks, histories and popups over. Window layout,
    /// speed, chart sizes and hidden goods carry over.
    pub(super) fn swap_state(&mut self, state: PlayState) {
        let scenario = std::mem::replace(&mut self.scenario, crate::scenario_ui::ScenarioUi::new(PathBuf::new(), PathBuf::new()));
        let explicit = self.explicit_config;
        let mut fresh = Visualizer::from_state(state);
        fresh.scenario = scenario;
        fresh.explicit_config = explicit;
        fresh.speed = self.speed;
        fresh.charts = std::mem::take(&mut self.charts);
        fresh.hidden_goods = std::mem::take(&mut self.hidden_goods);
        fresh.goods_search = std::mem::take(&mut self.goods_search);
        fresh.show_goods = self.show_goods;
        fresh.show_actors = self.show_actors;
        fresh.show_institutions = self.show_institutions;
        fresh.show_government = self.show_government;
        fresh.institutions_detached = self.institutions_detached;
        fresh.government_detached = self.government_detached;
        fresh.actors_detached = self.actors_detached;
        fresh.goods_detached = self.goods_detached;
        fresh.actor_tab = self.actor_tab;
        fresh.goods_tab = self.goods_tab;
        fresh.actor_sort = self.actor_sort;
        fresh.actor_sort_asc = self.actor_sort_asc;
        fresh.hide_dead = self.hide_dead;
        fresh.floated = std::mem::take(&mut self.floated);
        fresh.sort_col = self.sort_col;
        fresh.sort_asc = self.sort_asc;
        fresh.chart_scale = self.chart_scale;
        fresh.section_size = std::mem::take(&mut self.section_size);
        fresh.tag_hide = std::mem::take(&mut self.tag_hide);
        fresh.action_mode = self.action_mode;
        fresh.zoom = self.zoom;
        fresh.playing = false;
        *self = fresh;
    }

    pub(super) fn advance(&mut self) {
        self.state.advance_turn();
        let rel = &self.state.market.relations;
        self.trust_history.push_back((self.state.turn, rel.market_trust, rel.market_trust_signal()));
        while self.trust_history.len() > 250 {
            self.trust_history.pop_front();
        }
        let events = std::mem::take(&mut *self.state.market.events.lock().unwrap());
        self.refresh_ownership();
        self.record_history();
        self.record_actors(&events);
        if self.viz_on {
            self.consume_events(events);
        }
    }

    /// # Record Actors
    ///
    /// Logs foundings and deaths, then adds one day to each pop and firm record.
    ///
    /// A pop or firm that is new this turn starts a fresh history, since its
    /// id may be one an earlier actor held. One that left is logged as died
    /// once. A `DiePop` event for an id that is also present means the id was
    /// reused the same turn, so both the death and the founding are logged.
    /// A firm counts as present while it is not flagged dead. Growth comes from
    /// `records.growth_households` and migration from the turn's
    /// `Migration` events, so splits and merges do not show up as either.
    pub(super) fn record_actors(&mut self, events: &[SimEvent]) {
        self.record_coin_flows(events);
        let day = self.state.turn;
        // Institution and nation budgets.
        for (&id, inst) in &self.state.actors.institutions {
            let day_rec = &inst.last_day;
            let rec = InstDay {
                day,
                income: day_rec.tithe + day_rec.charity_income,
                expenses: day_rec.wages + day_rec.poor_gifts + day_rec.festival,
            };
            let hist = self.inst_history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS { hist.pop_front(); }
        }
        for (&id, nation) in &self.state.actors.nations {
            let rec = NationHist {
                day,
                income: nation.last_day.income(),
                expenses: nation.last_day.expenses(),
            };
            let hist = self.nation_history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS { hist.pop_front(); }
        }
        let pop_ids: HashSet<usize> = self.state.actors.pops.keys().copied().collect();
        let firm_ids = self.live_firm_ids();
        let reborn_pops: HashSet<usize> = events.iter().filter_map(|e| match e {
            SimEvent::DiePop { id } if pop_ids.contains(id) && self.prev_pops.contains(id) => Some(*id),
            _ => None,
        }).collect();
        let reborn_firms: HashSet<usize> = events.iter().filter_map(|e| match e {
            SimEvent::DieFirm { id } if firm_ids.contains(id) && self.prev_firms.contains(id) => Some(*id),
            _ => None,
        }).collect();
        let mut gone_pops: Vec<usize> = self.prev_pops.difference(&pop_ids).chain(reborn_pops.iter()).copied().collect();
        let mut new_pops: Vec<usize> = pop_ids.difference(&self.prev_pops).chain(reborn_pops.iter()).copied().collect();
        let mut gone_firms: Vec<usize> = self.prev_firms.difference(&firm_ids).chain(reborn_firms.iter()).copied().collect();
        let mut new_firms: Vec<usize> = firm_ids.difference(&self.prev_firms).chain(reborn_firms.iter()).copied().collect();
        for list in [&mut gone_pops, &mut new_pops, &mut gone_firms, &mut new_firms] {
            list.sort_unstable();
        }
        for id in &gone_pops {
            self.life_events.push(LifeEvent { day, id: *id, kind: "died", actor: "pop" });
        }
        // Drop history for pops dead longer than the chart window.
        let window = day.saturating_sub(HISTORY_DAYS as u64);
        self.pop_history.retain(|id, hist| {
            self.state.actors.pops.contains_key(id)
                || hist.back().is_some_and(|d| d.day >= window)
        });
        for id in gone_firms {
            self.life_events.push(LifeEvent { day, id, kind: "died", actor: "firm" });
        }
        for id in new_pops {
            self.life_events.push(LifeEvent { day, id, kind: "founded", actor: "pop" });
            self.pop_history.remove(&id);
        }
        for id in new_firms {
            self.life_events.push(LifeEvent { day, id, kind: "founded", actor: "firm" });
            self.firm_history.remove(&id);
        }
        self.prev_pops = pop_ids;
        self.prev_firms = firm_ids;

        // Net households each pop took in or sent out through migration
        let mut moved: HashMap<usize, f64> = HashMap::new();
        for ev in events {
            if let SimEvent::Migration { from, to, households } = ev {
                *moved.entry(*from).or_default() -= *households;
                *moved.entry(*to).or_default() += *households;
            }
        }

        let mut sub_value = 0.0;
        let mut sub_hours = 0.0;
        for (&id, pop) in &self.state.actors.pops {
            let size = pop.demographics.household.count;
            let growth = pop.records.growth_households;
            let migration = moved.get(&id).copied().unwrap_or(0.0);
            let mut income = pop.records.owner_pay;
            let mut expenses = 0.0;
            let mut sub_income = 0.0;
            for (&good, &units) in &pop.last_consumed {
                if good == TIME { continue; }
                expenses += units * market_price(Some(&self.state.market), good);
            }
            for (&good, &units) in &pop.last_spent {
                if good == TIME { continue; }
                expenses += units * market_price(Some(&self.state.market), good);
            }
            for (&good, &units) in &pop.last_subsisted {
                if good == TIME { continue; }
                let price = market_price(Some(&self.state.market), good);
                sub_income += units * price;
            }
            for (&good, row) in &pop.property {
                if good == TIME { continue; }
                income += row.sold * market_price(Some(&self.state.market), good);
            }
            let hours = pop.subsistence_rate * 16.0 * size.max(0.0);
            sub_value += sub_income;
            sub_hours += hours;
            let mut craft = 0.0;
            let mut labor = 0.0;
            for line in &pop.job.lines {
                if let Some(proc) = self.state.factuals.processes.get(&line.process) {
                    if proc.is_labor() {
                        labor += line.completed;
                    } else if proc.is_craft() {
                        craft += line.completed;
                    }
                }
            }
            let work = craft + labor;
            let rest = (1.0 - pop.subsistence_rate).max(0.0);
            let craft_pct = if work > 0.0 { rest * craft / work } else { 0.0 };
            let labor_pct = if work > 0.0 { rest * labor / work } else { 0.0 };
            let (basic, common, luxury) = tier_fills(pop);
            let rec = PopDay {
                day,
                income,
                expenses,
                savings: savings_value(&self.state, pop), coin: pop_coin(&self.state, pop), assets: pop_assets(&self.state, pop),
                size,
                growth,
                migration,
                subsistence_pct: pop.subsistence_rate,
                subsistence_income: sub_income,
                craft_pct,
                labor_pct,
                sol: basic + common + luxury,
                basic,
                common,
                luxury,
            };
            let hist = self.pop_history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS {
                hist.pop_front();
            }
        }
        // Synthetic subsistence wage: value produced per hour of subsistence
        let sub_wage = if sub_hours > 0.0 { sub_value / sub_hours } else { 0.0 };
        let sub_id = SUBSISTENCE_SERIES;
        let sub_rec = GoodDay {
            day,
            price: sub_wage,
            supply: sub_hours,
            demand: 0.0,
            trade: sub_value,
            pop_supply: sub_hours,
            firm_supply: 0.0,
            pop_demand: 0.0,
            firm_demand: 0.0,
        };
        let hist = self.history.entry(sub_id).or_default();
        hist.push_back(sub_rec);
        while hist.len() > HISTORY_DAYS {
            hist.pop_front();
        }
        for (&id, firm) in &self.state.actors.firms {
            let income = firm.budget.sold_value;
            let expenses = firm.budget.input_cost + firm.budget.wage + firm.budget.rot_cost + firm.budget.depreciation;
            let rec = FirmDay {
                day,
                income,
                expenses,
                savings: firm_wealth(&self.state, firm), coin: firm_coin(&self.state, firm), assets: firm_assets(&self.state, firm),
                reserve_rate: firm.last_reserve_rate,
                profits: income - expenses,
            };
            let hist = self.firm_history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS {
                hist.pop_front();
            }
            // Per-line budget.
            for line in firm.production_lines() {
                if let Some(proc) = self.state.factuals.get_process(line.process) {
                    let mut rev = 0.0;
                    let mut cost = 0.0;
                    for output in &proc.outputs {
                        let sold = firm.property.get(&output.good).map(|r| r.sold).unwrap_or(0.0);
                        rev += sold * self.state.market.price(output.good);
                    }
                    for input in &proc.inputs {
                        if input.good == 0 { continue; }
                        let bought = firm.day_bought.get(&input.good).copied().unwrap_or(0.0);
                        cost += bought * self.state.market.price(input.good);
                    }
                    let hist = self.line_history.entry((id, line.process)).or_default();
                    hist.push_back((day, rev, cost));
                    while hist.len() > HISTORY_DAYS { hist.pop_front(); }
                }
            }
        }
    }

    pub(super) fn record_history(&mut self) {
        let day = self.state.turn;
        // Skip day 0. The initial state spikes and distorts the charts.
        if day == 0 {
            return;
        }
        let mut ids: Vec<usize> = self.state.market.goods.keys().copied().collect();
        for id in self.state.market.amv.keys() {
            if !ids.contains(id) {
                ids.push(*id);
            }
        }
        ids.sort_unstable();
        for id in ids {
            let row = self.state.market.goods.get(&id);
            let rec = GoodDay {
                day,
                price: self.state.market.price(id),
                supply: row.map(|r| r.offered).unwrap_or(0.0),
                demand: row.map(|r| r.sought).unwrap_or(0.0),
                trade: row.map(|r| r.volume).unwrap_or(0.0),
                pop_supply: row.map(|r| r.pop_offered).unwrap_or(0.0),
                firm_supply: row.map(|r| r.firm_offered).unwrap_or(0.0),
                pop_demand: row.map(|r| r.pop_sought).unwrap_or(0.0),
                firm_demand: row.map(|r| r.firm_sought).unwrap_or(0.0),
            };
            let hist = self.history.entry(id).or_default();
            hist.push_back(rec);
            while hist.len() > HISTORY_DAYS {
                hist.pop_front();
            }
        }
        let mut agg = AggDay { day, ..AggDay::default() };
        for (id, row) in &self.state.market.goods {
            let amv = self.state.market.amv.get(id).copied().unwrap_or(1.0).abs();
            agg.pop_offers += row.pop_offered * amv;
            agg.firm_offers += row.firm_offered * amv;
            agg.pop_demand += row.pop_sought * amv;
            agg.firm_demand += row.firm_sought * amv;
            agg.pop_buys += row.pop_bought * amv;
            agg.firm_buys += row.firm_bought * amv;
            agg.pop_sells += row.pop_sold * amv;
            agg.firm_sells += row.firm_sold * amv;
            agg.pop_produced += row.pop_production * amv;
            agg.firm_produced += row.firm_production * amv;
            agg.pop_consumed += (row.pop_consumption + row.pop_decayed) * amv;
            agg.firm_consumed += (row.firm_consumption + row.firm_decayed) * amv;
        }
        self.agg_history.push_back(agg);
        while self.agg_history.len() > HISTORY_DAYS {
            self.agg_history.pop_front();
        }
        self.record_coin(day);
    }

    /// # Record Coin Flows
    ///
    /// Sums the coin each actor received and paid in the turn's trade events,
    /// and the part of its change in coin that trades do not explain.
    ///
    /// Every trade event is a payment in the principal currency, so a
    /// seller's sum is its sales and a buyer's sum is its spending. The rest
    /// of the change is owner pay and dividends, minted coin and capital.
    /// A market with no principal records nothing.
    pub(super) fn record_coin_flows(&mut self, events: &[SimEvent]) {
        let Some(currency) = self.state.market.principal() else {
            return;
        };
        let mut flow: HashMap<(bool, usize), CoinFlow> = HashMap::new();
        for ev in events {
            if let SimEvent::Trade { buyer, buyer_firm, seller, seller_firm, good, money } = ev {
                if *good != currency {
                    continue;
                }
                flow.entry((*seller_firm, *seller)).or_default().sales_in += *money;
                flow.entry((*buyer_firm, *buyer)).or_default().spent += *money;
            }
        }
        let mut now: HashMap<(bool, usize), f64> = HashMap::new();
        for (&id, pop) in &self.state.actors.pops {
            now.insert((false, id), pop.holding(currency));
        }
        for (&id, firm) in &self.state.actors.firms {
            now.insert((true, id), firm.holding(currency));
        }
        for (key, held) in &now {
            let entry = flow.entry(*key).or_default();
            if let Some(before) = self.last_coin.get(key) {
                entry.other_net = (held - before) - entry.sales_in + entry.spent;
            }
        }
        self.coin_flow = flow;
        self.last_coin = now;
    }

    /// # Record Coin
    ///
    /// Adds the principal currency's holdings by pops and firms for `day`,
    /// with that day's minted and removed coin from the ledger.
    ///
    /// A market with no principal records nothing. Removed coin is the
    /// ledger's destroyed, decayed, pruned and border-out sinks.
    pub(super) fn record_coin(&mut self, day: u64) {
        let Some(currency) = self.state.market.principal() else {
            return;
        };
        let pops: f64 = self.state.actors.pops.values().map(|p| p.holding(currency)).sum();
        let firms: f64 = self.state.actors.firms.values().map(|f| f.holding(currency)).sum();
        let institutions: f64 = self.state.actors.institutions.values().map(|i| i.holding(currency)).sum();
        let nations: f64 = self.state.actors.nations.values().map(|n| n.holding(currency)).sum();
        let flows = self.state.ledger.days.last()
            .filter(|d| d.turn == day)
            .and_then(|d| d.coins.get(&currency));
        let (minted, removed) = flows
            .map(|f| (f.minted, f.destroyed + f.decayed + f.pruned + f.border_out))
            .unwrap_or((0.0, 0.0));
        self.coin_history.push_back(CoinDay { day, pops, firms, institutions, nations, minted, removed });
        while self.coin_history.len() > HISTORY_DAYS {
            self.coin_history.pop_front();
        }
    }
}
