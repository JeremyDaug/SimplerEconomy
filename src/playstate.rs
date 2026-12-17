use std::collections::{BTreeMap, HashMap, HashSet};

use rand::rngs::StdRng;
use rand::Rng;
use rand::SeedableRng;

use crate::game::actors::Actors;
use crate::game::factuals::Factuals;
use crate::game::ledger::{CoinFlows, CoinLedger, LedgerDay};
use crate::game::firm::{inputs_obtainable, Firm, FirmPRow, LineEvent, LineEventKind, LineReason, ProductionLine};
use crate::game::good::TIME;
use crate::game::job::{Job, JobLine};
use crate::game::market::{CraftDeath, CraftDrop, FirmFounding, LaborSplit, Market, OwnerReinvestment, OwnershipSubject};
use crate::game::pop::{firm_purse, line_value, purchase_cost, Pop};
use crate::game::process::{InputType, Process, ProcessTag};
use crate::game::techtree::{TechState, TechUnlock};

/// Salt on [`Market::day_seed`] for the rng that splits a day's tech
/// experience, see [`PlayState::learn_by_experience`].
pub const TECH_SALT: u64 = 0x7EC4_0000_5EED;

/// Salt on [`Market::day_seed`] for the rng that draws religion changes,
/// see [`PlayState::drift_religions`].
pub const RELIGION_SALT: u64 = 0x5E11_6100_5EED;

/// Salt on [`Market::day_seed`] for the rng that splits the church's
/// research over the market's techs, see [`PlayState::institutions_day`].
pub const CHURCH_RESEARCH_SALT: u64 = 0xC407_2C40_5EED;

/// # Play State
///
/// This is the highest level of our game, overseeing a the state of the current game.
///
/// It stores all active data for one game. V1 has exactly one market.
#[derive(Debug)]
pub struct PlayState {
    pub factuals: Factuals, // Highly static, Arc or & for sharing/multithreading
    pub market: Market,     // The one market every pop and firm trades in
    pub actors: Actors,     // Active pops and firms
    pub ledger: CoinLedger, // Each day's coin sources, sinks, and transfers

    // Optional: turn metadata, game clock, etc.
    pub turn: u64,
    pub is_paused: bool,
    // ... any other global flags
}

impl PlayState {
    /// # Advance Turn
    ///
    /// Advances this game by one turn.
    ///
    /// Increments `turn` by 1 and anchors the market's prices to its
    /// principal currency with [`Market::anchor_prices`], which acts only
    /// once. On the first turn, [`Self::seed_starting_coin`],
    /// [`Self::seed_starting_land_use`] and [`Self::seed_starting_shares`]
    /// run next. Each bucket input slot then picks its current good and
    /// the day's split of its demand, see [`Factuals::pick_bucket_goods`].
    /// Then it runs these steps in order. Each step's method holds that
    /// step's effects.
    ///
    /// 1. Start of day.
    /// 2. Player action phase.
    /// 3. Apply player demographic changes and bonuses, then religion
    ///    changes, see [`Self::drift_religions`].
    /// 4. Market day.
    /// 5. Release holds.
    /// 6. Production, then the institutions' day, see
    ///    [`Self::institutions_day`], then research, learning by experience
    ///    and tech spread, see [`Self::convert_research`],
    ///    [`Self::learn_by_experience`] and [`Self::spread_tech`].
    /// 7. Consumption.
    /// 8. Sentiments.
    /// 9. Growth.
    /// 10. Decay.
    /// 11. Rescale.
    /// 12. Record keeping.
    /// 13. Planning, then labor splits and the merges they lead to.
    /// 14. Firm founding, then live firms adding lines, see
    ///     [`Self::add_firm_lines`].
    /// 15. Idle owners that lost their firms merge into a matching pop.
    ///
    /// The coin ledger opens before step 1 and closes after step 15, and
    /// the day is pushed onto [`Self::ledger`]. Debug builds check that
    /// each currency's day balances, and that every live firm has a holder,
    /// see [`Self::check_holders`].
    pub fn advance_turn(&mut self) {
        self.turn += 1;
        self.market.anchor_prices(&self.factuals);
        if self.turn == 1 {
            self.seed_starting_coin();
            self.seed_starting_land_use();
            self.seed_starting_shares();
        }
        self.factuals.pick_bucket_goods(&self.market, self.turn);
        let mut day = self.open_ledger_day();
        self.start_of_day();
        self.player_action_phase();
        self.apply_player_demographic_changes();
        self.drift_religions();
        self.market_day();
        self.release_holds();
        self.production();
        self.institutions_day(&mut day);
        self.convert_research();
        self.learn_by_experience();
        self.spread_tech();
        self.apply_tech_desires();
        self.consumption();
        self.sentiments();
        self.migrate();
        self.growth(&mut day);
        self.decay();
        self.rescale();
        self.record_keeping();
        self.planning(&mut day);
        self.found_firm();
        self.add_firm_lines();
        self.merge_idle_owners();
        #[cfg(debug_assertions)]
        self.check_holders();
        self.close_ledger_day(&mut day);
        for (good, flows) in &day.coins {
            debug_assert!(
                flows.balances(),
                "turn {} coin {good} is off by {}: {flows:?}",
                day.turn,
                flows.imbalance()
            );
        }
        self.ledger.days.push(day);
    }

    /// # Seed Starting Shares
    ///
    /// Mints the shares of every listed firm that has none yet.
    ///
    /// A firm whose share good is not in the factuals, and that has an
    /// owner on the market, gets its shares from
    /// [`crate::game::share::mint_for_firm`], the same path a founding
    /// takes: one share to its largest owner and the rest in its treasury.
    /// Each further owner takes one more share out of the treasury. A firm
    /// with no owner is left alone. Firms go in ascending id order.
    fn seed_starting_shares(&mut self) {
        let mut ids: Vec<usize> = self.market.firms.iter().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let share = crate::game::share::share_id(id);
            if self.factuals.goods.contains_key(&share) {
                continue;
            }
            let owners = self.market.owners_of(OwnershipSubject::Firm(id));
            let Some(&first) = owners.first() else {
                continue;
            };
            let (Some(firm), Some(owner)) = (self.actors.firms.get_mut(&id), self.actors.pops.get_mut(&first)) else {
                continue;
            };
            crate::game::share::mint_for_firm(&mut self.factuals, firm, owner);
            for &other in owners.iter().skip(1) {
                let (Some(firm), Some(pop)) = (self.actors.firms.get_mut(&id), self.actors.pops.get_mut(&other)) else {
                    continue;
                };
                let Some(treasury) = firm.property.get_mut(&share).filter(|row| row.quantity >= 1.0) else {
                    break;
                };
                treasury.quantity -= 1.0;
                firm.shares_outstanding += 1.0;
                let row = pop.property.entry(share).or_default();
                row.quantity += 1.0;
                row.fresh += 1.0;
            }
        }
    }

    /// # Pass Shares
    ///
    /// Moves the firm shares and ownership rows of pop `id` to an heir
    /// before the pop leaves.
    ///
    /// The heir is pop `preferred` when it is another pop that is present,
    /// else the listed pop with the most households, see [`largest_pop`].
    /// That heir takes every share unit and every ownership row. With no
    /// heir pop, each firm's units go to the live firm holding the most of
    /// that firm's shares, and failing that back to the firm's own
    /// treasury, which lowers its outstanding count. The pop's ownership
    /// rows are then released. Firms go in ascending id order.
    fn pass_shares(&mut self, id: usize, preferred: Option<usize>) {
        let heir = preferred
            .filter(|target| *target != id && self.actors.pops.contains_key(target))
            .or_else(|| largest_pop(&self.actors.pops, &self.market, id));
        let mut firm_ids: Vec<usize> = self.actors.firms.keys().copied().collect();
        firm_ids.sort_unstable();
        for &firm_id in &firm_ids {
            let share = crate::game::share::share_id(firm_id);
            let Some(row) = self.actors.pops.get_mut(&id).and_then(|pop| pop.property.get_mut(&share)) else {
                continue;
            };
            let held = row.quantity;
            if held <= 0.0 {
                continue;
            }
            row.quantity = 0.0;
            row.fresh = 0.0;
            if let Some(heir) = heir {
                let row = self.actors.pops.get_mut(&heir).expect("heir is present").property.entry(share).or_default();
                row.quantity += held;
                continue;
            }
            let holder = self
                .actors
                .firms
                .values()
                .filter(|firm| firm.id != firm_id && !firm.is_dead() && firm.holding(share) > 1e-9)
                .map(|firm| (firm.holding(share), std::cmp::Reverse(firm.id)))
                .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(_, std::cmp::Reverse(firm))| firm);
            match holder {
                Some(holder) => {
                    let firm = self.actors.firms.get_mut(&holder).expect("holding firm is present");
                    firm.property.entry(share).or_default().quantity += held;
                }
                None => {
                    let firm = self.actors.firms.get_mut(&firm_id).expect("firm is present");
                    firm.property.entry(share).or_default().quantity += held;
                    firm.shares_outstanding = (firm.shares_outstanding - held).max(0.0);
                }
            }
        }
        match heir {
            Some(heir) => self.market.pass_ownership(id, heir),
            None => self.market.release_ownership(id, &firm_ids),
        }
    }

    /// # Check Holders
    ///
    /// Panics when a live listed firm has no holder.
    ///
    /// A holder is a pop or another firm holding its share units, or a pop
    /// with an ownership row for it, see [`crate::game::share::holders`].
    /// A market with no listed pop left is not checked, since no one is
    /// left to hold a firm. Debug builds run this at the end of each day.
    #[cfg(debug_assertions)]
    fn check_holders(&self) {
        if self.market.pops.is_empty() {
            return;
        }
        for &id in &self.market.firms {
            let Some(firm) = self.actors.firms.get(&id).filter(|firm| !firm.is_dead()) else {
                continue;
            };
            let holders = crate::game::share::holders(id, &self.actors.pops, &self.actors.firms, &self.market);
            assert!(!holders.is_empty(), "turn {}: live firm {} has no holder", self.turn, firm.id);
        }
    }

    /// # Seed Starting Coin
    ///
    /// Tops every listed pop up to its starting purse.
    ///
    /// A pop's purse is `pop.starting_coin_days` times
    /// [`crate::game::pop::Pop::day_savings`], in the market's principal
    /// currency. A pop already holding that much is left as it is. A market
    /// with no principal gives nothing. The coin is there before the first
    /// ledger day opens, so it is part of that day's opening.
    fn seed_starting_coin(&mut self) {
        let Some(principal) = self.market.principal() else {
            return;
        };
        let days = self.factuals.config.pop.starting_coin_days;
        let mut ids: Vec<usize> = self.market.pops.iter().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(pop) = self.actors.pops.get_mut(&id) else {
                continue;
            };
            let purse = days * pop.day_savings(&self.market);
            let short = purse - pop.holding(principal);
            if short > 0.0 {
                pop.receive_payment(principal, short);
            }
        }
    }

    /// # Seed Starting Land Use
    ///
    /// Gives every listed pop enough land-use for one run per household of
    /// each subsistence option that takes land use.
    ///
    /// The need is each such option's land use amount times the pop's
    /// households, summed. Units are marked fresh so they survive the first
    /// night if unused. A pop already holding that much is left as it is.
    /// No land-use good does nothing.
    fn seed_starting_land_use(&mut self) {
        let Some(use_good) = self.factuals.land_use() else { return; };
        let per_household: f64 = crate::game::pop::subsistence_options(&self.factuals)
            .iter()
            .flat_map(|process| process.inputs.iter())
            .filter(|input| input.good == use_good && !input.is_optional())
            .map(|input| input.amount)
            .sum();
        let mut ids: Vec<usize> = self.market.pops.iter().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(pop) = self.actors.pops.get_mut(&id) else { continue; };
            let need = per_household * pop.demographics.household.count.max(0.0);
            let short = need - pop.holding(use_good);
            if short > 0.0 {
                let row = pop.property.entry(use_good).or_default();
                row.quantity += short;
                row.produced += short;
                row.fresh += short;
            }
        }
    }

    /// # Coin Holdings
    ///
    /// Units of each market currency held by the pops and firms listed on
    /// the market.
    ///
    /// Each actor's units are [`crate::game::pop::Pop::holding`] or
    /// [`crate::game::firm::Firm::holding`], and each institution's
    /// [`crate::game::institution::Institution::holding`]. Pops are summed
    /// lowest id first, then firms, then institutions, so the same state
    /// always gives the same sum. A listed id with no actor is skipped.
    /// Returns the sums, keyed by currency good.
    fn coin_holdings(&self) -> BTreeMap<usize, f64> {
        let mut pop_ids: Vec<usize> = self.market.pops.iter().copied().collect();
        pop_ids.sort_unstable();
        let mut firm_ids: Vec<usize> = self.market.firms.iter().copied().collect();
        firm_ids.sort_unstable();
        let mut institution_ids: Vec<usize> = self.actors.institutions.keys().copied().collect();
        institution_ids.sort_unstable();
        let mut held = BTreeMap::new();
        for &coin in &self.market.currencies {
            let pops = pop_ids
                .iter()
                .filter_map(|id| self.actors.pops.get(id))
                .map(|pop| pop.holding(coin));
            let firms = firm_ids
                .iter()
                .filter_map(|id| self.actors.firms.get(id))
                .map(|firm| firm.holding(coin));
            let institutions = institution_ids
                .iter()
                .map(|id| self.actors.institutions[id].holding(coin));
            held.insert(coin, pops.chain(firms).chain(institutions).sum());
        }
        held
    }

    /// # Open Ledger Day
    ///
    /// Starts today's ledger, with each currency's opening holdings from
    /// [`Self::coin_holdings`]. Returns that day.
    fn open_ledger_day(&self) -> LedgerDay {
        let coins = self
            .coin_holdings()
            .into_iter()
            .map(|(coin, opening)| (coin, CoinFlows { opening, ..CoinFlows::default() }))
            .collect();
        LedgerDay { turn: self.turn, coins }
    }

    /// # Close Ledger Day
    ///
    /// Finishes `day` from the market's records and the closing holdings.
    ///
    /// Each currency's production is minted, its consumption is destroyed,
    /// its rot is decayed, and its payments are transfers. These add to
    /// what pruned pops already wrote. Closing is [`Self::coin_holdings`].
    fn close_ledger_day(&self, day: &mut LedgerDay) {
        for (coin, closing) in self.coin_holdings() {
            let flows = day.coins.entry(coin).or_default();
            if let Some(row) = self.market.goods.get(&coin) {
                flows.minted += row.production;
                flows.destroyed += row.consumption;
                flows.decayed += row.decayed;
                flows.transfers += row.paid;
            }
            flows.closing = closing;
        }
    }

    /// # Start Of Day
    ///
    /// Generates the day's time. Desires can also update here, if a new one
    /// is added or its bucket edited.
    ///
    /// Runs [`Actors::start_day`] so each pop receives its morning time.
    /// Desire updates are not written yet.
    fn start_of_day(&mut self) {
        self.actors.start_day(&mut self.market, &self.factuals);
    }

    /// # Player Action Phase
    ///
    /// Runs the player's queued orders.
    fn player_action_phase(&mut self) {
        // skipped as player actions are a ways away.
        let _ = self;
    }

    /// # Apply Player Demographic Changes And Bonuses
    ///
    /// Updates each pop's desires from its demographic desires.
    ///
    /// The update is [`crate::game::pop::Pop::apply_demographic_changes`]. Bonuses are
    /// dispensed later: pop change bonuses in growth, satisfaction and
    /// sentiments in [`Self::sentiments`]. Pop change bonuses are not
    /// written yet.
    fn apply_player_demographic_changes(&mut self) {
        let factuals = &self.factuals;
        for pop in self.actors.pops.values_mut() {
            pop.apply_demographic_changes(factuals);
        }
    }

    /// # Drift Religions
    ///
    /// Lets listed pops convert to a religion or fall away from one.
    ///
    /// Runs only when [`Factuals::has_religion_choice`]: the placeholder
    /// for no religion and at least one real religion are stored. Each
    /// listed pop, in ascending id order, reconsiders with chance
    /// [`crate::game::config::ReligionConfig::reconsider_chance`]. One that
    /// does draws a religion with odds in proportion to each religion's
    /// attraction, its own and the placeholder's included, see
    /// [`crate::game::religion::pick_religion`]. Drawing another religion
    /// converts it, and drawing the placeholder is falling away, see
    /// [`Pop::set_religion`]. Both draws come from one rng seeded from
    /// [`Market::day_seed`] and [`RELIGION_SALT`]. A pop of a religion
    /// that is not stored keeps it until it reconsiders.
    pub fn drift_religions(&mut self) {
        if !self.factuals.has_religion_choice() {
            return;
        }
        let chance = self.factuals.config.religion.reconsider_chance;
        if chance <= 0.0 {
            return;
        }
        let attractions = self.factuals.religion_attractions();
        let seed = (self.turn ^ (self.market.id as u64)) ^ RELIGION_SALT;
        let mut rng = StdRng::seed_from_u64(seed);
        let mut ids: Vec<usize> = self.market.pops.iter().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(pop) = self.actors.pops.get_mut(&id) else { continue };
            if rng.r#gen::<f64>() >= chance {
                continue;
            }
            let roll = rng.r#gen::<f64>();
            let mut draw = attractions.clone();
            // Double the attraction of a religion that gave this pop charity
            // yesterday. The mark is cleared so it lasts one draw.
            if let Some(pull) = pop.charity_pull.take() {
                if let Some(entry) = draw.iter_mut().find(|(rid, _)| *rid == pull) {
                    entry.1 *= 2.0;
                }
            }
            if let Some(religion) = crate::game::religion::pick_religion(&draw, roll) {
                pop.set_religion(religion, &self.factuals);
            }
        }
    }

    /// # Seed Institutions
    ///
    /// Opens a live [`crate::game::institution::Institution`], holding
    /// nothing, for each institution in [`Factuals::institutions`] that
    /// [`Actors`] does not hold yet.
    fn seed_institutions(&mut self) {
        for &id in self.factuals.institutions.keys() {
            self.actors
                .institutions
                .entry(id)
                .or_insert_with(|| crate::game::institution::Institution::new(id));
        }
    }

    /// # Institutions Day
    ///
    /// Runs each institution's day, see
    /// [`crate::game::institution::Institution::run_day`], lowest id first.
    ///
    /// Missing institutions are opened first by [`Self::seed_institutions`].
    /// Every coin it moves is a transfer between it and a pop, and is added
    /// to `day`'s transfers for the market's principal currency.
    ///
    /// Each institution's research, [`crate::game::institution::InstitutionDay::research`], then goes
    /// to the market's shared tech as unfocused experience, see
    /// [`crate::game::techtree::TechTree::learn_unfocused`]: split at random over every tech the
    /// market does not know and can learn, across categories, with no log2
    /// and no firm needed. The splits draw from one rng seeded from
    /// [`Market::day_seed`] and [`CHURCH_RESEARCH_SALT`], so a seed gives
    /// the same splits. Each unlock is pushed onto [`Market::tech_unlocks`]
    /// with no firm and not by spread. This runs before
    /// [`Self::convert_research`] and [`Self::learn_by_experience`], so
    /// they and the later desire changes see what it unlocks.
    pub fn institutions_day(&mut self, day: &mut LedgerDay) {
        if self.factuals.institutions.is_empty() {
            return;
        }
        self.seed_institutions();
        let ids: Vec<usize> = self.factuals.institutions.keys().copied().collect();
        let mut research_rng = StdRng::seed_from_u64(self.market.day_seed ^ CHURCH_RESEARCH_SALT);
        for id in ids {
            let data = &self.factuals.institutions[&id];
            let mut institution = self.actors.institutions.remove(&id).expect("seeded institution");
            let done = institution.run_day(
                data,
                &mut self.actors.pops,
                &self.market,
                &self.factuals,
            );
            self.actors.institutions.insert(id, institution);
            if let Some(coin) = self.market.principal() {
                day.coins.entry(coin).or_default().transfers += done.coin_moved();
            }
            let tree = &self.factuals.tech_tree;
            if done.research > 0.0 && !tree.is_empty() {
                let turn = self.turn;
                for tech in tree.learn_unfocused(&mut self.market.tech, done.research, &mut research_rng) {
                    self.market.tech_unlocks.push(TechUnlock { turn, tech, firm: None, by_spread: false });
                }
            }
        }
    }

    /// # Market Day
    ///
    /// Runs the market's day.
    ///
    /// Pops and firms listed on the market are taken out of [`Actors`] for
    /// the day, in ascending id order, and returned after. The rng is
    /// seeded from `turn`. The day is [`Market::market_day`].
    fn market_day(&mut self) {
        let mut pops = take_listed(&mut self.actors.pops, &self.market.pops);
        let mut firms = take_listed(&mut self.actors.firms, &self.market.firms);
        self.market.day_seed = self.turn ^ (self.market.id as u64);
        *self.market.day_rng.lock().unwrap() = StdRng::seed_from_u64(self.market.day_seed);
        let mut rng = StdRng::seed_from_u64(self.market.day_seed);
        self.market
            .market_day(&self.factuals, &mut pops, &mut firms, &mut rng);
        for pop in pops {
            self.actors.pops.insert(pop.id, pop);
        }
        for firm in firms {
            self.actors.firms.insert(firm.id, firm);
        }
    }

    /// # Release Holds
    ///
    /// Releases each pop's savings and reserves before production, so the
    /// coins are in property for decay.
    fn release_holds(&mut self) {
        for pop in self.actors.pops.values_mut() {
            pop.release_holds();
        }
    }

    /// # Production
    ///
    /// Runs production for every pop and firm.
    ///
    /// A line whose process the market's tech, or a firm's own, has not
    /// opened does not run, see [`Pop::produce_in`] and [`Firm::produce`].
    ///
    /// Each actor runs on a worker thread, see [`crate::game::par`]. They share `factuals` and do not
    /// share their own goods. A pop runs its job. A firm runs its lines,
    /// and that run is priced from the market.
    fn production(&mut self) {
        let factuals = &self.factuals;
        let market = &self.market;
        let pops = &mut self.actors.pops;
        let firms = &mut self.actors.firms;
        crate::game::par::for_each_mut(crate::game::par::by_id(pops), |pop| pop.produce_in(factuals, Some(&market.tech)));
        crate::game::par::for_each_mut(crate::game::par::by_id(firms), |firm| firm.produce(factuals, Some(market)));
        // Subsistence after the market so it can spend non-fresh land-use
        // bought today, before decay. Fresh production from the baseline
        // comes after, so it survives for the next day.
        // The options and their cost prices are read once for every pop's
        // runs: nothing changes the market's prices during this loop.
        let subsistence = crate::game::pop::SubsistenceCache::new(factuals, Some(market));
        for pop in pops.values_mut() {
            pop.run_subsistence_in(&subsistence, factuals, Some(market));
        }
        // Free baseline land-use from held auctioned land. Marked fresh so it
        // survives decay and is available next day.
        let mut pop_list: Vec<&mut Pop> = pops.values_mut().collect();
        let mut firm_list: Vec<&mut Firm> = firms.values_mut().collect();
        crate::game::land_use::run_baseline(factuals, market, &mut pop_list, &mut firm_list);
        drop(pop_list);
        drop(firm_list);
        // Private auction streams from today's sold + used. Capital cost 0.
        crate::game::auction_note::note_streams(market, factuals, pops, firms);
        crate::game::share::note_share_values(market, factuals, pops, firms);
    }

    /// # Convert Research
    ///
    /// Turns the research each firm bought this market day into tech
    /// experience, see [`crate::game::techtree::TechTree::research`].
    ///
    /// Runs after production and before [`Self::learn_by_experience`], so
    /// the experience counts the same day and before the research would rot
    /// at night. Each live listed firm, in ascending id order, aims at its
    /// [`Firm::research_targets`] over the market's tech. Each research good
    /// it holds, see [`Factuals::research_goods`], in ascending id order,
    /// leaves its stock when it suits at least one target, see
    /// [`Factuals::research_suits`]: general research suits every target,
    /// specialized research only the targets that share a category with it.
    ///
    /// The day's converted research, all those goods together, is worth
    /// `log2(1 + units)`. Each good takes its share of that experience by
    /// its units, and its share is split equally over the targets it suits.
    /// One good alone is worth `log2(1 + units)`, as before. Splitting one
    /// amount over several goods is worth the same as buying it as one
    /// good, never more. Each good's units at its own market price go on
    /// [`crate::game::firm::FirmBudget::research`]. Specialized research
    /// that suits none of the targets stays held and rots, and a firm with
    /// no target keeps its research, and it rots. Each unlock is pushed
    /// onto [`Market::tech_unlocks`].
    fn convert_research(&mut self) {
        let tree = &self.factuals.tech_tree;
        let goods = self.factuals.research_goods();
        if goods.is_empty() || tree.is_empty() {
            return;
        }
        let turn = self.turn;
        let mut firm_ids: Vec<usize> = self.market.firms.iter().copied().collect();
        firm_ids.sort_unstable();
        for id in firm_ids {
            let Some(firm) = self.actors.firms.get_mut(&id) else { continue };
            if firm.is_dead() {
                continue;
            }
            let targets = firm.research_targets(&self.factuals, &self.market.tech);
            if targets.is_empty() {
                continue;
            }
            // Each converted good with the targets it suits.
            let mut converted: Vec<(usize, f64, Vec<usize>)> = Vec::new();
            for &good in &goods {
                let units = firm.holding(good);
                if units <= 0.0 {
                    continue;
                }
                let suited: Vec<usize> = targets
                    .iter()
                    .copied()
                    .filter(|&tech| self.factuals.research_suits(good, tech))
                    .collect();
                if suited.is_empty() {
                    continue;
                }
                converted.push((good, units, suited));
            }
            let total: f64 = converted.iter().map(|&(_, units, _)| units).sum();
            if total <= 0.0 {
                continue;
            }
            let experience = crate::game::techtree::research_experience(total);
            for (good, units, suited) in converted {
                let spent = firm.release_good(good, units);
                firm.budget.research += spent * self.market.price(good);
                let part = experience * (spent / total);
                for tech in tree.research_experience_for(&mut firm.tech, Some(&self.market.tech), &suited, part) {
                    self.market.tech_unlocks.push(TechUnlock { turn, tech, firm: Some(id), by_spread: false });
                }
            }
        }
    }

    /// # Learn By Experience
    ///
    /// Turns today's completed runs into tech experience, see
    /// [`crate::game::techtree::TechTree::learn`].
    ///
    /// Pops hold no tech, so the runs listed pops finished on their craft
    /// lines, see [`Process::is_craft`], are pooled per process and teach
    /// the market, each run worth `tech.pop_experience_rate` experience. Then each live listed firm learns from its own lines'
    /// runs, on top of the market's tech, and drops its experience toward
    /// techs the market already knows. The pops' pool goes first, in
    /// process id order, then firms in ascending id order, each firm's
    /// processes in id order. Every split draws from one rng seeded from
    /// [`Market::day_seed`] and [`TECH_SALT`], so a seed gives the same
    /// splits. Each unlock is pushed onto [`Market::tech_unlocks`].
    fn learn_by_experience(&mut self) {
        let tree = &self.factuals.tech_tree;
        if tree.is_empty() {
            return;
        }
        let mut rng = StdRng::seed_from_u64(self.market.day_seed ^ TECH_SALT);
        let turn = self.turn;
        // Pool the pops' craft runs per process.
        let mut pop_ids: Vec<usize> = self.market.pops.iter().copied().collect();
        pop_ids.sort_unstable();
        let mut pop_runs: BTreeMap<usize, f64> = BTreeMap::new();
        for id in pop_ids {
            let Some(pop) = self.actors.pops.get(&id) else { continue };
            for line in &pop.job.lines {
                let craft = self.factuals.get_process(line.process).is_some_and(|process| process.is_craft());
                if craft && line.completed > 0.0 {
                    *pop_runs.entry(line.process).or_insert(0.0) += line.completed;
                }
            }
        }
        let pop_rate = self.factuals.config.tech.pop_experience_rate;
        for (id, runs) in pop_runs {
            let Some(process) = self.factuals.get_process(id) else { continue };
            for tech in tree.learn(&mut self.market.tech, None, process, runs * pop_rate, &mut rng) {
                self.market.tech_unlocks.push(TechUnlock { turn, tech, firm: None, by_spread: false });
            }
        }
        // Each firm learns from its own lines.
        let mut firm_ids: Vec<usize> = self.market.firms.iter().copied().collect();
        firm_ids.sort_unstable();
        for id in firm_ids {
            let Some(firm) = self.actors.firms.get_mut(&id) else { continue };
            if firm.is_dead() {
                continue;
            }
            // Experience toward a tech the market now knows is spent.
            firm.tech.experience.retain(|&tech, _| !tree.is_known(tech, &[&self.market.tech]));
            let mut runs: BTreeMap<usize, f64> = BTreeMap::new();
            for line in &firm.production_line {
                if line.completed > 0.0 {
                    *runs.entry(line.process).or_insert(0.0) += line.completed;
                }
            }
            for (process, count) in runs {
                let Some(process) = self.factuals.get_process(process) else { continue };
                for tech in tree.learn(&mut firm.tech, Some(&self.market.tech), process, count, &mut rng) {
                    self.market.tech_unlocks.push(TechUnlock { turn, tech, firm: Some(id), by_spread: false });
                }
            }
        }
    }

    /// # Spread Tech
    ///
    /// Moves the techs live listed firms know one day closer to the market,
    /// see [`crate::game::techtree::TechTree::spread_day`] with
    /// `tech.spread_days`. Each firm that knows a tech the market does not
    /// counts once. Each tech the market gets is pushed onto
    /// [`Market::tech_unlocks`].
    fn spread_tech(&mut self) {
        let tree = &self.factuals.tech_tree;
        if tree.is_empty() {
            return;
        }
        let mut holders: BTreeMap<usize, usize> = BTreeMap::new();
        for id in &self.market.firms {
            let Some(firm) = self.actors.firms.get(id) else { continue };
            if firm.is_dead() {
                continue;
            }
            for &tech in &firm.tech.unlocked {
                *holders.entry(tech).or_insert(0) += 1;
            }
        }
        let days = self.factuals.config.tech.spread_days;
        let reached = tree.spread_day(&mut self.market.tech, &mut self.market.tech_spread, &holders, days);
        let turn = self.turn;
        for tech in reached {
            self.market.tech_unlocks.push(TechUnlock { turn, tech, firm: None, by_spread: true });
        }
    }

    /// # Apply Tech Desires
    ///
    /// Makes the desire changes of each tech the market or one of its
    /// firms holds, start techs included, once per tech, see
    /// [`Factuals::apply_desire_changes`]. Techs go in id order, so on a
    /// day two unlock, the lower id makes its changes first. The tech is
    /// recorded in [`crate::game::market::Market::desire_techs`] and every
    /// pop takes the edits, see
    /// [`crate::game::pop::Pop::apply_desire_edits`].
    pub(crate) fn apply_tech_desires(&mut self) {
        let tree = &self.factuals.tech_tree;
        if tree.is_empty() {
            return;
        }
        // Techs held and not yet applied, in id order.
        let firms: Vec<&TechState> = self
            .market
            .firms
            .iter()
            .filter_map(|id| self.actors.firms.get(id))
            .map(|firm| &firm.tech)
            .collect();
        let fire: Vec<usize> = tree
            .techs
            .values()
            .filter(|tech| !self.market.desire_techs.contains(&tech.id))
            .filter(|tech| tech.start || self.market.tech.knows(tech.id) || firms.iter().any(|held| held.knows(tech.id)))
            .map(|tech| tech.id)
            .collect();
        for tech in fire {
            self.market.desire_techs.insert(tech);
            let edits = self.factuals.apply_desire_changes(tech);
            if edits.is_empty() {
                continue;
            }
            let factuals = &self.factuals;
            for pop in self.actors.pops.values_mut() {
                pop.apply_desire_edits(factuals, &edits);
            }
        }
    }

    /// # Consumption
    ///
    /// Pops consume for their desires.
    ///
    /// Each pop runs on a worker thread, see [`crate::game::par`], through [`crate::game::pop::Pop::consume_at`].
    /// They share `factuals` and the market's prices, which set the share
    /// of each good a desire eats. They do not share their own goods.
    fn consumption(&mut self) {
        let factuals = &self.factuals;
        let market = &self.market;
        let pops = &mut self.actors.pops;
        crate::game::par::for_each_mut(crate::game::par::by_id(pops), |pop| pop.consume_at(factuals, Some(market)));
    }

    /// # Pop Sentiments
    ///
    /// Runs pop sentiments. Satisfaction and sentiment bonuses are
    /// dispensed here.
    ///
    /// Hands the walk to [`Actors::sentiments`], with the market a pop
    /// reads for wealth.
    fn sentiments(&mut self) {
        let untradeable = self.factuals.untradeable_goods();
        self.actors.sentiments(&self.market, &untradeable);
    }

    /// # Growth
    ///
    /// Births and deaths, rebalance if capped, and pruning.
    ///
    /// Each pop runs births and deaths on a worker thread, see [`crate::game::par`]. Cap rebalance
    /// then uses the whole market. Prune merges pops too small to survive
    /// into another pop, and writes onto `day` any coin that has nowhere
    /// to go.
    fn growth(&mut self, day: &mut LedgerDay) {
        self.births_and_deaths();
        self.market.rebalance_capped(&mut self.actors.pops);
        self.prune_pops(day);
    }

    /// # Births And Deaths
    ///
    /// Runs [`crate::game::pop::Pop::growth_phase`] for every pop.
    ///
    /// Each pop runs on a worker thread, see [`crate::game::par`]. They share `factuals` and do not
    /// share a household.
    fn births_and_deaths(&mut self) {
        let factuals = &self.factuals;
        let pops = &mut self.actors.pops;
        crate::game::par::for_each_mut(crate::game::par::by_id(pops), |pop| pop.growth_phase(factuals));
    }

    /// # Prune Pops
    ///
    /// Merges each pop whose household count is under 1 into another pop,
    /// then removes it.
    ///
    /// A dying pop's target is [`merge_target`]. The target takes all of
    /// its goods, coin included, through [`Pop::absorb_property`], and all
    /// of its firm shares through [`Market::pass_ownership`]. Today's
    /// records move with the goods, so the market still sees them and the
    /// ledger books no sink. A dying pop with no target first hands its firm
    /// shares and ownership rows to an heir through [`Self::pass_shares`],
    /// then keeps its other goods and is dropped with them. For each
    /// currency, such a pop listed on the
    /// market adds its holding to `day`'s pruned. Its coin made today adds
    /// to minted, and its coin spent or consumed today adds to destroyed,
    /// since the market's records will not see it. The market then records
    /// [`Market::prune_under_one`] for its members, and the actors are
    /// dropped.
    fn prune_pops(&mut self, day: &mut LedgerDay) {
        let mut dying: Vec<usize> = self
            .actors
            .pops
            .values()
            .filter(|pop| pop.demographics.household.count < 1.0)
            .map(|pop| pop.id)
            .collect();
        dying.sort_unstable();
        let dying_ids = dying.clone();
        for id in dying {
            let pops = &mut self.actors.pops;
            match merge_target(pops, &self.market, id) {
                Some(target) => {
                    let mut gone = pops.remove(&id).expect("dying pop is present");
                    pops.get_mut(&target)
                        .expect("merge target is present")
                        .absorb_property(&mut gone);
                    pops.insert(id, gone);
                    self.market.pass_ownership(id, target);
                }
                None => {
                    self.pass_shares(id, None);
                    if !self.market.pops.contains(&id) {
                        continue;
                    }
                    let pop = &self.actors.pops[&id];
                    for &coin in &self.market.currencies {
                        let flows = day.coins.entry(coin).or_default();
                        flows.pruned += pop.holding(coin);
                        if let Some(row) = pop.property.get(&coin) {
                            flows.minted += row.produced;
                            flows.destroyed += row.consumed + row.spent;
                        }
                    }
                }
            }
        }
        let pops = &mut self.actors.pops;
        self.market.prune_under_one(pops);
        pops.retain(|_, pop| pop.demographics.household.count >= 1.0);
        let died: Vec<usize> = dying_ids.iter().copied().filter(|id| !self.actors.pops.contains_key(id)).collect();
        for id in died {
            self.market.events.lock().unwrap().push(crate::game::market::SimEvent::DiePop { id });
        }
    }

    /// # Decay
    ///
    /// Decays goods and desires.
    ///
    /// Hands the pops and firms to [`Actors::decay`]. Each firm then books
    /// what rotted and the day's depreciation as losses with
    /// [`Firm::book_rot`], priced on the market when it is listed there.
    fn decay(&mut self) {
        self.actors.decay(&self.factuals);
        for (id, firm) in self.actors.firms.iter_mut() {
            let market = self.market.firms.contains(id).then_some(&self.market);
            firm.book_rot(market, &self.factuals);
        }
    }

    /// # Rescale
    ///
    /// Brings each pop's plans and desire amounts to its population after growth.
    ///
    /// Each pop runs [`crate::game::pop::Pop::rescale`] on a worker thread, see [`crate::game::par`]. Firms are left as
    /// they are.
    fn rescale(&mut self) {
        let pops = &mut self.actors.pops;
        crate::game::par::for_each_mut(crate::game::par::by_id(pops), |pop| pop.rescale());
    }

    /// # Record Keeping
    ///
    /// Rolls the day's goods into the market, then closes each actor's day.
    ///
    /// The market runs first, so it still sees the flow counters, and then
    /// moves its prices. [`Actors::record_keeping`] closes the pops and
    /// firms after that.
    fn record_keeping(&mut self) {
        self.market
            .record_keeping(&self.factuals, &self.actors.pops, &self.actors.firms);
        self.actors.record_keeping(&self.factuals);
    }

    /// # Planning
    ///
    /// Runs each actor's plan for the next day.
    ///
    /// Hands the walk to [`Actors::planning`], with the market a pop or firm
    /// reads for prices. Dead firms are then liquidated into `day`, see
    /// [`Self::liquidate_dead_firms`]. Then [`Self::split_for_labor`] runs.
    fn planning(&mut self, day: &mut LedgerDay) {
        self.count_makers();
        self.mark_labor_keepers();
        self.mark_owner_labor();
        self.actors.planning(&self.factuals, &self.market);
        self.liquidate_dead_firms(day);
        // A pop split off today has not run its craft yet, so crafts are judged first.
        self.drop_dying_crafts();
        self.split_for_labor();
    }

    /// # Mark Owner Labor
    ///
    /// Names, for each owner, the labor its own firms need.
    ///
    /// Every listed pop's [`Pop::owner_labor`] is cleared. For each live firm
    /// that is listed on the market, the owner is the pop holding its
    /// largest share (the same pop the firm's owner-labor take and
    /// take uses). Each required non-time input of the
    /// firm's lines that a labor process makes names that labor. The process
    /// is the lowest id one whose first output is the good, the one
    /// [`give_owner_labor`] gives the owner. A labor goes on the owner once per
    /// firm that needs it, even when one firm's lines use it twice. An owner
    /// that owns no live firm, or whose firms need no labor, has none.
    fn mark_owner_labor(&mut self) {
        for pop in self.actors.pops.values_mut() {
            pop.owner_labor.clear();
        }
        let mut labors: Vec<(usize, usize)> = self
            .factuals
            .processes
            .iter()
            .filter(|(_, process)| process.is_labor())
            .filter_map(|(id, process)| process.outputs.first().map(|output| (*id, output.good)))
            .collect();
        labors.sort_unstable();
        let mut firm_ids: Vec<usize> = self.market.firms.iter().copied().collect();
        firm_ids.sort_unstable();
        let mut counts: HashMap<(usize, usize), u32> = HashMap::new();
        for id in firm_ids {
            let Some(firm) = self.actors.firms.get(&id).filter(|firm| !firm.is_dead()) else {
                continue;
            };
            let Some(owner) = self.market.owners_of(OwnershipSubject::Firm(id)).into_iter().next() else {
                continue;
            };
            let mut named: Vec<usize> = Vec::new();
            for line in &firm.production_line {
                let Some(process) = self.factuals.get_process(line.process) else { continue };
                for input in process.inputs.iter().filter(|input| !input.is_optional() && input.good != TIME) {
                    if let Some((labor, _)) = labors.iter().find(|(_, good)| *good == input.good) {
                        if !named.contains(labor) {
                            named.push(*labor);
                        }
                    }
                }
            }
            for labor in named {
                *counts.entry((owner, labor)).or_insert(0) += 1;
            }
        }
        let mut rows: Vec<((usize, usize), u32)> = counts.into_iter().collect();
        rows.sort_unstable();
        for ((owner, labor), firms) in rows {
            if let Some(pop) = self.actors.pops.get_mut(&owner) {
                pop.owner_labor.push((labor, firms));
            }
        }
    }

    /// # Mark Labor Keepers
    ///
    /// Names, for each labor process, the pop that keeps working it.
    ///
    /// Every listed pop's [`Pop::labor_keep`] is cleared. For each
    /// [`crate::game::process::Process::is_labor`] process, the keeper is the
    /// listed pop with the most households among those with a job line for
    /// it, whatever that line's target; a lower id breaks a tie. The process
    /// goes on the keeper's [`Pop::labor_keep`], so its planning never cuts
    /// the line under one household's worth of its time. A labor nobody has
    /// a line for has no keeper.
    fn mark_labor_keepers(&mut self) {
        let mut best: HashMap<usize, (f64, usize)> = HashMap::new();
        let mut ids: Vec<usize> = self.market.pops.iter().copied().collect();
        ids.sort_unstable();
        for &id in &ids {
            let Some(pop) = self.actors.pops.get_mut(&id) else {
                continue;
            };
            pop.labor_keep.clear();
            let count = pop.demographics.household.count;
            for line in &pop.job.lines {
                if !self.factuals.get_process(line.process).is_some_and(|process| process.is_labor()) {
                    continue;
                }
                let row = best.entry(line.process).or_insert((count, id));
                if count > row.0 {
                    *row = (count, id);
                }
            }
        }
        for (process, (_, id)) in best {
            if let Some(pop) = self.actors.pops.get_mut(&id) {
                pop.labor_keep.push(process);
            }
        }
    }

    /// # Count Makers
    ///
    /// Writes [`crate::game::market::MarketGood::makers`] for each good on
    /// the market: the live listed firms with a line whose process's first
    /// output is that good. A good no live firm makes counts 0. A firm with
    /// two lines making the same good counts once. It also writes
    /// [`crate::game::market::MarketGood::chronic_firms`], the live listed
    /// firms chronically short of each good, see [`Firm::chronic`], and
    /// [`crate::game::market::MarketGood::firm_gap`], the units a day they
    /// sought of it and did not get, summed, see [`Firm::input_gap_units`].
    fn count_makers(&mut self) {
        let mut counts: HashMap<usize, u32> = HashMap::new();
        let mut chronic: HashMap<usize, u32> = HashMap::new();
        let mut gaps: HashMap<usize, f64> = HashMap::new();
        for id in &self.market.firms {
            let Some(firm) = self.actors.firms.get(id).filter(|firm| !firm.is_dead()) else {
                continue;
            };
            for good in firm.chronic_inputs() {
                *chronic.entry(good).or_insert(0) += 1;
            }
            for &good in firm.input_gap.keys() {
                *gaps.entry(good).or_insert(0.0) += firm.input_gap_units(good);
            }
            let goods: HashSet<usize> = firm
                .production_line
                .iter()
                .filter_map(|line| self.factuals.get_process(line.process))
                .filter_map(|process| process.outputs.first().map(|output| output.good))
                .collect();
            for good in goods {
                *counts.entry(good).or_insert(0) += 1;
            }
        }
        for (good, row) in self.market.goods.iter_mut() {
            row.makers = counts.get(good).copied().unwrap_or(0);
            row.chronic_firms = chronic.get(good).copied().unwrap_or(0);
            row.firm_gap = gaps.get(good).copied().unwrap_or(0.0);
        }
    }

    /// # Drop Dying Crafts
    ///
    /// Takes a pop that works labor beside a dying craft off the craft, and
    /// keeps the craft line.
    ///
    /// Nothing happens when `pop.craft_dying_days` and `pop.craft_loss_days`
    /// are both 0. Each listed pop that runs both a craft and a labor line,
    /// see [`Pop::craft_and_labor`], judges its craft. A pop without both
    /// lines, or whose craft line has a target of 0 today, clears
    /// [`Pop::craft_idle_days`] and [`Pop::craft_books`], since a line that
    /// is off is not dying. Otherwise it counts
    /// [`Pop::craft_idle_days`]: a day the craft finished a run resets it to
    /// 0, and any other day adds one. It adds the day's revenue and input
    /// cost from [`Pop::craft_day_books`] to [`Pop::craft_books`], keeping
    /// the last `craft_loss_days`. The craft is dying when it has been idle
    /// `craft_dying_days` days in a row (0 skips this), or when its books
    /// hold `craft_loss_days` days (0 skips this) and their revenue is below
    /// their cost.
    ///
    /// A pop with no firm share and a dying craft cuts the craft line to a
    /// target of 0 and holds it, see [`Pop::craft_held`], and clears its
    /// idle days and books. The line keeps its process, the pop keeps its
    /// households, and the time goes to subsistence from the next plan. The
    /// held line takes no step up until a window sells well or more of its
    /// output is sought than offered, see [`Pop::planning`], so a craft that
    /// becomes worth running again can be stood back up. Each drop is pushed
    /// onto [`Market::craft_drops`]. No coin moves.
    fn drop_dying_crafts(&mut self) {
        let dying_days = self.factuals.config.pop.craft_dying_days;
        let loss_days = self.factuals.config.pop.craft_loss_days as usize;
        if dying_days == 0 && loss_days == 0 {
            return;
        }
        let mut ids: Vec<usize> = self.market.pops.iter().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let holds_shares = self.market.holds_shares(id);
            let Some(pop) = self.actors.pops.get_mut(&id) else {
                continue;
            };
            let (craft_at, labor_at) = pop.craft_and_labor(&self.factuals);
            let (Some(craft_at), Some(labor_at)) = (craft_at, labor_at) else {
                pop.craft_idle_days = 0;
                pop.craft_books.clear();
                continue;
            };
            if pop.job.lines[craft_at].target == Some(0.0) {
                pop.craft_idle_days = 0;
                pop.craft_books.clear();
                continue;
            }
            if pop.job.lines[craft_at].completed > 0.0 {
                pop.craft_idle_days = 0;
            } else {
                pop.craft_idle_days += 1;
            }
            let books = pop.craft_day_books(craft_at, &self.factuals, Some(&self.market));
            pop.craft_books.push(books);
            if pop.craft_books.len() > loss_days {
                let extra = pop.craft_books.len() - loss_days;
                pop.craft_books.drain(..extra);
            }
            let idle = dying_days > 0 && pop.craft_idle_days >= dying_days;
            let (revenue, cost) = pop.craft_books.iter().fold((0.0, 0.0), |(r, c), (day_r, day_c)| (r + day_r, c + day_c));
            let losing = loss_days > 0 && pop.craft_books.len() == loss_days && revenue < cost;
            let cause = if idle {
                CraftDeath::Idle
            } else if losing {
                CraftDeath::Loss
            } else {
                continue;
            };
            if holds_shares {
                continue;
            }
            let craft = pop.job.lines[craft_at].process;
            let labor = pop.job.lines[labor_at].process;
            pop.job.lines[craft_at].target = Some(0.0);
            pop.craft_held[craft_at] = true;
            pop.craft_idle_days = 0;
            pop.craft_books.clear();
            self.market.craft_drops.push(CraftDrop { turn: self.turn, pop: id, craft, labor, cause });
        }
    }

    /// # Migrate
    ///
    /// Moves households from worse-off worker pops to better-off ones of
    /// the same kind.
    ///
    /// Owners and anyone holding a firm share stay put. A kind is the same
    /// species, culture, religion, and primary job process. The score is recorded
    /// living plus happiness, less anger and fear. Only a gap moves anyone.
    /// The move is at most a tenth of the sender and a tenth of the
    /// receiver. If that would leave the sender under one household, the
    /// whole pop moves and is left empty for the prune. Movers take half
    /// of their proportional share of each currency. A pop that
    /// moves entirely takes all of its coin.
    fn migrate(&mut self) {
        let currencies = self.market.currencies.clone();
        let ids: Vec<usize> = self.market.pops.iter().copied().collect();
        let mut groups: std::collections::HashMap<(usize, usize, usize, usize), Vec<usize>> =
            std::collections::HashMap::new();
        for id in ids {
            let Some(pop) = self.actors.pops.get(&id) else { continue };
            if self.market.holds_shares(id) {
                continue;
            }
            if pop.demographics.household.count < 1.0 {
                continue;
            }
            let process = pop.job.lines.iter().find_map(|line| {
                self.factuals.get_process(line.process).map(|_| line.process)
            }).unwrap_or(0);
            groups.entry((pop.demographics.species, pop.demographics.culture, pop.demographics.religion, process))
                .or_default()
                .push(id);
        }
        let mut moves: Vec<(usize, usize, f64)> = Vec::new();
        for members in groups.values() {
            if members.len() < 2 {
                continue;
            }
            let mut scored: Vec<(f64, usize)> = members.iter().filter_map(|&id| {
                let pop = self.actors.pops.get(&id)?;
                let living = pop.recorded_living().unwrap_or_else(|| pop.standard_of_living());
                let mood = pop.sentiment.happiness() - pop.sentiment.anger() - pop.sentiment.fear();
                Some((living + mood, id))
            }).collect();
            scored.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (low_score, src) = scored[0];
            let (high_score, dest) = scored[scored.len() - 1];
            if high_score <= low_score + 0.25 {
                continue;
            }
            let src_count = self.actors.pops[&src].demographics.household.count;
            let dest_count = self.actors.pops[&dest].demographics.household.count;
            let cap_out = src_count * 0.10;
            let cap_in = dest_count * 0.10;
            let mut households = cap_out.min(cap_in);
            // A remainder under one household is invalid, so the rest goes.
            if src_count - households < 1.0 {
                households = src_count;
            }
            if households < 0.5 {
                continue;
            }
            moves.push((src, dest, households));
        }
        for (src, dest, households) in moves {
            self.move_households(src, dest, households, &currencies);
        }
    }

    /// # Move Households
    ///
    /// Moves `households` from `src` to `dest` with half their coin share.
    fn move_households(&mut self, src: usize, dest: usize, households: f64, currencies: &[usize]) {
        let src_count = self.actors.pops[&src].demographics.household.count;
        if households <= 0.0 || src_count <= 0.0 {
            return;
        }
        let households = if src_count - households < 1.0 { src_count } else { households };
        let share = households / src_count;
        // A full move takes all the coin. A partial move takes half the share.
        let take_share = if households + 1e-9 >= src_count { share } else { 0.5 * share };
        let mut coin = Vec::new();
        for &good in currencies {
            let have = self.actors.pops[&src].holding(good);
            let take = take_share * have;
            if take > 0.0 {
                coin.push((good, take));
            }
        }
        {
            let from = self.actors.pops.get_mut(&src).expect("source pop");
            from.demographics.household.count -= households;
            for &(good, take) in &coin {
                from.pay_out(good, take);
            }
            from.rescale();
        }
        let from_house = self.actors.pops[&src].demographics.household.clone();
        {
            let into = self.actors.pops.get_mut(&dest).expect("dest pop");
            into.demographics.household.absorb(&from_house, households);
            for &(good, take) in &coin {
                into.receive_payment(good, take);
            }
            into.rescale();
        }
        self.market.events.lock().unwrap().push(crate::game::market::SimEvent::Migration { from: src, to: dest, households });
    }


    /// # Liquidate Dead Firms
    ///
    /// Hands each dead firm's goods to its holders and retires its shares.
    ///
    /// Firms go in ascending id order, through
    /// [`crate::game::share::liquidate`], with the listed pop with the most
    /// households, see [`largest_pop`], as heir when no one holds the firm.
    /// Coin no one takes, from a firm listed on the market, adds to `day`'s
    /// pruned, so the ledger still balances. The firm then leaves the actors
    /// and the market.
    fn liquidate_dead_firms(&mut self, day: &mut LedgerDay) {
        let mut dead: Vec<usize> = self.actors.firms.iter()
            .filter(|(_, f)| f.is_dead())
            .map(|(id, _)| *id)
            .collect();
        dead.sort_unstable();
        for id in dead {
            let heir = largest_pop(&self.actors.pops, &self.market, 0);
            if let Some(mut firm) = self.actors.firms.remove(&id) {
                let left = crate::game::share::liquidate(
                    &mut firm,
                    &self.market,
                    &mut self.actors.pops,
                    &mut self.actors.firms,
                    heir,
                );
                if self.market.firms.contains(&id) {
                    for (good, units) in left {
                        if self.market.currencies.contains(&good) {
                            day.coins.entry(good).or_default().pruned += units;
                        }
                    }
                }
                self.actors.firms.insert(id, firm);
            }
            // Retire the share in place. The good stays in the book so a
            // later firm can reuse this id without a missing-good crash.
            let share_good = crate::game::share::share_id(id);
            self.market.goods.remove(&share_good);
            self.market.amv.remove(&share_good);
            self.market.auction_records.remove(&share_good);
            self.actors.firms.remove(&id);
            self.market.firms.remove(&id);
        }
    }
    /// # Found Firm
    ///
    /// Lets pops with spare coin found firms for goods buyers lack.
    ///
    /// Nothing happens when the market has no principal currency or
    /// `firm.found_chance` is 0. The day's first founding is tried at
    /// `firm.found_chance` and each later one at `firm.found_repeat_factor`
    /// of the one before, times `firm.found_good_repeat_factor` for each firm
    /// already founded for the same good that day. The day stops at the first
    /// roll that fails or when no founder has a viable candidate, see
    /// [`Self::found_once`]. A generator seeded by the turn draws every roll.
    fn found_firm(&mut self) {
        let config = &self.factuals.config.firm;
        let (chance, repeat) = (config.found_chance.clamp(0.0, 1.0), config.found_repeat_factor.clamp(0.0, 1.0));
        if chance <= 0.0 || self.market.principal().is_none() {
            return;
        }
        let mut rng = StdRng::seed_from_u64(self.turn ^ 0xF0F0);
        let mut today: HashMap<usize, u32> = HashMap::new();
        // Each founder founds once and pays its coin in, so the pops bound
        // the day's foundings.
        let most = self.market.pops.len() + 1;
        for attempt in 0..most {
            let base = chance * repeat.powi(attempt.min(i32::MAX as usize) as i32);
            if base <= 0.0 || !self.found_once(&mut rng, base, &mut today) {
                break;
            }
        }
    }

    /// # Found Once
    ///
    /// Tries one founding at chance `base`, see [`Self::found_firm`].
    ///
    /// The candidates are the [`ProcessTag::Industrial`] processes the
    /// market's tech has opened, see
    /// [`crate::game::techtree::TechTree::is_process_open`], since a new firm
    /// knows no tech of its own, whose first output is not flooded (offered past twice what was sought and
    /// past 1), whose spent inputs can be had, see [`inputs_reachable`], and
    /// whose good no firm was founded for on an earlier day within
    /// `firm.found_good_cooldown_days` over the good's pressure factor, see
    /// [`crate::game::market::pressure_factor`]. Each is scored by
    /// [`crate::game::market::selection_scores`] on its terms at
    /// `firm.found_target` runs, see [`select_terms`], with labor costed at
    /// least at the pops' time price, see [`Self::labor_floors`]; a candidate
    /// with no profit is dropped and the rest weigh their score squared.
    ///
    /// The founder is a listed pop that has not founded a firm in the last
    /// `firm.found_cooldown_days` days. A pop with no firm share needs at
    /// least `pop.split_min_households` households and one left after
    /// [`split_households`] takes its share, and an owner whose firms have
    /// all died needs one household and refounds: it owns the new firm
    /// itself. A candidate is viable for a founder when [`founding_cost`] for
    /// `firm.found_viable_days` days with its owner wage fits its spare coin,
    /// its principal holding less `pop.starting_coin_days` of
    /// [`Pop::day_savings`], and the candidate's margin with that wage is
    /// above `firm.found_min_margin`. With `firm.owner_split_found` on, an
    /// owner with two households or more that can fund one from half its coin
    /// may split in half to found. A founder is drawn by spare coin and its
    /// good by weight. The roll then passes at `base` times
    /// `firm.found_good_repeat_factor` for each firm founded for that good
    /// today, or the day stops.
    ///
    /// The founder pays the running cost into the new firm as its starting
    /// capital, held out of its excess dividend and released evenly over
    /// `firm.found_hold_days` days. A founder with no firm share then splits
    /// the smaller of `firm.found_share` of its households and
    /// `firm.found_owner_households` off with [`Pop::split_off`], and the new
    /// pop owns the whole firm. The owner is given the labor the firm's line
    /// needs, see [`give_owner_labor`]. The firm runs the process at
    /// `firm.found_target`, both join the market with the next free ids, and
    /// the founding is pushed onto [`Market::foundings`]. Coin only moves
    /// between listed actors, so the ledger books nothing. Returns whether a
    /// firm was founded.
    fn found_once(&mut self, rng: &mut StdRng, base: f64, today: &mut HashMap<usize, u32>) -> bool {
        let config = &self.factuals.config;
        let found_share = config.firm.found_share;
        let owner_households = config.firm.found_owner_households;
        let min_households = config.pop.split_min_households;
        let reserve_days = config.pop.starting_coin_days;
        let target = config.firm.found_target;
        let viable_days = config.firm.found_viable_days;
        let min_margin = config.firm.found_min_margin;
        let cooldown = config.firm.found_cooldown_days;
        let good_cooldown = f64::from(config.firm.found_good_cooldown_days);
        let wage_days = config.firm.owner_wage_basic_days;
        let good_repeat = config.firm.found_good_repeat_factor.clamp(0.0, 1.0);
        let Some(principal) = self.market.principal() else {
            return false;
        };
        let turn = self.turn;
        let floors = self.labor_floors();
        let worked = self.worked_labor();
        let founded_lately = |good: usize, factor: f64| {
            let wait = (good_cooldown / factor.max(1.0)).ceil() as u64;
            self.market.foundings.iter().any(|row| {
                row.good == good && row.turn < turn && turn - row.turn < wait
            })
        };
        let mut ids: Vec<usize> = self.factuals.processes.keys().copied().collect();
        ids.sort_unstable();
        let mut goods: Vec<(usize, usize, crate::game::market::SelectTerms)> = Vec::new();
        for id in ids {
            let process = &self.factuals.processes[&id];
            if !process.process_tags.iter().any(|tag| matches!(tag, ProcessTag::Industrial))
                || !self.factuals.tech_tree.is_process_open(process, &[&self.market.tech])
            {
                continue;
            }
            let Some(output) = process.outputs.first() else { continue };
            let row = self.market.goods.get(&output.good);
            let flooded = row.is_some_and(|row| row.offered > row.sought * 2.0 && row.offered > 1.0);
            if flooded || !inputs_reachable(process, &self.market, &worked) {
                continue;
            }
            let terms = select_terms(process, target, &self.market, &self.factuals, 0.0, &HashMap::new(), &floors);
            if founded_lately(output.good, terms.pressure) {
                continue;
            }
            goods.push((output.good, id, terms));
        }
        let terms: Vec<crate::game::market::SelectTerms> = goods.iter().map(|row| row.2).collect();
        let scores = crate::game::market::selection_scores(
            &terms, self.factuals.config.firm.select_cap_ratio, self.factuals.config.firm.select_gap_runs_max,
        );
        let scored: Vec<(f64, usize, usize)> = goods
            .iter()
            .zip(scores)
            .map(|(&(good, process, _), score)| (crate::game::market::selection_weight(score), good, process))
            .filter(|row| row.0 > 0.0)
            .collect();
        if scored.is_empty() {
            return false;
        }
        let founded_recently = |pop: usize| {
            self.market.foundings.iter().any(|row| {
                row.founder == pop && turn.saturating_sub(row.turn) < u64::from(cooldown)
            })
        };
        // An owner whose firms have all died may found again.
        let idle_owner = |pop: usize| {
            let held = self.market.firms_held_by(pop);
            !held.is_empty()
                && held
                    .iter()
                    .all(|id| self.actors.firms.get(id).is_none_or(|firm| firm.is_dead()))
        };
        // Capable founders: non-owners (or idle owners) who can fund at least
        // one scored good, and owners who can split in half and fund one.
        // Each carries its spare (or half spare) so the draw can weight by it.
        enum Kind { Normal { households: f64, refound: bool }, Split }
        struct Capable { pop: usize, spare: f64, kind: Kind, viable: Vec<(f64, f64, usize, usize)> }
        let mut capable: Vec<Capable> = Vec::new();
        for id in &self.market.pops {
            let Some(pop) = self.actors.pops.get(id) else { continue };
            if founded_recently(*id) { continue; }
            let count = pop.demographics.household.count;
            let day = pop.day_savings(&self.market);
            let holding = pop.holding(principal);
            // Normal path: no shares (or idle), enough households to split off an owner.
            let can_normal = if idle_owner(*id) {
                count >= 1.0
            } else {
                !self.market.holds_shares(*id)
                    && split_households(found_share, count, min_households).is_some()
            };
            if can_normal {
                let spare = holding - reserve_days * day;
                if spare > 0.0 {
                    let refound = idle_owner(*id);
                    let households = split_households(found_share, count, min_households)
                        .unwrap_or(0.0)
                        .min(owner_households);
                    let share = if refound { 1.0 } else { households / count };
                    let wage = wage_days * day * share;
                    let mut viable = Vec::new();
                    for &(weight, good, process) in &scored {
                        let row = &self.factuals.processes[&process];
                        let cost = founding_cost(row, target, &self.market, &self.factuals, wage, viable_days);
                        let margin = founding_margin(row, target, &self.market, &self.factuals, wage, &floors);
                        if spare + 1e-9 >= cost && margin > min_margin {
                            viable.push((weight, cost, good, process));
                        }
                    }
                    if !viable.is_empty() {
                        capable.push(Capable { pop: *id, spare, kind: Kind::Normal { households, refound }, viable });
                    }
                }
            }
            // Owner split path: holds shares, at least 2 households, half can fund.
            if self.factuals.config.firm.owner_split_found
                && self.market.holds_shares(*id)
                && count >= 2.0
            {
                let half = 0.5 * holding;
                let half_day = 0.5 * day;
                let spare = half - reserve_days * half_day;
                let capital = half - self.factuals.config.firm.owner_split_cushion_days * half_day;
                if spare > 0.0 && capital > 0.0 {
                    let wage = wage_days * half_day;
                    let mut viable = Vec::new();
                    for &(weight, good, process) in &scored {
                        let row = &self.factuals.processes[&process];
                        let cost = founding_cost(row, target, &self.market, &self.factuals, wage, viable_days);
                        let margin = founding_margin(row, target, &self.market, &self.factuals, wage, &floors);
                        if capital + 1e-9 >= cost && margin > min_margin {
                            viable.push((weight, cost, good, process));
                        }
                    }
                    if !viable.is_empty() {
                        capable.push(Capable { pop: *id, spare, kind: Kind::Split, viable });
                    }
                }
            }
        }
        if capable.is_empty() {
            return false;
        }
        // The day's roll for this founding, checked once the good is known.
        let chance_roll = rng.r#gen::<f64>();
        // Weighted draw by spare coin. Wealthier pops are more likely to found.
        let total: f64 = capable.iter().map(|c| c.spare).sum();
        let mut roll = rng.r#gen::<f64>() * total;
        let mut chosen = &capable[0];
        for c in &capable {
            roll -= c.spare;
            if roll <= 0.0 {
                chosen = c;
                break;
            }
        }
        let Some((_, cost, good, process)) = weighted_cost(&chosen.viable, rng) else {
            return false;
        };
        let same = today.get(&good).copied().unwrap_or(0);
        if chance_roll >= base * good_repeat.powi(same.min(i32::MAX as u32) as i32) {
            return false;
        }
        *today.entry(good).or_insert(0) += 1;
        match chosen.kind {
            Kind::Normal { households, refound } => {
                let removed = self.market.pop_removals().iter().map(|row| row.id);
                let pop_id = if refound {
                    chosen.pop
                } else {
                    self.actors.pops.keys().copied().chain(removed).max().unwrap_or(0) + 1
                };
                let currencies = self.market.currencies.clone();
                let payer = self.actors.pops.get_mut(&chosen.pop).expect("founder is present");
                payer.pay_out(principal, cost);
                let mut owner = (!refound).then(|| payer.split_off(pop_id, households, &currencies, &[]));
                let worker = match owner.as_mut() {
                    Some(owner) => Some(owner),
                    None => self.actors.pops.get_mut(&chosen.pop),
                };
                if let Some(worker) = worker {
                    give_owner_labor(worker, &self.factuals, process, target);
                }
                if let Some(owner) = owner {
                    self.market.pops.insert(pop_id);
                    self.actors.pops.insert(pop_id, owner);
                }
                self.open_firm(chosen.pop, pop_id, good, process, cost, false);
            }
            Kind::Split => {
                let removed = self.market.pop_removals().iter().map(|row| row.id);
                let child_id = self.actors.pops.keys().copied().chain(removed).max().unwrap_or(0) + 1;
                let mut child = self.actors.pops.get_mut(&chosen.pop).expect("splitting owner is present").split_half(child_id);
                child.pay_out(principal, cost);
                give_owner_labor(&mut child, &self.factuals, process, target);
                self.market.pops.insert(child_id);
                self.actors.pops.insert(child_id, child);
                self.open_firm(chosen.pop, child_id, good, process, cost, true);
            }
        }
        true
    }

    /// # Labor Floors
    ///
    /// The least a unit of each labor good costs to buy: the median, over
    /// the listed pops with a job line for it, of the floor that pop's
    /// labor ask holds at, `deal.labor_ask_floor` times its
    /// [`Pop::labor_unit_cost`], the same floor deal settling puts on the
    /// ask. Selection costs a labor input at no less than this. A labor good
    /// nobody works, or a floor of 0, gives none. Returns the floors by good.
    pub(crate) fn labor_floors(&self) -> HashMap<usize, f64> {
        let mut costs: HashMap<usize, Vec<f64>> = HashMap::new();
        let share = self.factuals.config.deal.labor_ask_floor.max(0.0);
        for pop in self.market.pops.iter().filter_map(|id| self.actors.pops.get(id)) {
            for (at, line) in pop.job.lines.iter().enumerate() {
                let Some(process) = self.factuals.get_process(line.process).filter(|process| process.is_labor()) else {
                    continue;
                };
                let Some(output) = process.outputs.first().filter(|output| output.amount > 0.0) else {
                    continue;
                };
                let Some(cost) = pop.labor_unit_cost(at, &self.factuals, Some(&self.market)) else {
                    continue;
                };
                let unit = share * cost;
                if unit.is_finite() && unit > 0.0 {
                    costs.entry(output.good).or_default().push(unit);
                }
            }
        }
        costs
            .into_iter()
            .map(|(good, mut units)| {
                units.sort_by(|a, b| a.total_cmp(b));
                let mid = units.len() / 2;
                let median = if units.len() % 2 == 0 { (units[mid - 1] + units[mid]) / 2.0 } else { units[mid] };
                (good, median)
            })
            .collect()
    }

    /// # Open Firm
    ///
    /// Starts a firm owned by pop `owner` for `good` with `process`.
    ///
    /// `founder` is the pop the founding came from, and `capital` is the
    /// principal the firm starts with, already paid out of the founder's
    /// side. The firm takes the next free id; an id with shares still on
    /// issue belongs to an old firm and is passed over. It runs one line
    /// of `process` at `firm.found_target`, holds its capital out of the
    /// excess dividend over `firm.found_hold_days`, and `owner` gets the
    /// whole of it. A founding event goes on the market's events, a split
    /// event as well when `owner` is not `founder`, and the founding is
    /// pushed onto [`Market::foundings`] with `owner_split` marking the
    /// owner split route. Returns the
    /// firm id.
    fn open_firm(&mut self, founder: usize, owner: usize, good: usize, process: usize, capital: f64, owner_split: bool) -> usize {
        let Some(principal) = self.market.principal() else {
            return 0;
        };
        let target = self.factuals.config.firm.found_target;
        let hold_days = self.factuals.config.firm.found_hold_days;
        let listed = self.market.firms.iter().copied();
        let mut firm_id = self.actors.firms.keys().copied().chain(listed).max().unwrap_or(0) + 1;
        // An id with shares still on issue belongs to an old firm.
        while self.market.issued_ownership(OwnershipSubject::Firm(firm_id)) > 0.0 {
            firm_id += 1;
        }
        self.market.events.lock().unwrap().push(crate::game::market::SimEvent::FoundFirm { pop: founder, firm: firm_id });
        if owner != founder {
            self.market.events.lock().unwrap().push(crate::game::market::SimEvent::Split { parent: founder, child: owner });
        }
        let name = self.factuals.goods.get(&good).map_or("good", |row| row.name.as_str());
        let mut firm = Firm::new(firm_id, format!("{name} works"));
        firm.property
            .insert(principal, FirmPRow::new().with_quantity(capital));
        // A firm is founded with one line. A later tech may let a founding
        // open several; until then a live firm adds lines through
        // `add_firm_lines`.
        firm.starting_capital = Some(capital);
        firm.held_days = hold_days;
        // A firm draws its own personality and takes half its owner's.
        let owner_personality = self.actors.pops.get(&owner).map(|pop| pop.personality).unwrap_or_default();
        firm.personality = crate::game::personality::Personality::drawn(self.turn.rotate_left(32) ^ firm_id as u64)
            .inherit(&owner_personality, crate::game::personality::OWNER_SHARE);
        firm.production_line.push(ProductionLine {
            process,
            target: Some(target),
            inputs: self.factuals.get_process(process).map(crate::game::firm::optional_goods).unwrap_or_default(),
            attempted: 0.0,
            completed: 0.0,
        });
        // A new firm settles in before it grows, see [`Firm::settling`].
        firm.open_settling(&self.factuals);
        self.market.firms.insert(firm_id);
        self.market
            .issue_ownership(crate::game::market::OwnershipSubject::Firm(firm_id), owner, 1.0);
        self.market.foundings.push(FirmFounding {
            turn: self.turn,
            firm: firm_id,
            owner,
            founder,
            good,
            owner_split,
        });
        self.actors.firms.insert(firm_id, firm);
        // Mint the firm's shares and give them to the owner.
        if let Some(owner_pop) = self.actors.pops.get_mut(&owner) {
            if let Some(firm) = self.actors.firms.get_mut(&firm_id) {
                crate::game::share::mint_for_firm(&mut self.factuals, firm, owner_pop);
            }
        }
        firm_id
    }

    /// # Supplied Goods
    ///
    /// The goods living firms on the market supply, and those of them that
    /// a profitable supplier supplies.
    ///
    /// A firm supplies a good its lines put out when it made or sold some
    /// of it in the last `firm.supply_window_days` days, see
    /// [`Firm::supplies`]. A supplier that [`Firm::made_a_profit`] today
    /// adds the good to the second set. Returns the two sets.
    fn supplied_goods(&self) -> (HashSet<usize>, HashSet<usize>) {
        let window = self.factuals.config.firm.supply_window_days;
        let mut served = HashSet::new();
        let mut profitable = HashSet::new();
        for id in &self.market.firms {
            let Some(firm) = self.actors.firms.get(id).filter(|firm| !firm.is_dead()) else {
                continue;
            };
            for good in firm.produced_goods(&self.factuals) {
                if firm.supplies(&self.factuals, good, window) {
                    served.insert(good);
                    if firm.made_a_profit() {
                        profitable.insert(good);
                    }
                }
            }
        }
        (served, profitable)
    }

    /// # Idle Short Goods
    ///
    /// Goods buyers are short of that no firm is supplying.
    ///
    /// A good counts when its shortage pressure, see
    /// [`crate::game::market::MarketGood::shortage_pressure`], is at least
    /// `market.pressure_select_min`, an [`ProcessTag::Industrial`] process
    /// puts it out first, and it is not in the first set of
    /// [`Self::supplied_goods`]. Returns those goods.
    fn idle_short_goods(&self) -> HashSet<usize> {
        let least = self.factuals.config.market.pressure_select_min;
        let (served, _) = self.supplied_goods();
        self.market
            .goods
            .iter()
            .filter(|(good, row)| row.shortage_pressure >= least && !served.contains(*good))
            .filter(|(good, _)| {
                self.factuals.processes.values().any(|process| {
                    process.process_tags.iter().any(|tag| matches!(tag, ProcessTag::Industrial))
                        && process.outputs.first().is_some_and(|output| output.good == **good)
                })
            })
            .map(|(&good, _)| good)
            .collect()
    }

    /// # Worked Labor
    ///
    /// The labor goods some listed pop has a job line for.
    ///
    /// A job line counts when its process is labor, see
    /// [`crate::game::process::Process::is_labor`], whatever its target, and
    /// each output of that process other than time is added. Returns those
    /// goods.
    pub(crate) fn worked_labor(&self) -> HashSet<usize> {
        let mut goods = HashSet::new();
        for pop in self.market.pops.iter().filter_map(|id| self.actors.pops.get(id)) {
            for line in &pop.job.lines {
                let Some(process) = self.factuals.get_process(line.process).filter(|process| process.is_labor()) else {
                    continue;
                };
                goods.extend(process.outputs.iter().map(|output| output.good).filter(|&good| good != TIME));
            }
        }
        goods
    }

    /// # Add Firm Lines
    ///
    /// Lets live firms take on another production line.
    ///
    /// Each live firm on the market, lowest id first, draws once from a
    /// generator seeded by the turn. A firm that made a profit today and
    /// runs `n` lines tries with the chance
    /// `firm.add_line_chance * firm.add_line_factor^(n - 1)`. A firm that
    /// did not make a profit today tries too when its
    /// [`Firm::profit_surplus`] is above 0 and some good is in
    /// [`Self::idle_short_goods`], and then only lines whose first output is
    /// such a good are drawn from. Its spare coin
    /// is its purse at market prices less what its first line's next run
    /// costs to buy, [`Firm::first_line_cost`], and less its
    /// [`Firm::reserve_target`], so a new line never takes the coin the
    /// first line needs, and no more than `firm.found_viable_days` days of
    /// its free profit surplus, [`Firm::free_surplus`]: a new line is a loss
    /// at first, so it is paid for out of profit and not out of the purse
    /// or the other lines' sales. Of the candidates from [`line_candidates`], those
    /// whose good has demand and whose cost fits the spare coin are drawn
    /// from by weight. A good has demand when the units a day the firm's own
    /// lines spend of it, plus what buyers sought past what was offered or
    /// sold, reach `firm.line_demand_share` of one starting run's output and
    /// are above 0. The one drawn is added as a line at
    /// `firm.found_target` runs, the size a new firm starts at, and may
    /// shrink from there to `firm.min_line_target`. The pick is logged on
    /// [`Firm::line_log`]. The firm keeps its owners and no pop is split
    /// off. A firm adds at most one line a day. The per-line factor stands
    /// in for a managerial cost that will later rise with each line.
    ///
    /// When the firm cannot pay for a line itself, its largest owner may:
    /// a firm whose owner has spare coin, its principal holding less
    /// `pop.starting_coin_days` of its day savings, tries at the same
    /// chance. Of the candidates with demand whose first output is in
    /// [`Self::reinvest_goods`], those whose cost fits
    /// `firm.owner_reinvest_share` of that spare coin are drawn from by
    /// weight. The owner pays the line's cost into the firm, where it is
    /// kept in [`Firm::line_fund`] for the new line, and the payment is
    /// logged on [`Market::reinvestments`]. The owner keeps its one firm.
    pub(crate) fn add_firm_lines(&mut self) {
        let config = &self.factuals.config.firm;
        if config.add_line_chance <= 0.0 {
            return;
        }
        let target = config.found_target;
        let reinvest_share = config.owner_reinvest_share;
        let reserve_days = self.factuals.config.pop.starting_coin_days;
        let principal = self.market.principal();
        let idle_short = self.idle_short_goods();
        let reinvest_goods = self.reinvest_goods();
        let worked = self.worked_labor();
        let floors = self.labor_floors();
        let mut rng = StdRng::seed_from_u64(self.turn ^ 0x0ADD_11E5);
        let mut ids: Vec<usize> = self.market.firms.iter().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(firm) = self.actors.firms.get(&id).filter(|firm| !firm.is_dead()) else {
                continue;
            };
            let roll = rng.r#gen::<f64>();
            // A firm still settling in adds no line, and its owner pays in
            // for none, see [`Firm::settling`].
            if firm.production_line.is_empty() || firm.settling {
                continue;
            }
            // A firm that did not make a profit today may still add a line
            // for a good nobody is supplying, when its smoothed profit is
            // positive. That line is paid out of the same surplus.
            let relaxed = !firm.made_a_profit();
            let self_funds = !(relaxed && (idle_short.is_empty() || firm.profit_surplus() <= 0.0));
            // Its owner may pay in for a line that makes a good buyers have
            // gone short of.
            let owner = self.market.owners_of(OwnershipSubject::Firm(id)).first().copied();
            let owner_budget = match (owner.and_then(|pop| self.actors.pops.get(&pop)), principal) {
                (Some(pop), Some(principal)) => {
                    reinvest_share * (pop.holding(principal) - reserve_days * pop.day_savings(&self.market)).max(0.0)
                }
                _ => 0.0,
            };
            let owner_funds = owner_budget > 0.0 && !reinvest_goods.is_empty();
            if !self_funds && !owner_funds {
                continue;
            }
            let all = line_candidates_worked(firm, &self.factuals, &self.market, &worked, &floors);
            let share = self.factuals.config.firm.line_demand_share;
            let wanted = |row: &&LineCandidate| row.demand > 1e-9 && row.demand + 1e-9 >= share * row.run_output;
            // The largest gap among the wanted candidates, over one run's
            // output and held to 1, raises the chance.
            let gap_ratio = all
                .iter()
                .filter(wanted)
                .map(|row| if row.run_output > 1e-9 { (row.demand_market / row.run_output).min(1.0) } else { 0.0 })
                .fold(0.0, f64::max);
            if roll >= add_line_chance(&self.factuals, firm.production_line.len(), gap_ratio) {
                continue;
            }
            // A new line is a loss at first, so its cost comes out of the
            // profit the firm's other lines clear, not out of the purse or
            // its sales: at most `found_viable_days` days of the free
            // surplus, and no more than the purse spare above the first
            // line and the reserve.
            let above_reserve = firm_purse(firm, &self.market, &self.factuals)
                - firm.first_line_cost(&self.factuals, &self.market)
                - firm.reserve_target;
            // A new line needs every input it spends or keeps to be had: on
            // offer, made, worked to order or already held, and none the firm
            // is chronically short of, see [`inputs_obtainable`].
            let market = &self.market;
            let obtainable = |row: &LineCandidate| {
                self.factuals
                    .get_process(row.process)
                    .is_some_and(|process| inputs_obtainable(process, target, Some(firm), market, Some(&worked), &self.factuals))
            };
            let spare = above_reserve
                .min(firm.free_surplus(self.factuals.config.firm.line_ramp_days)
                    * self.factuals.config.firm.found_viable_days);
            let factuals = &self.factuals;
            let makes = |row: &LineCandidate, goods: &HashSet<usize>| {
                factuals
                    .get_process(row.process)
                    .and_then(|process| process.outputs.first())
                    .is_some_and(|output| goods.contains(&output.good))
            };
            let mut viable: Vec<LineCandidate> = if self_funds && spare > 0.0 {
                all.iter()
                    .filter(wanted)
                    .filter(|row| row.cost <= spare + 1e-9)
                    .filter(|row| !relaxed || makes(row, &idle_short))
                    .filter(|row| obtainable(row))
                    .copied()
                    .collect()
            } else {
                Vec::new()
            };
            let mut owner_paid = false;
            // The firm's own reserve is funded before its owner pays in for
            // a new line.
            if viable.is_empty() && owner_funds && above_reserve >= 0.0 {
                viable = all
                    .iter()
                    .filter(wanted)
                    .filter(|row| row.cost <= owner_budget + 1e-9)
                    .filter(|row| makes(row, &reinvest_goods))
                    .filter(|row| obtainable(row))
                    .copied()
                    .collect();
                owner_paid = true;
            }
            let Some(pick) = pick_line(&viable, &mut rng) else {
                continue;
            };
            let process = pick.process;
            let all_total: f64 = all.iter().map(|row| row.weight).sum();
            let all_top = all.iter().map(|row| row.weight).fold(0.0, f64::max);
            let chosen = *viable.iter().find(|row| row.process == process).expect("pick is viable");
            let good = factuals.get_process(process).and_then(|row| row.outputs.first()).map_or(0, |row| row.good);
            let paid = match (owner_paid, owner, principal) {
                (true, Some(pop), Some(principal)) => {
                    let payer = self.actors.pops.get_mut(&pop).expect("owner is present");
                    let amount = chosen.cost.min(payer.holding(principal)).max(0.0);
                    payer.pay_out(principal, amount);
                    self.market.reinvestments.push(OwnerReinvestment {
                        turn: self.turn,
                        pop,
                        firm: id,
                        process,
                        good,
                        amount,
                    });
                    Some((principal, amount))
                }
                _ => None,
            };
            let firm = self.actors.firms.get_mut(&id).expect("firm is present");
            if let Some((principal, amount)) = paid {
                let row = firm.property.entry(principal).or_insert_with(FirmPRow::new);
                row.quantity += amount;
                firm.line_fund += amount;
                firm.owner_funded += amount;
            }
            firm.line_log.push(LineEvent {
                turn: self.turn,
                process,
                kind: LineEventKind::Added,
                relation: chosen.relation,
                share: pick.share,
                top_share: pick.top_share,
                pool: viable.len(),
                all_pool: all.len(),
                all_top_share: if all_total > 0.0 { all_top / all_total } else { 0.0 },
                reason: chosen.reason,
                roi: chosen.roi,
                profit_weight: chosen.profit_weight,
                relation_factor: chosen.relation_factor,
                security_factor: chosen.security_factor,
                demand_market: chosen.demand_market,
                demand_own: chosen.demand_own,
                demand_security: chosen.demand_security,
                idle_days: 0,
                loss_days: 0,
            });
            firm.production_line.push(ProductionLine {
                process,
                target: Some(target),
                inputs: self.factuals.get_process(process).map(crate::game::firm::optional_goods).unwrap_or_default(),
                attempted: 0.0,
                completed: 0.0,
            });
            firm.lines_added += 1;
            firm.line_age.insert(process, 0);
        }
    }

    /// # Reinvest Goods
    ///
    /// Goods an owner may pay into its own firm for a line that makes them.
    ///
    /// A good counts when an [`ProcessTag::Industrial`] process puts it out
    /// first and its market row is short: a shortage pressure of at least
    /// `market.pressure_select_min`, see
    /// [`crate::game::market::MarketGood::shortage_pressure`], or short today
    /// with no live firm supplying it, see [`Self::supplied_goods`]. Returns
    /// those goods.
    fn reinvest_goods(&self) -> HashSet<usize> {
        let least = self.factuals.config.market.pressure_select_min;
        let (served, _) = self.supplied_goods();
        self.market
            .goods
            .iter()
            .filter(|(good, row)| row.shortage_pressure >= least || (row.short_days > 0 && !served.contains(*good)))
            .filter(|(good, _)| {
                self.factuals.processes.values().any(|process| {
                    process.process_tags.iter().any(|tag| matches!(tag, ProcessTag::Industrial))
                        && process.outputs.first().is_some_and(|output| output.good == **good)
                })
            })
            .map(|(&good, _)| good)
            .collect()
    }

    /// # Merge Idle Owners
    ///
    /// Lets a pop whose firms have all died found again for a while, then
    /// merges it into a matching pop.
    ///
    /// A pop that holds shares and no live firm is idle, and the turn it
    /// first is idle goes on [`Market::idle_owners`]. A pop with a live firm
    /// leaves that list, and so does a pop that has left the market. Until
    /// `firm.owner_grace_days` pass, an idle pop keeps its shares and
    /// [`Self::found_firm`] lets it found again. After that it lets go of
    /// the dead firms' shares, and [`matching_pop`] picks the pop it
    /// merges into with [`Self::merge_into`]. A pop that matches none stays
    /// on the list and tries again the next day. A pop that still holds a
    /// live firm never merges. Coin only moves between listed pops, so the
    /// ledger books nothing.
    fn merge_idle_owners(&mut self) {
        let grace = u64::from(self.factuals.config.firm.owner_grace_days);
        let turn = self.turn;
        let mut ids: Vec<usize> = self.market.pops.iter().copied().collect();
        ids.sort_unstable();
        // Note who holds no live firm and who has one again.
        for &id in &ids {
            let held = self.market.firms_held_by(id);
            let live = held
                .iter()
                .any(|firm| self.actors.firms.get(firm).is_some_and(|firm| !firm.is_dead()));
            if live {
                self.market.idle_owners.remove(&id);
            } else if !held.is_empty() {
                self.market.idle_owners.entry(id).or_insert(turn);
            }
        }
        self.market.idle_owners.retain(|id, _| ids.contains(id));
        // Once the grace has passed, let go of the dead shares and merge.
        let mut due: Vec<usize> = self
            .market
            .idle_owners
            .iter()
            .filter(|&(_, &since)| turn.saturating_sub(since) >= grace)
            .map(|(&id, _)| id)
            .collect();
        due.sort_unstable();
        for id in due {
            if !self.actors.pops.contains_key(&id) {
                continue;
            }
            let held = self.market.firms_held_by(id);
            self.market.release_ownership(id, &held);
            let target = matching_pop(&self.actors.pops, &self.market, &self.factuals, id);
            if let Some(target) = target {
                self.merge_into(id, target);
                self.market.idle_owners.remove(&id);
            }
        }
    }

    /// # Split For Labor
    ///
    /// Splits households off pops to run a labor or craft that pays, and
    /// merges each new pop into a pop it matches.
    ///
    /// Nothing happens when `pop.labor_split_share` is 0. Each listed pop,
    /// lowest id first, counts its [`Pop::labor_split_wait`] down by one
    /// day, and a pop still waiting does not split. A pop splits when
    /// [`Pop::labor_to_split_for`] names a process and [`split_households`]
    /// finds households to split off, which takes `pop.split_min_households`
    /// households in the pop and leaves at least one. That process may be a labor or a craft the pop does not run,
    /// whether or not it already runs a labor line. A process that has taken
    /// `pop.labor_splits_per_day` splits today is full, and later pops pass
    /// it over (0 sets no limit). `labor_split_share` of its households, at
    /// least one, go to a new pop through [`Pop::split_off`], which takes
    /// their share of its coin and of its skills. The new pop runs the
    /// named process with one plan step of its time. A labor line draws the
    /// process's optional inputs, such as a skill, and a craft line draws
    /// none. A new labor keeps the old pop's craft, its first line that is not
    /// labor, with that line's target cut to the households that left,
    /// beside it; a pop with no craft gives the new pop only the labor line.
    /// A new craft runs alone, with an empty second line, so every pop that
    /// splits for that craft matches the same pop and the pops do not
    /// multiply by labor. The new pop joins the market and the actors with
    /// the next free id. The old pop waits `pop.labor_split_wait_days` before
    /// it may split again. The split is pushed onto [`Market::labor_splits`].
    ///
    /// The new pop then merges into the pop [`matching_pop`] names, if any.
    /// The target first takes the households through
    /// [`crate::game::household::Household::absorb`], and [`Pop::rescale`]
    /// brings its desire amounts and job targets to the new population. It
    /// then takes every good, coin included, through
    /// [`Pop::absorb_property`], and adds the population cap when both have
    /// one. The market unlists the merged pop with [`Market::unlist_merged`],
    /// and the actor is dropped. Coin only moves between listed pops, so
    /// the ledger books nothing.
    fn split_for_labor(&mut self) {
        let share = self.factuals.config.pop.labor_split_share;
        let wait = self.factuals.config.pop.labor_split_wait_days;
        let per_day = self.factuals.config.pop.labor_splits_per_day;
        let min_households = self.factuals.config.pop.split_min_households;
        if share == 0.0 {
            return;
        }
        let mut taken: HashMap<usize, u32> = HashMap::new();
        let mut full: HashSet<usize> = HashSet::new();
        let mut ids: Vec<usize> = self.market.pops.iter().copied().collect();
        ids.sort_unstable();
        let currencies = self.market.currencies.clone();
        let mut skills: Vec<usize> =
            self.factuals.goods.iter().filter(|(_, good)| good.is_skill()).map(|(&id, _)| id).collect();
        skills.sort_unstable();
        for id in ids {
            let Some(pop) = self.actors.pops.get_mut(&id) else {
                continue;
            };
            if pop.labor_split_wait > 0 {
                pop.labor_split_wait -= 1;
                continue;
            }
            let Some(process) = pop.labor_to_split_for(&self.factuals, &self.market, &full) else {
                continue;
            };
            let count = pop.demographics.household.count;
            let Some(households) = split_households(share, count, min_households) else {
                continue;
            };
            // A new labor keeps the craft of the households that leave, at their share of it. A new craft keeps no labor, so crafts do not multiply into one pop for each labor.
            let replaces_labor = self.factuals.processes[&process].is_labor();
            let craft = if replaces_labor { pop.craft_and_labor(&self.factuals).0 } else { None }.map(|index| {
                let mut line = pop.job.lines[index].clone();
                line.target = line.target.map(|target| target * households / count);
                line.attempted = 0.0;
                line.completed = 0.0;
                line
            });
            let removed = self.market.pop_removals().iter().map(|row| row.id);
            let new_id = self.actors.pops.keys().copied().chain(removed).max().unwrap_or(0) + 1;
            let pop = self.actors.pops.get_mut(&id).expect("splitting pop is present");
            pop.labor_split_wait = wait;
            let count = taken.entry(process).or_insert(0);
            *count += 1;
            if per_day > 0 && *count >= per_day {
                full.insert(process);
            }
            let mut worker = pop.split_off(new_id, households, &currencies, &skills);
            self.market.events.lock().unwrap().push(crate::game::market::SimEvent::Split { parent: id, child: new_id });
            let named = &self.factuals.processes[&process];
            let step = self.factuals.config.pop.plan_step_share * worker.time_grant(&self.factuals);
            let time_per = named.required_time();
            let iterations = if time_per > 0.0 { step / time_per } else { step };
            // A labor line may draw its optional inputs, such as a skill. A craft line draws none, like the pops' starting crafts.
            let optional: Vec<usize> = if replaces_labor {
                named.inputs.iter().filter(|input| input.is_optional()).map(|input| input.good).collect()
            } else {
                Vec::new()
            };
            let line = JobLine::new(process, Some(iterations), optional);
            let empty = JobLine::new(0, None, Vec::new());
            worker.job = match craft {
                Some(craft) => Job::new([craft, line]),
                None => Job::new([line, empty]),
            };
            self.market.pops.insert(new_id);
            self.actors.pops.insert(new_id, worker);
            let merged_into = matching_pop(&self.actors.pops, &self.market, &self.factuals, new_id);
            if let Some(target) = merged_into {
                self.merge_into(new_id, target);
            }
            self.market.labor_splits.push(LaborSplit {
                turn: self.turn,
                from: id,
                pop: new_id,
                households,
                process,
                merged_into,
            });
        }
    }

    /// # Merge Into
    ///
    /// Merges pop `id` into pop `target`, as [`Self::split_for_labor`]
    /// describes.
    ///
    /// The target takes the pop's goods, firm shares included, and its
    /// ownership rows, so every firm it held keeps a holder.
    fn merge_into(&mut self, id: usize, target: usize) {
        let pops = &mut self.actors.pops;
        let mut gone = pops.remove(&id).expect("merging pop is present");
        let into = pops.get_mut(&target).expect("merge target is present");
        into.pre_growth_population = into.demographics.total_population();
        into.demographics
            .household
            .absorb(&gone.demographics.household, gone.demographics.household.count);
        into.rescale();
        into.absorb_property(&mut gone);
        if let (Some(cap), Some(more)) = (into.population_cap.as_mut(), gone.population_cap) {
            *cap += more;
        }
        self.market.pass_ownership(id, target);
        self.market.unlist_merged(id, target);
    }
}

/// # Split Households
///
/// The households a pop of `count` splits off, or `None` when it splits none.
///
/// `share` is the share of `count` that leaves, at least one household,
/// and `min` is the fewest households a pop holds to split at all. A pop
/// under `min`, or one left with under one household after the split,
/// splits none. Labor splits and foundings both count their households
/// here, so neither takes more than `share` of a pop that meets `min`.
/// Returns the households that leave.

/// # Materials Offered
///
/// Whether every required spent input of `process` is on offer on `market`.
/// # Inputs Reachable
///
/// Whether every required destroyed or consumed input of `process` other
/// than time can be had: it is offered on `market` today, a live firm makes
/// it, see [`crate::game::market::MarketGood::makers`], or it is a labor good
/// in `worked`, see [`PlayState::worked_labor`], which a pop works to order.
/// A process with no such input needs nothing. Returns that.
fn inputs_reachable(process: &Process, market: &Market, worked: &HashSet<usize>) -> bool {
    process
        .inputs
        .iter()
        .filter(|input| {
            input.good != TIME && !input.is_optional() && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
        })
        .all(|input| {
            worked.contains(&input.good) || market.goods.get(&input.good).is_some_and(|row| row.offered > 0.0 || row.makers > 0)
        })
}

#[allow(dead_code)]
fn has_offered_input(process: &crate::game::process::Process, market: &Market) -> bool {
    let inputs: Vec<_> = process.inputs.iter().filter(|input| {
        input.good != crate::game::good::TIME
            && !input.is_optional()
            && matches!(input.input_type, crate::game::process::InputType::Destroyed | crate::game::process::InputType::Consumed)
    }).collect();
    !inputs.is_empty() && inputs.iter().all(|input| {
        market.goods.get(&input.good).is_some_and(|row| row.offered > 0.0)
    })
}

fn materials_offered(process: &crate::game::process::Process, market: &Market) -> bool {
    process.inputs.iter().filter(|input| {
        input.good != crate::game::good::TIME
            && !input.is_optional()
            && matches!(input.input_type, crate::game::process::InputType::Destroyed | crate::game::process::InputType::Consumed)
    }).all(|input| market.goods.get(&input.good).is_some_and(|row| row.offered > 0.0))
}


fn weighted_cost(items: &[(f64, f64, usize, usize)], rng: &mut impl Rng) -> Option<(f64, f64, usize, usize)> {
    let total: f64 = items.iter().map(|(weight, _, _, _)| weight.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let mut roll = rng.r#gen::<f64>() * total;
    for &row in items {
        roll -= row.0.max(0.0);
        if roll <= 0.0 {
            return Some(row);
        }
    }
    items.last().copied()
}

fn weighted_good(items: &[(f64, usize, usize)], rng: &mut impl Rng) -> Option<(f64, usize, usize)> {
    let total: f64 = items.iter().map(|(weight, _, _)| weight.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let mut roll = rng.r#gen::<f64>() * total;
    for &row in items {
        roll -= row.0.max(0.0);
        if roll <= 0.0 {
            return Some(row);
        }
    }
    items.last().copied()
}

fn split_households(share: f64, count: f64, min: f64) -> Option<f64> {
    if count < min {
        return None;
    }
    let households = (share * count).max(1.0);
    (count - households >= 1.0).then_some(households)
}

/// # Matching Pop
///
/// The pop that pop `id` matches, so the two can be one pop.
///
/// Two pops match when they share species, culture, religion, and
/// subsistence type,
/// both or neither have a population cap, both are listed on `market` or
/// neither is, neither holds a firm share on `market`, and their job lines
/// run the same set of processes, in any order. A line whose process is not
/// in `factuals` runs none. The other pop needs at least one household. A lower id wins among matches.
/// Returns that pop's id, or `None` when no pop matches.
fn matching_pop(
    pops: &HashMap<usize, Pop>,
    market: &Market,
    factuals: &Factuals,
    id: usize,
) -> Option<usize> {
    let job_set = |pop: &Pop| {
        let mut set: Vec<usize> = pop
            .job
            .lines
            .iter()
            .map(|line| line.process)
            .filter(|&process| factuals.get_process(process).is_some())
            .collect();
        set.sort_unstable();
        set.dedup();
        set
    };
    let pop = &pops[&id];
    if market.holds_shares(id) {
        return None;
    }
    let listed = market.pops.contains(&id);
    let jobs = job_set(pop);
    pops.values()
        .filter(|other| {
            other.id != id
                && other.demographics.household.count >= 1.0
                && other.demographics.species == pop.demographics.species
                && other.demographics.culture == pop.demographics.culture
                && other.demographics.religion == pop.demographics.religion
                && other.subsistence_type == pop.subsistence_type
                && other.population_cap.is_some() == pop.population_cap.is_some()
                && market.pops.contains(&other.id) == listed
                && !market.holds_shares(other.id)
                && job_set(other) == jobs
        })
        .map(|other| other.id)
        .min()
}

/// # Add Line Chance
///
/// The chance a day that a firm running `lines` lines tries to add one.
///
/// `factuals` supplies the `firm` keys. The base is `firm.add_line_chance`
/// times `firm.add_line_factor` once per line past the first, and a firm with
/// no line counts as one. `gap_ratio` is the largest gap among its wanted
/// candidates over one run's output, held to 1, and raises the base by one
/// plus `firm.line_gap_boost` times it, so a big gap is answered sooner. The
/// chance is never over `firm.add_line_chance_max`, or the base when that
/// is higher. Returns that chance.
fn add_line_chance(factuals: &Factuals, lines: usize, gap_ratio: f64) -> f64 {
    let config = &factuals.config.firm;
    let base = config.add_line_chance * config.add_line_factor.powi(lines.saturating_sub(1).min(i32::MAX as usize) as i32);
    let boosted = base * (1.0 + config.line_gap_boost.max(0.0) * gap_ratio.clamp(0.0, 1.0));
    boosted.min(config.add_line_chance_max.max(base))
}

/// # Line Candidate
///
/// One process a live firm could add as a line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LineCandidate {
    /// The process the line would run.
    pub process: usize,
    /// Pick weight: the selection weight times the relatedness times the
    /// security factor.
    pub weight: f64,
    /// Coin a day the line clears, see [`line_margin`].
    pub margin: f64,
    /// Coin a day the line puts in, see [`line_terms`].
    pub spend: f64,
    /// Coin the line spends over `firm.found_viable_days` days at
    /// `firm.found_target` runs, see [`founding_cost`].
    pub cost: f64,
    /// The relatedness weight, see [`line_relation`]. `None` is unrelated.
    pub relation: Option<f64>,
    /// Units a day of the line's first output that the firm's own lines
    /// spend, plus what buyers sought past what was offered or sold.
    pub demand: f64,
    /// Units the line puts out of that first output at `firm.found_target`
    /// runs.
    pub run_output: f64,
    /// The weight's selection part: its score in
    /// [`crate::game::market::selection_scores`] across the firm's
    /// candidates, squared.
    pub profit_weight: f64,
    /// The return on cost behind it: margin over spend.
    pub roi: f64,
    /// The weight's relatedness part: the product of the ties that hold, or
    /// 1 when unrelated.
    pub relation_factor: f64,
    /// The weight's security part: one plus `firm.security_weight` times the
    /// firm's shortfall in the goods the line makes that its lines spend,
    /// plus `firm.chronic_security_weight` when it makes an input the firm is
    /// chronically short of.
    pub security_factor: f64,
    /// The good's demand gap a day, see [`Market::demand_gap`].
    pub demand_market: f64,
    /// Units a day the firm's own lines spend of the line's good.
    pub demand_own: f64,
    /// Units a day the firm sought of the line's good and did not get.
    pub demand_security: f64,
    /// What justifies the line: the security shortfall when it reaches the
    /// demand share, else own use when it does, else the market.
    pub reason: LineReason,
}

/// # Line Pick
///
/// A draw from [`pick_line`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LinePick {
    /// The process drawn.
    pub process: usize,
    /// Share of the pool's weight the drawn candidate held.
    pub share: f64,
    /// Share of the pool's weight its heaviest candidate held.
    pub top_share: f64,
}

/// # Pick Line
///
/// Draws one of `candidates` with `rng`, each in proportion to its weight.
///
/// A weight below 0 counts as 0. Returns the drawn process with its share of
/// the total weight and the heaviest candidate's share, or `None` when no
/// weight is above 0.
fn pick_line(candidates: &[LineCandidate], rng: &mut impl Rng) -> Option<LinePick> {
    let total: f64 = candidates.iter().map(|row| row.weight.max(0.0)).sum();
    if total <= 0.0 {
        return None;
    }
    let top = candidates.iter().map(|row| row.weight.max(0.0)).fold(0.0, f64::max);
    let mut roll = rng.r#gen::<f64>() * total;
    let drawn = candidates
        .iter()
        .find(|row| {
            roll -= row.weight.max(0.0);
            roll <= 0.0
        })
        .or(candidates.last())?;
    Some(LinePick { process: drawn.process, share: drawn.weight.max(0.0) / total, top_share: top / total })
}

/// # Give Owner Labor
///
/// Switches a firm's owner pop to the labor the firm's first line spends.
///
/// `owner` is the pop that owns the firm, `process` the firm's first line
/// and `target` its starting runs. `factuals` supplies the processes and
/// `pop.plan_step_share`. The labor is the required input of `process`
/// that a labor process puts out with the largest amount a run, the first
/// listed on a tie; the labor process is the lowest id one whose first
/// output is that good. Its runs are what the line spends at `target` runs
/// over what one labor run puts out, at most `pop.plan_step_share` of the
/// owner's time over the labor's time a run, as a labor split gets. The
/// line draws the labor's optional inputs.
///
/// The line goes in the owner's first labor line, which it replaces, or
/// else its first empty slot, or else its last slot. The slot's sales
/// records start over. An owner that already works that labor, or a
/// process with no labor input, is left alone. The owner offers what it
/// makes, and the firm buys it before the open market.
fn give_owner_labor(owner: &mut Pop, factuals: &Factuals, process: usize, target: f64) {
    let Some(named) = factuals.get_process(process) else {
        return;
    };
    let mut labors: Vec<(&usize, &Process)> = factuals.processes.iter().filter(|(_, row)| row.is_labor()).collect();
    labors.sort_by_key(|(id, _)| **id);
    let mut picked: Option<(usize, &Process, f64)> = None;
    for input in named.inputs.iter().filter(|input| !input.is_optional() && input.good != TIME) {
        let found = labors
            .iter()
            .find(|(_, labor)| labor.outputs.first().is_some_and(|output| output.good == input.good));
        if let Some((id, labor)) = found {
            if picked.is_none_or(|(_, _, amount)| input.amount > amount) {
                picked = Some((**id, *labor, input.amount));
            }
        }
    }
    let Some((labor_id, labor, need)) = picked else {
        return;
    };
    let works = owner.job.lines.iter().any(|line| {
        line.process != 0
            && factuals
                .get_process(line.process)
                .and_then(|row| row.outputs.first())
                .zip(labor.outputs.first())
                .is_some_and(|(made, wanted)| made.good == wanted.good)
    });
    if works {
        return;
    }
    let labor_slot = owner
        .job
        .lines
        .iter()
        .position(|line| factuals.get_process(line.process).is_some_and(|row| row.is_labor()));
    let empty_slot = owner.job.lines.iter().position(|line| line.process == 0);
    let Some(slot) = labor_slot.or(empty_slot).or(owner.job.lines.len().checked_sub(1)) else {
        return;
    };
    let per_run = labor.outputs.first().map_or(0.0, |output| output.amount);
    let time_per = labor.required_time();
    let step = factuals.config.pop.plan_step_share * owner.time_grant(factuals);
    let most = if time_per > 0.0 { step / time_per } else { step };
    let iterations = if per_run > 0.0 { (target * need / per_run).min(most) } else { most };
    if iterations <= 0.0 {
        return;
    }
    let optional: Vec<usize> = labor.inputs.iter().filter(|input| input.is_optional()).map(|input| input.good).collect();
    owner.job.lines[slot] = JobLine::new(labor_id, Some(iterations), optional);
    if slot < 2 {
        owner.sell_through[slot] = None;
        owner.sold_per_time[slot] = None;
        owner.made_per_time[slot] = None;
        owner.craft_window[slot].clear();
        owner.craft_held[slot] = false;
        owner.line_bias[slot] = 0;
        owner.line_made[slot] = 0.0;
    }
}

/// # Line Candidates
///
/// The processes `firm` could add as a line, with their pick weights.
///
/// `factuals` supplies the processes and the `firm` config, and `market`
/// the prices, offers and unmet demand. A candidate is an industrial
/// process the firm does not run with an output, that the firm or its
/// market has unlocked, see [`crate::game::techtree::TechTree::is_process_open`],
/// whose first output is not
/// flooded (offered past twice what was sought and past 1), and whose
/// required destroyed or consumed inputs, at least one, are each on offer
/// on `market` or made by the firm. The managerial cost a day is
/// `firm.unrelated_line_cost` for a candidate with no relation to the
/// firm's lines, see [`line_relation`], and 0 otherwise. Its margin is
/// [`line_margin`] at `firm.found_target` runs, with that cost as the
/// wage and the units the firm's lines spend a day of each good as its own
/// use. A margin of at most `firm.found_min_margin` drops the candidate.
/// The margin counts the units the firm sought of the line's good and did
/// not get as sold to the firm itself, beside its planned own use. Its
/// weight is its score squared in [`crate::game::market::selection_scores`]
/// across all the candidates, see [`select_terms`], times the product of the
/// ties that hold, see [`LineTies::factor`], or times 1 when unrelated, times
/// the security factor, one plus `firm.security_weight` times the largest
/// shortfall the firm has in a good the candidate makes and its lines spend,
/// plus `firm.chronic_security_weight` when the candidate makes an input the
/// firm is chronically short of, see [`Firm::chronic`]. Its cost is
/// [`founding_cost`] over `firm.found_viable_days` with that cost as the
/// wage. Its demand is the units a day the firm's lines spend of its first
/// output, or the units a day the firm sought of it and did not get if that
/// is more, plus the good's demand gap, see [`Market::demand_gap`]; the
/// caller compares it with the output of `firm.found_target` runs. Labor is
/// priced at the market. Returns the candidates, lowest process id first.
pub(crate) fn line_candidates(firm: &Firm, factuals: &Factuals, market: &Market) -> Vec<LineCandidate> {
    line_candidates_worked(firm, factuals, market, &HashSet::new(), &HashMap::new())
}

/// # Line Candidates Worked
///
/// [`line_candidates`], where a labor good in `worked` counts as one the
/// market can supply even on a day nobody offers it.
///
/// Labor is made to order: a pop with a job line for it works more of it
/// when firms bid, so a line that needs it is not out of reach because no
/// firm bid for it the day before. See [`PlayState::worked_labor`]. A labor
/// input costs at least its floor in `floors`, see
/// [`PlayState::labor_floors`].
pub(crate) fn line_candidates_worked(
    firm: &Firm, factuals: &Factuals, market: &Market, worked: &HashSet<usize>, floors: &HashMap<usize, f64>,
) -> Vec<LineCandidate> {
    let config = &factuals.config.firm;
    let target = config.found_target;
    let running: HashSet<usize> = firm.production_line.iter().map(|line| line.process).collect();
    let made = firm.produced_goods(factuals);
    let firm_lines: Vec<&Process> = firm
        .production_line
        .iter()
        .filter_map(|line| factuals.get_process(line.process))
        .collect();
    let mut own_use: HashMap<usize, f64> = HashMap::new();
    for line in &firm.production_line {
        let Some(process) = factuals.get_process(line.process) else {
            continue;
        };
        let runs = line.target.unwrap_or(line.attempted).max(0.0);
        for input in &process.inputs {
            if input.good != TIME
                && !input.is_optional()
                && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
            {
                *own_use.entry(input.good).or_insert(0.0) += runs * input.amount;
            }
        }
    }
    // What the firm would buy from its own line: the larger of its lines'
    // planned use and what it sought of the good and did not get.
    let own_buy: HashMap<usize, f64> = own_use
        .iter()
        .map(|(&good, &units)| (good, units.max(firm.input_gap_units(good))))
        .collect();
    let chronic_inputs = firm.chronic_inputs();
    let mut ids: Vec<usize> = factuals.processes.keys().copied().collect();
    ids.sort_unstable();
    let mut candidates = Vec::new();
    let mut terms = Vec::new();
    for id in ids {
        let process = &factuals.processes[&id];
        if running.contains(&id)
            || !process.process_tags.iter().any(|tag| matches!(tag, ProcessTag::Industrial))
            || !factuals.tech_tree.is_process_open(process, &[&firm.tech, &market.tech])
        {
            continue;
        }
        let Some(output) = process.outputs.first() else {
            continue;
        };
        let flooded = market
            .goods
            .get(&output.good)
            .is_some_and(|row| row.offered > row.sought * 2.0 && row.offered > 1.0);
        if flooded {
            continue;
        }
        let spent: Vec<usize> = process
            .inputs
            .iter()
            .filter(|input| {
                input.good != TIME
                    && !input.is_optional()
                    && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
            })
            .map(|input| input.good)
            .collect();
        let reachable = !spent.is_empty()
            && spent.iter().all(|good| {
                made.contains(good)
                    || worked.contains(good)
                    || market.goods.get(good).is_some_and(|row| row.offered > 0.0)
            });
        if !reachable {
            continue;
        }
        let ties = line_relation(process, &firm_lines, factuals);
        let wage = if ties.is_none() { config.unrelated_line_cost } else { 0.0 };
        let (revenue, spend) = line_terms(process, target, market, factuals, wage, &own_buy, floors);
        let margin = revenue - spend;
        if margin <= config.found_min_margin {
            continue;
        }
        let (_, roi) = profit_weight(margin, spend);
        let relation_factor = ties.map_or(1.0, |ties| ties.factor(factuals));
        let cost = founding_cost(process, target, market, factuals, wage, config.found_viable_days);
        let demand_market = market.demand_gap(output.good, config.select_want_weight);
        let demand_own = own_use.get(&output.good).copied().unwrap_or(0.0);
        // A good the firm's lines spend and the firm struggles to buy.
        let mut shortfall: f64 = 0.0;
        let mut demand_security = 0.0;
        for row in process.outputs.iter().filter(|row| row.good != TIME) {
            if own_use.contains_key(&row.good) {
                shortfall = shortfall.max(firm.input_shortfall(row.good));
                demand_security += firm.input_gap_units(row.good);
            }
        }
        let chronic = process.outputs.iter().any(|row| chronic_inputs.contains(&row.good));
        let security_factor =
            1.0 + config.security_weight * shortfall + if chronic { config.chronic_security_weight } else { 0.0 };
        let run_output = target * output.amount;
        let bar = config.line_demand_share * run_output;
        let reason = if shortfall > 0.0 && demand_security > 1e-9 && demand_security + 1e-9 >= bar {
            LineReason::Security
        } else if demand_own > 1e-9 && demand_own + 1e-9 >= bar {
            LineReason::Own
        } else {
            LineReason::Market
        };
        let market_row = market.goods.get(&output.good);
        terms.push(crate::game::market::SelectTerms {
            profit: margin,
            spend,
            salability: market_row.map_or(0.5, |row| row.salability.clamp(0.0, 1.0)),
            gap_runs: if run_output > 1e-9 { demand_market / run_output } else { 0.0 },
            pressure: crate::game::market::pressure_factor(
                market_row.map_or(0.0, |row| row.shortage_pressure),
                &factuals.config.market,
            ),
        });
        candidates.push(LineCandidate {
            process: id,
            weight: relation_factor * security_factor,
            margin,
            spend,
            cost,
            relation: ties.map(|ties| ties.factor(factuals)),
            demand: demand_market + demand_own.max(demand_security),
            run_output,
            profit_weight: 0.0,
            roi,
            relation_factor,
            security_factor,
            demand_market,
            demand_own,
            demand_security,
            reason,
        });
    }
    // The selection part of each weight is its score squared across this
    // set, see [`crate::game::market::selection_scores`].
    let scores = crate::game::market::selection_scores(&terms, config.select_cap_ratio, config.select_gap_runs_max);
    for (row, score) in candidates.iter_mut().zip(scores) {
        row.profit_weight = crate::game::market::selection_weight(score);
        row.weight *= row.profit_weight;
    }
    candidates
}

/// # Line Relation
///
/// How closely `process` ties to the lines `firm` runs.
///
/// `lines` are the processes of the firm's other lines, and `factuals`
/// supplies the goods and the `firm` weights. Each
/// tie that holds gives its weight: `firm.related_input_weight` when an
/// output of `process` is a required input of a firm line,
/// `firm.related_output_weight` when a required input of `process` is an
/// output of a firm line, `firm.related_tag_weight` when `process` shares
/// a process tag other than industrial with a firm line or an output good
/// category with a firm output, and `firm.related_shared_weight` when
/// `process` and a firm line both spend a good (a required destroyed or
/// consumed input, not shared capital) other than time. A
/// missing process ties nothing. Ties that hold are kept apart so their
/// weights multiply, see [`LineTies::factor`]. Returns them, or `None` when
/// no tie holds.
pub(crate) fn line_relation(process: &Process, lines: &[&Process], factuals: &Factuals) -> Option<LineTies> {
    let required = |row: &Process| -> HashSet<usize> {
        row.inputs
            .iter()
            .filter(|input| input.good != TIME && !input.is_optional())
            .map(|input| input.good)
            .collect()
    };
    // Only goods a run spends count for the shared tie. Capital such as a
    // tool is common to every industrial process and ties nothing.
    let spent = |row: &Process| -> HashSet<usize> {
        row.inputs
            .iter()
            .filter(|input| {
                input.good != TIME
                    && !input.is_optional()
                    && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
            })
            .map(|input| input.good)
            .collect()
    };
    let outputs = |row: &Process| -> HashSet<usize> {
        row.outputs.iter().filter(|output| output.good != TIME).map(|output| output.good).collect()
    };
    let categories = |row: &Process| -> HashSet<String> {
        row.outputs
            .iter()
            .filter_map(|output| factuals.get_good(output.good))
            .flat_map(|good| good.categories.iter().cloned())
            .collect()
    };
    let tags = |row: &Process| -> Vec<std::mem::Discriminant<ProcessTag>> {
        row.process_tags
            .iter()
            .filter(|tag| !matches!(tag, ProcessTag::Industrial))
            .map(std::mem::discriminant)
            .collect()
    };
    let mut ties = LineTies::default();
    let made = outputs(process);
    let needs = required(process);
    let uses = spent(process);
    let kinds = tags(process);
    let groups = categories(process);
    for &line in lines {
        ties.input |= !made.is_disjoint(&required(line));
        ties.output |= !needs.is_disjoint(&outputs(line));
        ties.tag |= tags(line).iter().any(|kind| kinds.contains(kind)) || !groups.is_disjoint(&categories(line));
        ties.shared |= !uses.is_disjoint(&spent(line));
    }
    ties.any().then_some(ties)
}

/// # Line Ties
///
/// Which ties join a candidate line to a firm's lines, see
/// [`line_relation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LineTies {
    /// The candidate makes a required input of a firm line.
    pub input: bool,
    /// The candidate needs a good a firm line makes.
    pub output: bool,
    /// The candidate shares a process tag other than industrial, or an
    /// output good category, with a firm line.
    pub tag: bool,
    /// The candidate spends a good a firm line also spends.
    pub shared: bool,
}

impl LineTies {
    /// Whether any tie holds.
    pub(crate) fn any(&self) -> bool {
        self.input || self.output || self.tag || self.shared
    }

    /// # Factor
    ///
    /// The pick weight factor of these ties.
    ///
    /// `factuals` supplies `firm.related_input_weight`,
    /// `firm.related_output_weight`, `firm.related_tag_weight` and
    /// `firm.related_shared_weight`. Each tie that holds multiplies the
    /// factor by its weight, once however many lines it joins. No tie is 1.
    /// Returns the product.
    pub(crate) fn factor(&self, factuals: &Factuals) -> f64 {
        let config = &factuals.config.firm;
        let mut factor = 1.0;
        if self.input {
            factor *= config.related_input_weight;
        }
        if self.output {
            factor *= config.related_output_weight;
        }
        if self.tag {
            factor *= config.related_tag_weight;
        }
        if self.shared {
            factor *= config.related_shared_weight;
        }
        factor
    }
}

/// # Profit Weight
///
/// The part of a pick weight that comes from how much a line earns.
///
/// `margin` is what the line clears a day and `spend` what it puts in a day:
/// its inputs, the wear on its capital and its managerial cost. The return
/// on cost is `margin / spend`, with `spend` at least a millionth. The
/// weight is its natural log of one plus that return, at least 0.01. A thin
/// margin on a dear good gets little weight, and a return of 100 weighs only
/// about four and a half times one of 1.7, so the price spread cannot swamp
/// the other factors. Returns the weight and the return on cost.
pub(crate) fn profit_weight(margin: f64, spend: f64) -> (f64, f64) {
    let roi = margin / spend.max(1e-6);
    ((1.0 + roi.max(0.0)).ln().max(0.01), roi)
}

/// # Founding Cost
///
/// What a new firm spends to run `process` for `days` days at its least
/// output.
///
/// `target` is the runs a day, `market` prices the inputs, `factuals`
/// chooses the buy steps, and `wage` is the owner wage a day. The first
/// day buys every required input of `target` runs into an empty firm, see
/// [`purchase_cost`]. The capital and factor inputs bought then are kept,
/// so each later day buys only the rest. Every day also pays `wage`. Days
/// of 0 cost nothing. Returns that cost.
fn founding_cost(
    process: &Process, target: f64, market: &Market, factuals: &Factuals, wage: f64, days: f64,
) -> f64 {
    if days <= 0.0 {
        return 0.0;
    }
    let empty = Firm::new(0, String::new());
    let first = purchase_cost(&empty, process, market, factuals, target);
    let mut stocked = Firm::new(0, String::new());
    for input in &process.inputs {
        let kept = match input.input_type {
            InputType::Capital => target * input.amount,
            InputType::Factor => input.amount,
            _ => continue,
        };
        if input.is_optional() || input.good == TIME {
            continue;
        }
        stocked.property.insert(input.good, FirmPRow::new().with_quantity(kept));
    }
    let later = purchase_cost(&stocked, process, market, factuals, target);
    first + (days - 1.0).max(0.0) * later + days * wage
}

/// # Founding Margin
///
/// What a new firm would clear a day running `process` at its least output.
///
/// `target` is the runs a day, `market` prices the goods, and `wage` is
/// the owner wage a day. Each output other than [`TIME`] is expected to
/// sell only as much as the market has averaged leaving unbought, its
/// [`crate::game::market::MarketGood::unmet`], up to `target` times its amount; that much at
/// today's price is the expected revenue. The cost of the required inputs a
/// run spends comes from [`line_value`] and is paid on all `target` runs.
/// The capital the runs keep, `target` times each required
/// [`InputType::Capital`] amount, depreciates a day by its cost at `market`
/// over [`crate::game::firm::capital_life_days`] of its good's decay rate. `factuals` supplies
/// the rates, and a good it lacks or that does not rot does not depreciate.
/// The margin is the expected revenue less `target` times the cost, that
/// depreciation and `wage`. Returns that margin.
fn founding_margin(
    process: &Process, target: f64, market: &Market, factuals: &Factuals, wage: f64, floors: &HashMap<usize, f64>,
) -> f64 {
    line_margin(process, target, market, factuals, wage, &HashMap::new(), floors)
}

/// # Line Margin
///
/// What a line running `process` at `target` runs would clear a day.
///
/// This is [`founding_margin`] with each output also selling to the owner:
/// `own_use` holds the units a day of each good the owner's other lines
/// spend, and those count as sold beside the market's unmet demand, still
/// up to `target` times the output's amount. `floors` holds the least each
/// labor input costs, see [`PlayState::labor_floors`]. Returns that margin.
fn line_margin(
    process: &Process, target: f64, market: &Market, factuals: &Factuals, wage: f64,
    own_use: &HashMap<usize, f64>, floors: &HashMap<usize, f64>,
) -> f64 {
    let (revenue, spend) = line_terms(process, target, market, factuals, wage, own_use, floors);
    revenue - spend
}

/// # Select Terms
///
/// One candidate's terms for [`crate::game::market::selection_scores`]: a
/// line running `process` at `target` runs.
///
/// Profit and spend come from [`line_terms`] with `wage`, `own_use` and
/// `floors`. Salability is the first output's on `market`, or one half with
/// no row. The gap in runs is its demand gap, see [`Market::demand_gap`],
/// over `target` runs' output, and the pressure is its pressure factor, see
/// [`crate::game::market::pressure_factor`]. `factuals` supplies the keys.
/// Returns those terms.
fn select_terms(
    process: &Process, target: f64, market: &Market, factuals: &Factuals, wage: f64,
    own_use: &HashMap<usize, f64>, floors: &HashMap<usize, f64>,
) -> crate::game::market::SelectTerms {
    let (revenue, spend) = line_terms(process, target, market, factuals, wage, own_use, floors);
    let output = process.outputs.first();
    let row = output.and_then(|output| market.goods.get(&output.good));
    let run_output = output.map_or(0.0, |output| target * output.amount);
    let gap = output.map_or(0.0, |output| market.demand_gap(output.good, factuals.config.firm.select_want_weight));
    crate::game::market::SelectTerms {
        profit: revenue - spend,
        spend,
        salability: row.map_or(0.5, |row| row.salability.clamp(0.0, 1.0)),
        gap_runs: if run_output > 1e-9 { gap / run_output } else { 0.0 },
        pressure: crate::game::market::pressure_factor(row.map_or(0.0, |row| row.shortage_pressure), &factuals.config.market),
    }
}

/// # Line Terms
///
/// The revenue and the spend a day of a line running `process` at `target`
/// runs, behind [`line_margin`].
///
/// Each output other than [`TIME`] sells up to `target` times its amount:
/// its demand gap, see [`Market::demand_gap`], split with the firms that
/// make it, plus `own_use`. It sells at [`Market::expected_price`], which
/// counts what priced-out buyers bid. Spend is `target` times the cost of
/// the required inputs a run spends, each labor input at least at its floor
/// in `floors`, the wear on the capital the runs keep, and `wage`. The
/// wear is each required capital input's `target` times its amount at the
/// market price times its wear a run, [`crate::game::deal::wear_rate`] of
/// its good's working decay, its use wear, at least `deal.min_wear`: the
/// same wear deal settling charges a run, so lasting capital such as tools
/// is never free. Returns `(revenue, spend)`.
fn line_terms(
    process: &Process, target: f64, market: &Market, factuals: &Factuals, wage: f64,
    own_use: &HashMap<usize, f64>, floors: &HashMap<usize, f64>,
) -> (f64, f64) {
    let value = line_value(process, Some(market), factuals);
    let want_weight = factuals.config.firm.select_want_weight;
    let revenue: f64 = process
        .outputs
        .iter()
        .filter(|row| row.good != TIME)
        .map(|row| {
            let makers = market.goods.get(&row.good).map_or(0, |good| good.makers) as f64;
            let demand = market.demand_gap(row.good, want_weight) / (1.0 + makers)
                + own_use.get(&row.good).copied().unwrap_or(0.0);
            (target * row.amount).min(demand) * market.expected_price(row.good)
        })
        .sum();
    // Labor costs at least what the pops' time asks for it.
    let labor_lift: f64 = process
        .inputs
        .iter()
        .filter(|input| {
            input.good != TIME && !input.is_optional() && matches!(input.input_type, InputType::Destroyed | InputType::Consumed)
        })
        .map(|input| {
            floors.get(&input.good).map_or(0.0, |&floor| input.amount * (floor - market.price(input.good)).max(0.0))
        })
        .sum();
    let min_wear = factuals.config.deal.min_wear;
    let wear: f64 = process
        .inputs
        .iter()
        .filter(|input| matches!(input.input_type, InputType::Capital) && !input.is_optional())
        .map(|input| {
            let decay = factuals.goods.get(&input.good).map_or(0.0, |good| good.working_decay());
            target * input.amount * market.price(input.good).max(0.0) * crate::game::deal::wear_rate(decay, min_wear)
        })
        .sum();
    (revenue, target * (value.cost + labor_lift) + wear + wage)
}

/// # Merge Target
///
/// The pop that takes in dying pop `id`.
///
/// Candidates are the other pops in `pops` with at least one household,
/// listed on `market` exactly when `id` is. The most similar wins: same
/// species and culture, then same species, then same culture, then any.
/// A lower id breaks a tie. Returns that pop's id, or `None` when there is
/// no candidate.
fn merge_target(pops: &HashMap<usize, Pop>, market: &Market, id: usize) -> Option<usize> {
    let dying = &pops[&id];
    let listed = market.pops.contains(&id);
    let species = dying.demographics.species;
    let culture = dying.demographics.culture;
    pops.values()
        .filter(|pop| {
            pop.id != id
                && pop.demographics.household.count >= 1.0
                && market.pops.contains(&pop.id) == listed
        })
        .map(|pop| {
            let same_species = pop.demographics.species == species;
            let same_culture = pop.demographics.culture == culture;
            let rank = match (same_species, same_culture) {
                (true, true) => 3,
                (true, false) => 2,
                (false, true) => 1,
                (false, false) => 0,
            };
            (rank, std::cmp::Reverse(pop.id))
        })
        .max()
        .map(|(_, std::cmp::Reverse(target))| target)
}

/// # Largest Pop
///
/// The listed pop in `pops` with the most households, other than `except`.
///
/// A pop under one household is left out. A tie goes to the lowest id.
/// Returns that pop, or `None` when no listed pop is left.
fn largest_pop(pops: &HashMap<usize, Pop>, market: &Market, except: usize) -> Option<usize> {
    let mut best: Option<(f64, usize)> = None;
    for pop in pops.values() {
        let count = pop.demographics.household.count;
        if pop.id == except || count < 1.0 || !market.pops.contains(&pop.id) {
            continue;
        }
        let better = match best {
            None => true,
            Some((most, id)) => count > most || (count == most && pop.id < id),
        };
        if better {
            best = Some((count, pop.id));
        }
    }
    best.map(|(_, id)| id)
}

/// # Take Listed
///
/// Removes each id in `listed` from `all` and returns those values.
///
/// Ids are taken in ascending order. An id already absent is skipped.
fn take_listed<T>(all: &mut HashMap<usize, T>, listed: &HashSet<usize>) -> Vec<T> {
    let mut ids: Vec<usize> = listed.iter().copied().collect();
    ids.sort_unstable();
    let mut taken = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(value) = all.remove(&id) {
            taken.push(value);
        }
    }
    taken
}

#[cfg(test)]
mod coin_ledger_should {
    use std::collections::{HashMap, HashSet};

    use super::{founding_margin, split_households, PlayState};
    use crate::game::actor::Actor;
    use crate::game::actors::Actors;
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{Desire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::firm::{Firm, FirmPRow, ProductionLine};
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::household::Household;
    use crate::game::job::{Job, JobLine};
    use crate::game::ledger::{CoinFlows, CoinLedger};
    use crate::game::market::{FirmFounding, Market, MarketGood, OwnershipSubject};
    use crate::game::pop::{line_value, Pop};
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};
    use crate::game::scalingfactor::ScalingFactor;

    pub(super) const DUCKATS: usize = 1;
    pub(super) const BREAD: usize = 2;
    pub(super) const MINT: usize = 1;
    pub(super) const BAKE: usize = 2;

    fn good(id: usize, decay_rate: f64, tags: HashSet<GoodTag>) -> Good {
        Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 0.0,
            tags,
            categories: vec![],
        }
    }

    fn bread_desire() -> Desire {
        Desire {
            last_fill: Vec::new(),
            tier: 0,
            source: DemographicSource::Species(0),
            demo_desire_id: 1,
            priority: 0,
            target: vec![DesireTarget::new(BREAD, DesireTargetType::Consume, 1.0)],
            amount: 3.0,
            satisfaction: 0.0,
            category: None,
            effect: vec![],
            scalar: ScalingFactor::Household(1.0),
            decay: 1.0,
        }
    }

    fn pop(id: usize, process: usize, coins: f64) -> Pop {
        let mut pop = Pop::new(id);
        pop.demographics.household = Household::with_count(10.0);
        pop.job = Job::new([
            JobLine::new(process, None, Vec::new()),
            JobLine::new(0, None, Vec::new()),
        ]);
        pop.desires[0].push(bread_desire());
        pop.property.insert(DUCKATS, PopPRow::new(coins));
        pop
    }

    /// One pop mints Duckats, two bake bread, and an owned bakery holds 1000
    /// Duckats and 30 bread, about three days of what the pops eat. Its one
    /// line bakes, one run a day to start.
    /// Duckats decay at 0.001 a day. Nothing crosses the border.
    pub(super) fn closed_market() -> PlayState {
        let mut factuals = Factuals::new();
        // These pops hold ten households, so founding here splits one off and the sums stay small.
        factuals.config.firm.found_share = 0.1;
        factuals.config.pop.split_min_households = 0.0;
        factuals.goods.insert(TIME, good(TIME, 1.0, HashSet::new()));
        factuals.goods.insert(DUCKATS, good(DUCKATS, 0.001, HashSet::from([GoodTag::Money])));
        factuals.goods.insert(BREAD, good(BREAD, 0.0, HashSet::new()));
        factuals.processes.insert(
            MINT,
            Process::new(MINT, "make duckats", 0)
                .with_input(ProcessInput::new(TIME, 8.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(DUCKATS, 1.0, false)),
        );
        factuals.processes.insert(
            BAKE,
            Process::new(BAKE, "bake", 0)
                .with_input(ProcessInput::new(TIME, 2.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 1.0, false)),
        );
        let mut market = Market::new(1);
        market.currencies.push(DUCKATS);
        let mut actors = Actors::new();
        for pop in [pop(1, MINT, 50.0), pop(2, BAKE, 20.0), pop(3, BAKE, 20.0)] {
            market.pops.insert(pop.id);
            actors.pops.insert(pop.id, pop);
        }
        let mut firm = Firm::new(1, "bakery".into());
        firm.property.insert(DUCKATS, FirmPRow::new().with_quantity(1000.0));
        firm.property.insert(BREAD, FirmPRow::new().with_quantity(30.0));
        firm.production_line.push(ProductionLine {
            process: BAKE,
            target: Some(1.0),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        market.firms.insert(firm.id);
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(firm.id), 1, 1.0);
        actors.firms.insert(firm.id, firm);
        PlayState {
            factuals,
            market,
            actors,
            ledger: CoinLedger::default(),
            turn: 0,
            is_paused: false,
        }
    }

    /// [`closed_market`] with more buyers and a second way for bakers to earn.
    ///
    /// `buyers` more pops mint Duckats and bake nothing, so they buy their
    /// bread. Pops 2 and 3 bake on one line and mint on the other. Returns
    /// that state.
    pub(super) fn settle_market(buyers: usize) -> PlayState {
        let mut state = closed_market();
        for id in 4..4 + buyers {
            let buyer = pop(id, MINT, 20.0);
            state.market.pops.insert(id);
            state.actors.pops.insert(id, buyer);
        }
        for id in [2, 3] {
            state.actors.pop_mut(id).job = Job::new([
                JobLine::new(BAKE, None, Vec::new()),
                JobLine::new(MINT, None, Vec::new()),
            ]);
        }
        state
    }

    #[test]
    fn a_new_firm_draws_a_personality_and_takes_half_its_owner_s() {
        use crate::game::personality::Personality;
        let mut state = closed_market();
        let owner = Personality { aggression: 1.0, novelty: -1.0 };
        state.actors.pop_mut(2).personality = owner;
        state.turn = 7;
        let id = state.open_firm(2, 2, BREAD, 99, 10.0, false);
        let got = state.actors.firms[&id].personality;
        let want = Personality::drawn(7u64.rotate_left(32) ^ id as u64).inherit(&owner, 0.5);
        assert!((got.aggression - want.aggression).abs() < 1e-12);
        assert!((got.novelty - want.novelty).abs() < 1e-12);
        assert!(got.aggression > 0.0 && got.novelty < 0.0, "{got:?}");
    }

    #[test]
    fn a_new_firm_line_lists_its_process_s_optional_inputs() {
        use crate::game::process::{InputEffect, InputType, Process, ProcessInput, ProcessOutput};
        let mut state = closed_market();
        state.factuals.processes.insert(
            99,
            Process::new(99, "tooled bake", 0)
                .with_input(ProcessInput::new(77, 1.0, false, InputType::Capital, true).with_optional(InputEffect::Output(1.0)))
                .with_output(ProcessOutput::new(BREAD, 1.0, false)),
        );
        let id = state.open_firm(2, 2, BREAD, 99, 10.0, false);
        assert_eq!(state.actors.firms[&id].production_line[0].inputs, vec![77]);
    }

    #[test]
    fn balance_every_day_for_a_thousand_days() {
        let mut state = closed_market();
        let start: f64 = state.coin_holdings().values().sum();
        for _ in 0..1000 {
            state.advance_turn();
        }
        assert_eq!(state.ledger.days.len(), 1000);
        let mut total = CoinFlows::default();
        for (at, day) in state.ledger.days.iter().enumerate() {
            let flows = day.coins[&DUCKATS];
            assert!(flows.balances(), "day {at} is off by {}: {flows:?}", flows.imbalance());
            if at > 0 {
                let yesterday = state.ledger.days[at - 1].coins[&DUCKATS].closing;
                assert!((flows.opening - yesterday).abs() < 1e-9);
            }
            total.minted += flows.minted;
            total.decayed += flows.decayed;
            total.destroyed += flows.destroyed;
            total.pruned += flows.pruned;
            total.transfers += flows.transfers;
        }
        let end: f64 = state.coin_holdings().values().sum();
        // Every flow this run has was exercised.
        assert!(total.minted > 0.0);
        assert!(total.decayed > 0.0);
        assert!(total.transfers > 0.0);
        let expected = start + total.minted - total.decayed - total.destroyed - total.pruned;
        assert!(
            (end - expected).abs() <= 1e-9 * start.max(end),
            "{end} != {expected}"
        );
    }

    #[test]
    fn split_the_found_share_of_the_founders_households_off_to_own_a_new_firm() {
        // Pop 2 has ten households and the most spare coin. The new owner
        // takes the smaller of half of them and the owner-households cap
        // (2 by default) and the same share of what is left.
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.factuals.config.firm.found_share = 0.5;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100.0));
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        let owner = state.actors.pop(state.market.foundings[0].owner);
        assert_eq!(owner.demographics.household.count, 2.0);
        let paid = state.actors.firms[&state.market.foundings[0].firm].starting_capital.unwrap();
        assert!((owner.holding(DUCKATS) - (100.0 - paid) * 0.2).abs() < 1e-6);
        assert_eq!(state.actors.pop(2).demographics.household.count, 8.0);
    }

    /// Pop 2 has the most spare coin and `households` households, and the
    /// oven's bread is short, so a founding is ready as soon as the pop is
    /// allowed to found.
    fn founding_market(households: f64) -> PlayState {
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).demographics.household = Household::with_count(households);
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100.0));
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state
    }

    #[test]
    fn not_found_a_firm_from_a_pop_under_the_minimum_households() {
        // Ten households is under the default minimum of 25, so the pop
        // founds nothing, however much coin it holds. Twenty-five are enough.
        // The owner split is off so only the normal founding rule is read.
        let mut state = founding_market(10.0);
        state.factuals.config.pop.split_min_households = crate::game::config::POP_SPLIT_MIN_HOUSEHOLDS;
        state.factuals.config.firm.owner_split_found = false;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        assert_eq!(state.actors.pop(2).demographics.household.count, 10.0);
        state.actors.pop_mut(2).demographics.household = Household::with_count(25.0);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn split_no_more_than_the_found_share_off_a_founder_that_meets_the_minimum() {
        // Sixty households found with a tenth, capped at the owner-households
        // default of 2: two leave, fifty-eight stay.
        // The founder's coin splits by the same share.
        let mut state = founding_market(60.0);
        state.factuals.config.pop.split_min_households = crate::game::config::POP_SPLIT_MIN_HOUSEHOLDS;
        state.factuals.config.firm.found_share = crate::game::config::FIRM_FOUND_SHARE;
        let before = state.coin_holdings()[&DUCKATS];
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        let owner = state.actors.pop(state.market.foundings[0].owner);
        assert!((owner.demographics.household.count - 2.0).abs() < 1e-9);
        assert!((state.actors.pop(2).demographics.household.count - 58.0).abs() < 1e-9);
        let paid = state.actors.firms[&state.market.foundings[0].firm].starting_capital.unwrap();
        assert!((owner.holding(DUCKATS) - (100.0 - paid) * (2.0 / 60.0)).abs() < 1e-6);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
    }

    #[test]
    fn count_households_to_split_by_share_and_minimum() {
        // Under the minimum nothing splits.
        assert_eq!(split_households(0.1, 49.0, 50.0), None);
        // At the minimum a tenth leaves.
        assert!((split_households(0.1, 50.0, 50.0).unwrap() - 5.0).abs() < 1e-9);
        assert!((split_households(0.1, 80.0, 50.0).unwrap() - 8.0).abs() < 1e-9);
        // At least one household leaves, and one stays.
        assert_eq!(split_households(0.1, 5.0, 0.0), Some(1.0));
        assert_eq!(split_households(0.1, 1.5, 0.0), None);
        assert_eq!(split_households(0.9, 1.5, 0.0), None);
        assert_eq!(split_households(0.0, 3.0, 0.0), Some(1.0));
    }

    #[test]
    fn not_found_a_firm_for_a_process_its_market_has_not_unlocked() {
        // Bread is short and the oven makes it, but the oven is locked
        // behind tech 7. A new firm knows no tech, so none founds until the
        // market knows tech 7.
        const OVEN: usize = 5;
        let mut state = founding_market(4.0);
        crate::game::techtree::lock_behind(&mut state.factuals, 7, &[OVEN], &[]);
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        state.market.tech.unlocked.insert(7);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn found_a_firm_for_a_good_short_long_enough() {
        // The bakery left the market, and bread goes 10 short a day.
        // An oven makes it. Pop 2 has the most spare coin, and pop 1 owns a
        // share of the bakery, which still lives.
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(500.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100.0));
        // One founding a day here.
        state.factuals.config.firm.found_repeat_factor = 0.0;
        let mut row = MarketGood::new();
        state.market.goods.insert(BREAD, row.clone());
        let before = state.coin_holdings()[&DUCKATS];
        // No gap in bread is no revenue, so nothing founds.
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state.found_firm();
        assert_eq!(
            state.market.foundings,
            vec![FirmFounding { turn: 0, firm: 2, owner: 4, founder: 2, good: BREAD, owner_split: false }]
        );
        // Firm 1's shares are still on issue, so the new firm is 2.
        let firm = &state.actors.firms[&2];
        // The firm starts with its running cost, not the flat capital.
        let paid = firm.starting_capital.unwrap();
        assert!(paid > 0.0, "{paid}");
        assert_eq!(firm.holding(DUCKATS), paid);
        assert_eq!(firm.held_days, 30);
        assert_eq!(firm.production_line[0].process, OVEN);
        assert_eq!(firm.production_line[0].target, Some(1.0));
        assert!(state.market.firms.contains(&2));
        // One household splits off to own the firm, with its tenth of what is left.
        let owner = state.actors.pop(4);
        assert_eq!(owner.demographics.household.count, 1.0);
        let left = 100.0 - paid;
        assert!((owner.holding(DUCKATS) - left * 0.1).abs() < 1e-6, "{}", owner.holding(DUCKATS));
        assert!(owner.holding(BREAD) == 0.0);
        assert!(state.market.pops.contains(&4));
        assert_eq!(state.market.ownership_of(OwnershipSubject::Firm(2), Actor::Pop(4)), 1.0);
        let founder = state.actors.pop(2);
        assert_eq!(founder.demographics.household.count, 9.0);
        assert!((founder.holding(DUCKATS) - left * 0.9).abs() < 1e-6, "{}", founder.holding(DUCKATS));
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        // Bread waits out its cooldown before it founds again.
        state.turn = 1;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn found_again_for_a_good_after_its_cooldown_and_sooner_under_pressure() {
        // The bakery makes bread, and bread is still 10 short. A served good
        // needs no profitable maker: a gap is enough. Bread founds again only
        // once 30 days have passed, or half that under a pressure of 10.
        const OVEN: usize = 5;
        let founded = |pressure: f64, wait: u64| {
            let mut state = closed_market();
            let mut oven = Process::new(OVEN, "oven", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 2.0, false));
            oven.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(OVEN, oven);
            state.factuals.config.firm.found_repeat_factor = 0.0;
            state.factuals.config.firm.found_cooldown_days = 0;
            state.factuals.config.pop.starting_coin_days = 0.0;
            state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
            let mut row = MarketGood::new();
            row.unmet = 10.0;
            row.shortage_pressure = pressure;
            state.market.goods.insert(BREAD, row);
            state.found_firm();
            assert_eq!(state.market.foundings.len(), 1);
            assert_eq!(state.market.foundings[0].good, BREAD);
            state.turn = wait - 1;
            state.found_firm();
            assert_eq!(state.market.foundings.len(), 1, "pressure {pressure} day {}", wait - 1);
            state.turn = wait;
            state.found_firm();
            assert_eq!(state.market.foundings.len(), 2, "pressure {pressure} day {wait}");
        };
        founded(0.0, 30);
        founded(10.0, 15);
    }

    #[test]
    fn found_by_the_selection_score_with_every_paying_good_in_the_draw() {
        // Both goods are short and unserved. A cheap one clears 1 on 1 of
        // bought labor a run, a return of 1; a dear one clears 3 on 10, a
        // return of 0.3. The selection score weighs profit and return on
        // cost together, so neither is cut from the draw: over many days
        // both are founded first on some.
        const CHEAP: usize = 20;
        const DEAR: usize = 21;
        const CHEAP_WORKS: usize = 22;
        const DEAR_WORKS: usize = 23;
        const HANDS: usize = 24;
        let founded = |turn: u64| {
            let mut state = closed_market();
            state.turn = turn;
            state.factuals.goods.insert(HANDS, good(HANDS, 0.0, HashSet::new()));
            for (id, made, hands) in [(CHEAP_WORKS, CHEAP, 1.0), (DEAR_WORKS, DEAR, 10.0)] {
                state.factuals.goods.insert(made, good(made, 0.0, HashSet::new()));
                let mut process = Process::new(id, "works", 0)
                    .with_input(ProcessInput::new(HANDS, hands, false, InputType::Destroyed, false))
                    .with_output(ProcessOutput::new(made, 1.0, false));
                process.process_tags.push(ProcessTag::Industrial);
                state.factuals.processes.insert(id, process);
            }
            state.market.set_amv(HANDS, 1.0);
            state.market.goods.entry(HANDS).or_default().offered = 100.0;
            state.market.set_amv(CHEAP, 2.0);
            state.market.set_amv(DEAR, 13.0);
            for made in [CHEAP, DEAR] {
                let mut row = MarketGood::new();
                row.short_days = 10;
                row.unmet = 10.0;
                state.market.goods.insert(made, row);
            }
            state.factuals.config.pop.starting_coin_days = 0.0;
            state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(1_000_000.0));
            state.found_firm();
            state.market.foundings.first().map(|row| row.good)
        };
        let firsts: Vec<Option<usize>> = (1..=60u64).map(founded).collect();
        assert!(firsts.iter().all(|good| good.is_some()), "{firsts:?}");
        assert!(firsts.contains(&Some(CHEAP)), "{firsts:?}");
        assert!(firsts.contains(&Some(DEAR)), "{firsts:?}");
    }

    #[test]
    fn found_more_than_once_a_day_at_the_repeat_chances() {
        // Pops 2 and 3 can each found for bread. At chances of 1 both found
        // on one day. A same-good factor of 0 stops the second, and so does
        // a repeat factor of 0.
        const OVEN: usize = 5;
        let founded = |repeat: f64, same: f64| {
            let mut state = closed_market();
            let mut oven = Process::new(OVEN, "oven", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 2.0, false));
            oven.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(OVEN, oven);
            state.factuals.config.firm.found_repeat_factor = repeat;
            state.factuals.config.firm.found_good_repeat_factor = same;
            state.factuals.config.pop.starting_coin_days = 0.0;
            state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
            state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(500.0));
            let mut row = MarketGood::new();
            row.unmet = 10.0;
            state.market.goods.insert(BREAD, row);
            state.found_firm();
            state.market.foundings.len()
        };
        assert_eq!(founded(1.0, 1.0), 2);
        assert_eq!(founded(1.0, 0.0), 1);
        assert_eq!(founded(0.0, 1.0), 1);
        // A chance of 0 founds nothing.
        let mut state = closed_market();
        state.factuals.config.firm.found_chance = 0.0;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
    }

    #[test]
    fn found_for_a_good_no_firm_makes_before_a_served_good() {
        // Bread is served and short longer. Beer has no maker, so it goes first.
        const OVEN: usize = 5;
        const BREWERY: usize = 6;
        const BEER: usize = 7;
        let mut state = closed_market();
        for (id, good) in [(OVEN, BREAD), (BREWERY, BEER)] {
            let mut process = Process::new(id, "works", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(good, 1.0, false));
            process.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(id, process);
        }
        state.factuals.config.firm.found_capital = 10.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
        let bakery = state.actors.firms.get_mut(&1).unwrap();
        bakery.budget.sold_value = 10.0;
        let mut bread = MarketGood::new();
        bread.short_days = 50;
        bread.unmet = 10.0;
        state.market.goods.insert(BREAD, bread);
        let mut beer = MarketGood::new();
        beer.short_days = 10;
        beer.unmet = 10.0;
        state.market.goods.insert(BEER, beer);
        state.found_firm();
        // Profit leads. A long shortage can outweigh an unserved good.
        let good = state.market.foundings[0].good;
        assert!(good == BEER || good == BREAD, "{good}");
    }

    #[test]
    fn found_only_when_the_capital_runs_the_firm_for_the_viable_days() {
        // The oven needs 10 wheat a run at price 1. Thirty coin buys three
        // days of that, so five viable days is too many and three is not.
        // Its 20 bread are all sought and pay for the wheat, so the margin
        // passes.
        const OVEN: usize = 5;
        const WHEAT: usize = 9;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.clear();
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(WHEAT, 10.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.market.goods.entry(WHEAT).or_default().offered = 100.0;
        // Forty covers three days of wheat (30) but not five (50).
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(0.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(40.0));
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 20.0;
        state.market.goods.insert(BREAD, row);
        state.factuals.config.firm.found_viable_days = 5.0;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        state.factuals.config.firm.found_viable_days = 3.0;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn let_an_owner_whose_firm_died_found_and_own_a_new_firm() {
        // Pop 1 owns the bakery, which has died. Bread is short, and pop 1
        // is the only pop with spare coin, so it refounds without splitting
        // and owns the new firm itself. Its first firm's shares stay on
        // issue. The founder is drawn by spare coin, so a second pop with
        // coin could win the draw.
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        // Its wage would cover all its households, so this oven pays none.
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(500.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(0.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(0.0));
        let households = state.actors.pop(1).demographics.household.count;
        let pops = state.actors.pops.len();
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        let before = state.coin_holdings()[&DUCKATS];
        state.found_firm();
        assert_eq!(
            state.market.foundings,
            vec![FirmFounding { turn: 0, firm: 2, owner: 1, founder: 1, good: BREAD, owner_split: false }]
        );
        assert_eq!(state.actors.pops.len(), pops);
        let owner = state.actors.pop(1);
        assert_eq!(owner.demographics.household.count, households);
        let paid = state.actors.firms[&2].starting_capital.unwrap();
        assert!((owner.holding(DUCKATS) - (500.0 - paid)).abs() < 1e-6);
        assert_eq!(state.market.ownership_of(OwnershipSubject::Firm(2), Actor::Pop(1)), 1.0);
        assert_eq!(state.market.ownership_of(OwnershipSubject::Firm(1), Actor::Pop(1)), 1.0);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
    }

    /// [`closed_market`] with pop 4 minting like pop 1, so pop 1 has a pop to merge into, and pop 1's bakery dead.
    fn idle_owner_market() -> PlayState {
        let mut state = closed_market();
        let extra = pop(4, MINT, 0.0);
        state.market.pops.insert(extra.id);
        state.actors.pops.insert(extra.id, extra);
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        state
    }

    #[test]
    fn keep_an_owner_whose_firm_died_through_the_grace_then_merge_it() {
        // Pop 1 owns the dead bakery and the grace is 30 days. It keeps its
        // shares and stays a pop until the grace passes, then lets go of the
        // shares and merges into pop 4, which mints the same way.
        let mut state = idle_owner_market();
        state.factuals.config.firm.owner_grace_days = 30;
        let households = state.actors.pop(1).demographics.household.count
            + state.actors.pop(4).demographics.household.count;
        state.turn = 1;
        state.merge_idle_owners();
        assert_eq!(state.market.idle_owners.get(&1), Some(&1));
        state.turn = 30;
        state.merge_idle_owners();
        assert!(state.actors.pops.contains_key(&1));
        assert!(state.market.holds_shares(1));
        state.turn = 31;
        state.merge_idle_owners();
        assert!(!state.actors.pops.contains_key(&1));
        assert!(!state.market.holds_shares(1));
        assert!(state.market.idle_owners.is_empty());
        assert_eq!(state.actors.pop(4).demographics.household.count, households);
    }

    #[test]
    fn merge_an_idle_owner_at_once_with_no_grace() {
        let mut state = idle_owner_market();
        state.factuals.config.firm.owner_grace_days = 0;
        state.turn = 1;
        state.merge_idle_owners();
        assert!(!state.actors.pops.contains_key(&1));
    }

    #[test]
    fn keep_an_idle_owner_that_matches_no_pop_and_try_again() {
        // No other pop mints, so pop 1 lets go of its shares and stays
        // listed, still waiting to merge.
        let mut state = closed_market();
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        state.factuals.config.firm.owner_grace_days = 0;
        state.turn = 1;
        state.merge_idle_owners();
        assert!(state.actors.pops.contains_key(&1));
        assert!(!state.market.holds_shares(1));
        assert!(state.market.idle_owners.contains_key(&1));
        let extra = pop(4, MINT, 0.0);
        state.market.pops.insert(extra.id);
        state.actors.pops.insert(extra.id, extra);
        state.turn = 2;
        state.merge_idle_owners();
        assert!(!state.actors.pops.contains_key(&1));
        assert!(state.market.idle_owners.is_empty());
    }

    #[test]
    fn never_merge_an_owner_that_holds_a_live_firm() {
        let mut state = idle_owner_market();
        state.actors.firms.get_mut(&1).expect("bakery").dead = false;
        state.factuals.config.firm.owner_grace_days = 0;
        for turn in 1..40 {
            state.turn = turn;
            state.merge_idle_owners();
        }
        assert!(state.actors.pops.contains_key(&1));
        assert!(state.market.holds_shares(1));
        assert!(state.market.idle_owners.is_empty());
    }

    #[test]
    fn let_an_owner_that_refounds_within_the_grace_stay_a_pop() {
        // Pop 1 refounds on day 2, so it has a live firm and leaves the
        // idle list, and it is not merged once the grace has passed.
        const OVEN: usize = 5;
        let mut state = idle_owner_market();
        state.market.firms.clear();
        state.factuals.config.firm.owner_grace_days = 30;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(500.0));
        // One founding a day here.
        state.factuals.config.firm.found_repeat_factor = 0.0;
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state.turn = 1;
        state.merge_idle_owners();
        assert!(state.market.idle_owners.contains_key(&1));
        state.turn = 2;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        assert_eq!(state.market.foundings[0].owner, 1);
        state.merge_idle_owners();
        assert!(state.market.idle_owners.is_empty());
        state.turn = 100;
        state.merge_idle_owners();
        assert!(state.actors.pops.contains_key(&1));
        assert!(state.market.holds_shares(1));
    }

    /// # Near
    ///
    /// Asserts `actual` is within 1e-9 of `expected`, scaled by its size.
    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() <= 1e-9 * expected.abs().max(1.0), "{actual} vs {expected}");
    }

    /// Bread is short and only pop 1, the bakery's owner, has coin. Pop 2
    /// holds under the founding minimum of households, so no pop may found
    /// the normal way. `owner_households` sets pop 1's households.
    fn owner_split_market(owner_households: f64) -> PlayState {
        let mut state = founding_market(10.0);
        state.factuals.config.pop.split_min_households = crate::game::config::POP_SPLIT_MIN_HOUSEHOLDS;
        state.actors.pop_mut(1).demographics.household = Household::with_count(owner_households);
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(1000.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(0.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(0.0));
        state
    }

    #[test]
    fn let_an_owner_split_in_half_to_found_when_no_pop_can_found() {
        let mut state = owner_split_market(4.0);
        let pops_before = state.actors.pops.len();
        let coin_before: f64 = state.actors.pops.values().map(|pop| pop.holding(DUCKATS)).sum();
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        let founding = state.market.foundings[0].clone();
        assert!(founding.owner_split);
        assert_eq!(founding.founder, 1);
        assert_eq!(state.actors.pops.len(), pops_before + 1);
        let child = founding.owner;
        assert!(state.market.pops.contains(&child));
        // The households split evenly, and the parent keeps its own firm.
        near(state.actors.pops[&1].demographics.household.count, 2.0);
        near(state.actors.pops[&child].demographics.household.count, 2.0);
        assert_eq!(state.market.firms_held_by(1), vec![1]);
        assert_eq!(state.market.firms_held_by(child), vec![founding.firm]);
        // The new pop pays the founding cost from its half, see
        // [`PlayState::found_once`], and the firm starts with it.
        let firm = &state.actors.firms[&founding.firm];
        let capital = firm.property[&DUCKATS].quantity;
        near(state.actors.pops[&1].holding(DUCKATS), 500.0);
        near(firm.starting_capital.unwrap(), capital);
        near(state.actors.pops[&child].holding(DUCKATS) + capital, 500.0);
        // Coin is only moved.
        let coin_after: f64 = state.actors.pops.values().map(|pop| pop.holding(DUCKATS)).sum::<f64>() + capital;
        near(coin_after, coin_before);
    }

    #[test]
    fn open_a_split_off_firm_settling_with_a_save_goal() {
        let mut state = owner_split_market(4.0);
        state.found_firm();
        let firm = &state.actors.firms[&state.market.foundings[0].firm];
        assert!(state.market.foundings[0].owner_split);
        assert!(firm.settling);
        let days = state.factuals.config.firm.settle_save_days;
        assert!(matches!(firm.plan.active(), Some(crate::game::personality::FirmGoal::SaveFor { days: d }) if (*d - days).abs() < 1e-9));
    }

    #[test]
    fn not_split_an_owner_with_under_two_households() {
        let mut state = owner_split_market(1.5);
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        near(state.actors.pops[&1].demographics.household.count, 1.5);
    }

    #[test]
    fn not_split_an_owner_when_the_switch_is_off() {
        let mut state = owner_split_market(4.0);
        state.factuals.config.firm.owner_split_found = false;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
    }

    #[test]
    fn let_a_pop_that_owns_a_live_firm_found_no_second_one() {
        // Pop 1 owns the live bakery and holds the most coin, and bread is
        // short. It may found only by splitting off a pop that owns the new
        // firm, and pops 2 and 3 found the normal way, so whoever founds,
        // pop 1 still owns one firm.
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 2.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 30.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(1).property.insert(DUCKATS, PopPRow::new(5000.0));
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(100.0));
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 10.0;
        state.market.goods.insert(BREAD, row);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        assert_ne!(state.market.foundings[0].owner, 1);
        assert_eq!(state.market.firms_held_by(1), vec![1]);
    }

    #[test]
    fn keep_an_auctioned_good_out_of_the_open_market() {
        // The bakery rents out the land it holds and pop 3 holds land too.
        // Untagged, the land is posted for sale and bid for. Tagged as
        // auctioned, no bid or offer reaches the open market. Its price is
        // the auction's, see [`crate::game::auction::run_auctions`], which
        // seeds one, so it is not checked here.
        const LAND: usize = 7;
        const RENT: usize = 8;
        for auctioned in [false, true] {
            let mut state = closed_market();
            let tags = if auctioned { HashSet::from([GoodTag::Auctioned]) } else { HashSet::new() };
            state.factuals.goods.insert(LAND, good(LAND, 0.0, tags));
            state.factuals.processes.insert(
                RENT,
                Process::new(RENT, "rent", 0)
                    .with_input(ProcessInput::new(LAND, 1.0, false, InputType::Capital, false))
                    .with_output(ProcessOutput::new(BREAD, 1.0, false)),
            );
            let firm = state.actors.firms.get_mut(&1).expect("bakery");
            firm.property.insert(LAND, FirmPRow::new().with_quantity(10.0));
            firm.production_line[0].process = RENT;
            firm.production_line[0].target = Some(5.0);
            state.actors.pop_mut(3).property.insert(LAND, PopPRow::new(5.0));
            state.turn = 1;
            state.market_day();
            let row = state.market.goods.get(&LAND);
            let traded = row.is_some_and(|row| row.offered > 0.0 || row.sought > 0.0);
            assert_eq!(traded, !auctioned, "auctioned: {auctioned}");
        }
    }

    #[test]
    fn found_only_when_the_least_output_clears_its_inputs_and_owner_wage() {
        // The oven turns 10 wheat into 20 bread, and 20 bread went unbought.
        // Its daily margin at one run, less the owner wage, must beat the
        // configured floor.
        const OVEN: usize = 5;
        const WHEAT: usize = 9;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.clear();
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_input(ProcessInput::new(WHEAT, 10.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = 20.0;
        state.market.goods.insert(BREAD, row);
        let value = line_value(&oven, Some(&state.market), &state.factuals);
        let margin = founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default());
        assert_eq!(margin, value.output - value.cost);
        assert_eq!(founding_margin(&oven, 1.0, &state.market, &state.factuals, 2.0, &Default::default()), margin - 2.0);
        assert!(margin > 0.0);
        state.factuals.processes.insert(OVEN, oven);
        state.factuals.config.firm.found_capital = 100.0;
        state.factuals.config.firm.found_viable_days = 0.0;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        state.factuals.config.firm.found_target = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
        state.market.goods.entry(WHEAT).or_default().offered = 100.0;
        state.factuals.config.firm.found_min_margin = margin;
        state.found_firm();
        assert!(state.market.foundings.is_empty());
        state.factuals.config.firm.found_min_margin = margin - 1.0;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
    }

    #[test]
    fn count_only_the_demand_gap_split_with_the_makers_toward_the_founding_margin() {
        // Bread is 5 short, so only 5 of the oven's 20 bread are expected to
        // sell. One maker already splits that gap. Priced-out buyers who would
        // pay twice the price raise what it sells at. No gap is no revenue.
        const OVEN: usize = 5;
        let mut state = closed_market();
        let oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        let mut row = MarketGood::new();
        row.unmet = 5.0;
        row.sought = 5.0;
        state.market.goods.insert(BREAD, row);
        let price = state.market.price(BREAD);
        assert!(price > 0.0);
        let margin = founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default());
        assert!((margin - 5.0 * price).abs() < 1e-9);
        state.market.goods.get_mut(&BREAD).unwrap().makers = 1;
        let margin = founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default());
        assert!((margin - 2.5 * price).abs() < 1e-9);
        let row = state.market.goods.get_mut(&BREAD).unwrap();
        row.makers = 0;
        row.deal.priced_out = 3.0;
        row.deal.would_pay = Some(2.0 * price);
        let margin = founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default());
        assert!((margin - 10.0 * price).abs() < 1e-9);
        let row = state.market.goods.get_mut(&BREAD).unwrap();
        row.unmet = 0.0;
        row.sought = 0.0;
        row.deal.priced_out = 0.0;
        assert_eq!(founding_margin(&oven, 1.0, &state.market, &state.factuals, 0.0, &Default::default()), 0.0);
    }

    #[test]
    fn count_the_rot_of_the_kept_capital_against_the_founding_margin() {
        // Two runs keep 6 tools. At a tenth a day they lose 0.6 tools, which
        // the founding margin pays for at the tool's price.
        const OVEN: usize = 5;
        const TOOLS: usize = 9;
        let mut state = closed_market();
        let mut tool = state.factuals.find_good(BREAD).clone();
        tool.id = TOOLS;
        tool.decay_rate = 0.1;
        state.factuals.goods.insert(TOOLS, tool);
        let plain = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        let oven = plain
            .clone()
            .with_input(ProcessInput::new(TOOLS, 3.0, false, InputType::Capital, false));
        let bare = founding_margin(&plain, 2.0, &state.market, &state.factuals, 0.0, &Default::default());
        let worn = founding_margin(&oven, 2.0, &state.market, &state.factuals, 0.0, &Default::default());
        let wear = 0.6 * state.market.price(TOOLS);
        assert!(wear > 0.0);
        assert!((bare - worn - wear).abs() < 1e-9);
    }

    /// An oven that turns time into 20 bread, with `unmet` bread unbought.
    ///
    /// Returns the state with the oven as an industrial process.
    fn oven_market(unmet: f64) -> (PlayState, Process) {
        const OVEN: usize = 5;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.clear();
        let mut oven = Process::new(OVEN, "oven", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(BREAD, 20.0, false));
        oven.process_tags.push(ProcessTag::Industrial);
        state.factuals.processes.insert(OVEN, oven.clone());
        let mut row = MarketGood::new();
        row.short_days = 10;
        row.unmet = unmet;
        state.market.goods.insert(BREAD, row);
        (state, oven)
    }

    #[test]
    fn found_with_the_next_founder_when_the_richest_fails_on_its_owner_wage() {
        // Pop 2 holds the most coin, but its basic day is so large that the
        // owner wage beats the oven at every run. Pop 3 holds less, with a
        // small wage, so pop 3 founds.
        let (mut state, oven) = oven_market(200.0);
        let run = 20.0 * state.market.price(BREAD);
        state.factuals.config.firm.found_capital = 1000.0;
        state.factuals.config.firm.found_target = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.factuals.config.firm.owner_wage_basic_days = 1.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(5000.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(3000.0));
        let basic = state.actors.pop(2).day_savings(&state.market);
        let scale = 1000.0 * run / basic;
        for desire in &mut state.actors.pop_mut(2).desires[0] {
            desire.amount *= scale;
        }
        let rich = state.actors.pop(2).day_savings(&state.market) * 0.1;
        assert!(founding_margin(&oven, 1.0, &state.market, &state.factuals, rich, &Default::default()) < 0.0);
        let small = state.actors.pop(3).day_savings(&state.market) * 0.1;
        assert!(founding_margin(&oven, 1.0, &state.market, &state.factuals, small, &Default::default()) > 0.0);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        assert_eq!(state.market.foundings[0].founder, 3);
        // Pop 2 is untouched.
        assert_eq!(state.actors.pop(2).demographics.household.count, 10.0);
    }

    #[test]
    fn let_a_founder_found_again_only_after_its_cooldown() {
        // Pop 2 founds for bread on day 0. Beer is short next, and pop 2 is
        // still the richest, so it must wait 30 days.
        const OVEN: usize = 5;
        const BREWERY: usize = 6;
        const BEER: usize = 7;
        let mut state = closed_market();
        state.market.firms.clear();
        state.actors.firms.clear();
        for (id, good) in [(OVEN, BREAD), (BREWERY, BEER)] {
            let mut process = Process::new(id, "works", 0)
                .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(good, 1.0, false));
            process.process_tags.push(ProcessTag::Industrial);
            state.factuals.processes.insert(id, process);
        }
        state.factuals.config.firm.found_capital = 10.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pop_mut(2).property.insert(DUCKATS, PopPRow::new(500.0));
        state.actors.pop_mut(3).property.insert(DUCKATS, PopPRow::new(1.0));
        let mut bread = MarketGood::new();
        bread.short_days = 20;
        bread.unmet = 10.0;
        state.market.goods.insert(BREAD, bread);
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        let mut beer = MarketGood::new();
        beer.short_days = 10;
        beer.unmet = 10.0;
        state.market.goods.insert(BEER, beer);
        state.turn = 29;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 1);
        state.turn = 30;
        state.found_firm();
        assert_eq!(state.market.foundings.len(), 2);
        assert_eq!(state.market.foundings[1].good, BEER);
        assert_eq!(state.market.foundings[1].founder, 2);
    }

    #[test]
    fn merge_a_dying_pop_into_the_most_similar_pop() {
        // Pops 2 and 3 share species 1. Pop 1 is species 0, so pop 2 is the
        // target even though pop 1 has the lower id.
        let mut state = closed_market();
        state.actors.pop_mut(2).demographics.species = 1;
        let dying = state.actors.pop_mut(3);
        dying.demographics.species = 1;
        dying.demographics.household = Household::with_count(0.5);
        dying.property.insert(BREAD, PopPRow::new(5.0));
        state.market.transfer_ownership(OwnershipSubject::Firm(1), 1, 3, 0.5);
        let before = state.coin_holdings()[&DUCKATS];
        let mut day = state.open_ledger_day();
        state.prune_pops(&mut day);
        assert!(!state.actors.pops.contains_key(&3));
        assert!(!state.market.pops.contains(&3));
        let target = state.actors.pop(2);
        assert!((target.holding(DUCKATS) - 40.0).abs() < 1e-9);
        assert!((target.holding(BREAD) - 5.0).abs() < 1e-9);
        assert!((state.actors.pop(1).holding(DUCKATS) - 50.0).abs() < 1e-9);
        let share = state.market.ownership_of(OwnershipSubject::Firm(1), Actor::Pop(2));
        assert!((share - 0.5).abs() < 1e-9);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        assert_eq!(day.coins[&DUCKATS].pruned, 0.0);
    }

    #[test]
    fn balance_a_day_with_a_merged_pop_and_book_no_sink() {
        let mut state = closed_market();
        state.actors.pop_mut(3).demographics.household = Household::with_count(0.5);
        state.advance_turn();
        let flows = state.ledger.days[0].coins[&DUCKATS];
        assert!(!state.actors.pops.contains_key(&3));
        assert_eq!(flows.pruned, 0.0);
        assert!(flows.balances(), "off by {}: {flows:?}", flows.imbalance());
    }

    #[test]
    fn book_the_last_pops_coin_as_a_sink() {
        // With no other pop to take it, the last pop leaves with its coin.
        let mut state = closed_market();
        for id in [2, 3] {
            state.actors.pops.remove(&id);
            state.market.pops.remove(&id);
        }
        state.actors.pop_mut(1).demographics.household = Household::with_count(0.5);
        let held = state.actors.pop(1).holding(DUCKATS);
        let mut day = state.open_ledger_day();
        state.prune_pops(&mut day);
        assert!(state.actors.pops.is_empty());
        assert!((day.coins[&DUCKATS].pruned - held).abs() < 1e-9);
    }

    #[test]
    fn give_each_starting_firm_one_share_to_its_owner_and_nine_in_treasury() {
        let mut state = closed_market();
        let mut second = Firm::new(2, "second bakery".into());
        second.property.insert(DUCKATS, FirmPRow::new().with_quantity(10.0));
        state.market.firms.insert(2);
        state.market.issue_ownership(OwnershipSubject::Firm(2), 2, 1.0);
        state.actors.firms.insert(2, second);
        state.seed_starting_shares();
        for (firm, owner) in [(1, 1), (2, 2)] {
            let share = crate::game::share::share_id(firm);
            assert_eq!(state.actors.pop(owner).holding(share), 1.0, "firm {firm}");
            assert_eq!(state.actors.firm(firm).holding(share), 9.0, "firm {firm}");
            assert_eq!(state.actors.firm(firm).shares_outstanding, 1.0, "firm {firm}");
        }
        // Seeding twice mints nothing more.
        state.seed_starting_shares();
        assert_eq!(state.actors.pop(1).holding(crate::game::share::share_id(1)), 1.0);
        // The first day seeds them too.
        let mut state = closed_market();
        state.advance_turn();
        let share = crate::game::share::share_id(1);
        assert!(state.factuals.goods.contains_key(&share));
        let units: f64 = state.actors.pops.values().map(|pop| pop.holding(share)).sum::<f64>()
            + state.actors.firm(1).holding(share);
        assert!((units - 10.0).abs() < 1e-9, "{units}");
    }

    #[test]
    fn pass_a_dying_owner_s_shares_to_an_heir() {
        // Pop 1 owns the bakery and falls under one household. Its merge
        // target, pop 2, takes its share and its ownership row.
        let mut state = closed_market();
        state.seed_starting_shares();
        let share = crate::game::share::share_id(1);
        state.actors.pop_mut(1).demographics.household = Household::with_count(0.5);
        let mut day = state.open_ledger_day();
        state.prune_pops(&mut day);
        assert!(!state.actors.pops.contains_key(&1));
        assert_eq!(state.actors.pop(2).holding(share), 1.0);
        assert!((state.market.ownership_of(OwnershipSubject::Firm(1), Actor::Pop(2)) - 1.0).abs() < 1e-9);
        state.check_holders();
        // With no merge target, the largest listed pop is heir.
        let mut state = closed_market();
        state.seed_starting_shares();
        state.actors.pop_mut(3).demographics.household = Household::with_count(20.0);
        state.pass_shares(1, None);
        assert_eq!(state.actors.pop(1).holding(share), 0.0);
        assert_eq!(state.actors.pop(3).holding(share), 1.0);
        assert_eq!(state.market.owners_of(OwnershipSubject::Firm(1)), vec![3]);
        // With no pop left to take it, the share goes back to the treasury.
        let mut state = closed_market();
        state.seed_starting_shares();
        for id in [2, 3] {
            state.market.pops.remove(&id);
        }
        state.pass_shares(1, None);
        assert_eq!(state.actors.firm(1).holding(share), 10.0);
        assert_eq!(state.actors.firm(1).shares_outstanding, 0.0);
        assert!(state.market.owners_of(OwnershipSubject::Firm(1)).is_empty());
    }

    #[test]
    fn liquidate_a_dead_firm_into_its_holders_and_lose_no_coin() {
        let mut state = closed_market();
        state.seed_starting_shares();
        let before = state.coin_holdings()[&DUCKATS];
        let owner_before = state.actors.pop(1).holding(DUCKATS);
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        let mut day = state.open_ledger_day();
        state.liquidate_dead_firms(&mut day);
        assert!(!state.actors.firms.contains_key(&1));
        assert!((state.actors.pop(1).holding(DUCKATS) - owner_before - 1000.0).abs() < 1e-9);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        assert_eq!(day.coins[&DUCKATS].pruned, 0.0);
        // A firm with no holder goes to the largest listed pop.
        let mut state = closed_market();
        state.market.release_ownership(1, &[1]);
        state.actors.pop_mut(3).demographics.household = Household::with_count(20.0);
        let before = state.coin_holdings()[&DUCKATS];
        state.actors.firms.get_mut(&1).expect("bakery").dead = true;
        let mut day = state.open_ledger_day();
        state.liquidate_dead_firms(&mut day);
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        assert!((state.actors.pop(3).holding(DUCKATS) - 1020.0).abs() < 1e-9);
    }
}

#[cfg(test)]
mod closed_market_should {
    use super::coin_ledger_should::{closed_market, BAKE, BREAD, DUCKATS, MINT};
    use super::PlayState;
    use crate::game::firm::ProductionLine;
    use crate::game::job::{Job, JobLine};

    /// [`closed_market`] with no minting and no coin decay: pop 1 has no
    /// craft instead of minting, and Duckats keep. Pop 1 owns the firm, so
    /// it buys its bread.
    fn no_new_coin() -> PlayState {
        let mut state = closed_market();
        state.factuals.goods.get_mut(&DUCKATS).expect("duckats").decay_rate = 0.0;
        state.actors.pop_mut(1).job = Job::new([
            JobLine::new(0, None, Vec::new()),
            JobLine::new(0, None, Vec::new()),
        ]);
        state
    }

    #[test]
    fn keep_total_coin_fixed_for_a_thousand_days() {
        let mut state = no_new_coin();
        let start = state.coin_holdings()[&DUCKATS];
        for _ in 0..1000 {
            state.advance_turn();
            let flows = state.ledger.days.last().expect("a day").coins[&DUCKATS];
            assert_eq!(flows.sources(), 0.0);
            assert_eq!(flows.sinks(), 0.0);
            assert!((flows.closing - start).abs() <= 1e-9 * start, "{flows:?}");
        }
        assert!(state.ledger.days.iter().any(|day| day.coins[&DUCKATS].transfers > 0.0));
    }

    #[test]
    fn stop_baking_bread_that_does_not_sell() {
        // Pops 2 and 3 bake far more than pop 1 buys, so a sales cut takes
        // their bake line off and holds it there while bread is not short.
        let mut state = no_new_coin();
        for _ in 0..30 {
            state.advance_turn();
        }
        for id in [2, 3] {
            let pop = state.actors.pop(id);
            assert_eq!(pop.job.lines[0].target, Some(0.0), "pop {id}");
            assert!(pop.craft_held[0], "pop {id}");
            assert!(pop.subsistence_rate > 0.0, "pop {id}");
        }
    }

    #[test]
    fn top_each_pop_up_to_its_starting_purse() {
        // Bread is unpriced, so it costs one unit of time, 1/8.8 Duckat.
        // Pop 2 needs 3 bread a day, so ten days is 30/8.8 Duckats.
        let mut state = closed_market();
        state.actors.pop_mut(2).property.remove(&DUCKATS);
        state.market.anchor_prices(&state.factuals);
        state.seed_starting_coin();
        assert!((state.actors.pop(2).holding(DUCKATS) - 30.0 / 8.8).abs() < 1e-9);
        assert_eq!(state.actors.pop(1).holding(DUCKATS), 50.0);
        assert_eq!(state.actors.pop(3).holding(DUCKATS), 20.0);
    }

    #[test]
    fn leave_subsistence_to_pops_that_own_no_firm() {
        // Pop 1 owns the firm, so it buys instead of making its basics.
        let mut state = closed_market();
        state.advance_turn();
        assert_eq!(state.actors.pop(1).subsistence_rate, 0.0);
        assert!(state.actors.pop(2).subsistence_rate > 0.0);
    }

    #[test]
    fn keep_duckats_at_one_and_count_prices_in_them() {
        // Minting takes 8 time, so a Duckat is worth 8.8 time.
        let mut state = closed_market();
        for _ in 0..200 {
            state.advance_turn();
            assert_eq!(state.market.price(DUCKATS), 1.0);
        }
        assert!((state.market.time_price - 1.0 / 8.8).abs() < 1e-12);
    }

    #[test]
    fn pay_the_owner_pop_what_the_firm_pays_out() {
        // Only pop 1 holds the firm, so only pop 1 is paid, and it is paid
        // the firm's whole wage and dividend.
        let mut state = no_new_coin();
        let mut paid = 0.0;
        for _ in 0..1000 {
            state.advance_turn();
            let firm = state.actors.firm(1);
            let out = firm.budget.wage + firm.budget.dividend;
            assert!((state.actors.pop(1).records.owner_pay - out).abs() < 1e-9);
            for id in [2, 3] {
                assert_eq!(state.actors.pop(id).records.owner_pay, 0.0);
            }
            paid += out;
        }
        assert!(paid > 0.0);
    }

    #[test]
    fn repeat_the_same_run_from_the_same_start() {
        // The market day's rng is seeded from the turn, so two runs match.
        let mut first = no_new_coin();
        let mut second = no_new_coin();
        for _ in 0..200 {
            first.advance_turn();
            second.advance_turn();
        }
        assert_eq!(first.ledger, second.ledger);
        for id in [1, 2, 3] {
            assert_eq!(first.actors.pop(id).holding(DUCKATS), second.actors.pop(id).holding(DUCKATS));
            assert_eq!(first.actors.pop(id).holding(BREAD), second.actors.pop(id).holding(BREAD));
        }
        assert_eq!(first.market.price(BREAD), second.market.price(BREAD));
        assert_eq!(first.market.price(DUCKATS), second.market.price(DUCKATS));
    }

    #[test]
    fn let_an_owner_buy_bread_from_its_own_firm_at_the_market_price() {
        // Pop 1 owns the bakery and is the only pop with coin, so the bakery
        // is its only seller. It pays for the bread like any buyer: the
        // coin it spends is what the bakery takes in.
        let mut state = closed_market();
        state.factuals.processes.retain(|_, process| !process.is_subsistence());
        state.factuals.config.firm.stock_offer_share = 1.0;
        state.factuals.config.firm.owner_wage_basic_days = 0.0;
        state.factuals.config.firm.excess_profit_multiple = 0.0;
        state.factuals.config.firm.fix_excess_share(0.0);
        for id in [2, 3] {
            state.actors.pop_mut(id).property.remove(&DUCKATS);
        }
        let owner_coin = state.actors.pop(1).holding(DUCKATS);
        let firm_coin = state.actors.firm(1).holding(DUCKATS);
        state.market_day();
        let bought = state.actors.pop(1).holding(BREAD);
        assert!(bought > 0.0);
        let paid = owner_coin - state.actors.pop(1).holding(DUCKATS);
        assert!(paid > 0.0);
        assert!((state.actors.firm(1).holding(DUCKATS) - firm_coin - paid).abs() < 1e-9);
        assert!((paid - bought * state.market.price(BREAD)).abs() <= 0.001 + 1e-9);
    }

    #[test]
    fn eat_the_bread_it_buys() {
        // No pop bakes and no subsistence option is loaded, so all bread
        // comes from the firm. Bought bread is held for the bread desire and
        // eaten: what left the firm, less what the pops still hold, is every
        // pop's whole desire for every day. The firm offers all its stock.
        let mut state = closed_market();
        state.factuals.processes.retain(|_, process| !process.is_subsistence());
        state.factuals.config.firm.stock_offer_share = 1.0;
        state.actors.firm_mut(1).property.get_mut(&BREAD).unwrap().quantity = 2000.0;
        state.actors.firm_mut(1).production_line.push(ProductionLine {
            process: BAKE,
            target: Some(0.0),
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        });
        for id in [2, 3] {
            state.actors.pop_mut(id).job = Job::new([
                JobLine::new(MINT, None, Vec::new()),
                JobLine::new(0, None, Vec::new()),
            ]);
        }
        let bread = |state: &PlayState, id: usize| -> f64 {
            state.actors.pop(id).property.get(&BREAD).map(|row| row.quantity).unwrap_or(0.0)
        };
        let firm_start = state.actors.firm(1).holding(BREAD);
        let mut wanted = 0.0;
        for _ in 0..15 {
            // Growth rescales the desire after it is eaten, so read it first.
            wanted += [1, 2, 3]
                .iter()
                .map(|&id| state.actors.pop(id).desires[0][0].amount)
                .sum::<f64>();
            state.advance_turn();
        }
        let bought = firm_start - state.actors.firm(1).holding(BREAD);
        let held: f64 = [1, 2, 3].iter().map(|&id| bread(&state, id)).sum();
        assert!(bought > 0.0 && bought < firm_start);
        assert!((bought - held - wanted).abs() < 1e-6, "{bought} - {held} != {wanted}");
    }

    #[test]
    fn grow_by_a_few_percent_in_a_thousand_days() {
        // A day is one 365th of a year of births and deaths, so 30
        // households grow to about 31, not millions.
        let mut state = no_new_coin();
        let households = |state: &PlayState| -> f64 {
            state.actors.pops.values().map(|pop| pop.demographics.household.count).sum()
        };
        let start = households(&state);
        for _ in 0..1000 {
            state.advance_turn();
        }
        let end = households(&state);
        assert!(end > start && end < start * 1.05, "{start} -> {end}");
    }
}

#[cfg(test)]
mod labor_market_should {
    use std::collections::{HashMap, HashSet};

    use super::coin_ledger_should::{closed_market, BAKE, BREAD, DUCKATS, MINT};
    use super::PlayState;
    use crate::game::firm::ProductionLine;
    use crate::game::good::{Good, GoodTag, TIME};
    use crate::game::household::Household;
    use crate::game::job::{Job, JobLine};
    use crate::game::market::CraftDeath;
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;
    use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput, ProcessTag};

    const LABOR: usize = 3;
    const WORK: usize = 3;
    const MILL: usize = 4;

    /// [`closed_market`] with a labor market and `workers` more pops.
    ///
    /// Labor is a good gone by night. Work is a labor process: 1 time makes
    /// 1 labor. The bakery runs the mill instead of baking: 1 labor makes 4
    /// bread, as many runs as it plans. Bread is industrial, so no pop makes
    /// it by subsistence. Pop 1 owns the bakery and has no job. Each worker
    /// holds ten households, 20 Duckats, the bread desire, and only the work
    /// line. Returns that state.
    fn labor_market(workers: usize) -> PlayState {
        let mut state = closed_market();
        let goods = &mut state.factuals.goods;
        goods.get_mut(&BREAD).expect("bread").tags.insert(GoodTag::Industrial);
        goods.insert(
            LABOR,
            Good {
                id: LABOR,
                name: "labor".into(),
                class: None,
                decay_rate: 1.0,
                wear_rate: 0.0,
                decay_result: HashMap::new(),
                mass: 0.0,
                volume: 0.0,
                tags: HashSet::new(),
                categories: vec![],
            },
        );
        let mut work = Process::new(WORK, "work", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(LABOR, 1.0, false));
        work.process_tags.push(ProcessTag::Labor);
        state.factuals.processes.insert(WORK, work);
        state.factuals.processes.insert(
            MILL,
            Process::new(MILL, "mill", 0)
                .with_input(ProcessInput::new(LABOR, 1.0, false, InputType::Destroyed, false))
                .with_output(ProcessOutput::new(BREAD, 4.0, false)),
        );
        state.actors.pop_mut(1).job = Job::none();
        let desire = state.actors.pop(2).desires[0][0].clone();
        for id in 4..4 + workers {
            let mut pop = Pop::new(id);
            pop.demographics.household = Household::with_count(10.0);
            pop.job = Job::new([
                JobLine::new(WORK, None, Vec::new()),
                JobLine::new(0, None, Vec::new()),
            ]);
            pop.desires[0].push(desire.clone());
            pop.property.insert(DUCKATS, PopPRow::new(20.0));
            state.market.pops.insert(id);
            state.actors.pops.insert(id, pop);
        }
        let firm = state.actors.firms.get_mut(&1).expect("bakery");
        firm.production_line[0] = ProductionLine {
            process: MILL,
            target: None,
            inputs: Vec::new(),
            attempted: 0.0,
            completed: 0.0,
        };
        state
    }

    /// Adds a listed pop `id` of ten households running `lines`.
    fn add_pop(state: &mut PlayState, id: usize, lines: [JobLine; 2]) {
        let mut pop = Pop::new(id);
        pop.demographics.household = Household::with_count(10.0);
        pop.job = Job::new(lines);
        pop.property.insert(DUCKATS, PopPRow::new(20.0));
        state.market.pops.insert(id);
        state.actors.pops.insert(id, pop);
    }

    #[test]
    fn cut_a_dying_craft_to_nothing_and_keep_the_line_and_the_pop() {
        // Pop 5 bakes beside work, but baking has run nothing for 29 days,
        // so today makes 30 and it is dying. Pop 6 mints beside work and
        // its craft is alive. Pop 5 stays a pop, with the baking line at a
        // target of 0 and held, and pop 6 is left alone.
        let mut state = labor_market(1);
        add_pop(&mut state, 5, [JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        add_pop(&mut state, 6, [JobLine::new(MINT, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        state.actors.pop_mut(5).craft_idle_days = 29;
        state.actors.pop_mut(6).job.lines[0].completed = 1.0;
        let before = state.coin_holdings()[&DUCKATS];
        state.drop_dying_crafts();
        let cut = state.actors.pop(5);
        assert_eq!(cut.job.lines[0].process, BAKE);
        assert_eq!(cut.job.lines[0].target, Some(0.0));
        assert!(cut.craft_held[0]);
        assert_eq!(cut.craft_idle_days, 0);
        assert!(cut.craft_books.is_empty());
        assert_eq!(cut.job.lines[1].process, WORK);
        assert_eq!(cut.demographics.household.count, 10.0);
        let kept = state.actors.pop(6);
        assert_eq!((kept.job.lines[0].target, kept.craft_held[0]), (Some(1.0), false));
        assert!(state.market.pops.contains(&5));
        assert_eq!(state.market.craft_drops.len(), 1);
        let drop = &state.market.craft_drops[0];
        assert_eq!((drop.pop, drop.craft, drop.labor, drop.cause), (5, BAKE, WORK, CraftDeath::Idle));
        assert!((state.coin_holdings()[&DUCKATS] - before).abs() < 1e-9);
        // A craft left at a target of 0 is off, not dying, and is not cut again.
        state.actors.pop_mut(5).craft_idle_days = 29;
        state.drop_dying_crafts();
        assert_eq!(state.actors.pop(5).craft_idle_days, 0);
        assert_eq!(state.market.craft_drops.len(), 1);
    }

    #[test]
    fn keep_a_craft_that_ran_and_one_in_a_pop_with_a_firm_share() {
        // A craft that finished a run today keeps its line and restarts its count.
        let mut state = labor_market(1);
        add_pop(&mut state, 5, [JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        state.actors.pop_mut(5).craft_idle_days = 29;
        state.actors.pop_mut(5).job.lines[0].completed = 1.0;
        state.drop_dying_crafts();
        assert_eq!(state.actors.pop(5).craft_idle_days, 0);
        assert_eq!(state.actors.pop(5).job.lines[0].target, Some(1.0));
        assert!(state.market.craft_drops.is_empty());
        // A pop that owns a firm keeps a dying craft.
        state.actors.pop_mut(1).job = Job::new([
            JobLine::new(BAKE, Some(1.0), Vec::new()),
            JobLine::new(WORK, Some(1.0), Vec::new()),
        ]);
        assert!(state.market.holds_shares(1));
        state.actors.pop_mut(1).craft_idle_days = 29;
        state.drop_dying_crafts();
        assert_eq!(state.actors.pop(1).job.lines[0].target, Some(1.0));
        assert!(state.market.craft_drops.is_empty());
    }

    #[test]
    fn cut_a_craft_that_ran_at_a_loss_and_keep_one_that_pays() {
        // Here baking spends a unit of labor. Both pops bake beside work
        // every day and sell no bread today, so today's books are no
        // revenue against the labor the run spent. Pop 5's earlier 29 days
        // also lost, so its craft is dying for its losses though it never
        // sat idle. Pop 6's earlier days paid well enough to cover today,
        // so it keeps baking.
        let mut state = labor_market(1);
        let bake = state.factuals.processes.get_mut(&BAKE).expect("bake is loaded");
        bake.inputs.push(ProcessInput::new(LABOR, 1.0, false, InputType::Destroyed, false));
        add_pop(&mut state, 5, [JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        add_pop(&mut state, 6, [JobLine::new(BAKE, Some(1.0), Vec::new()), JobLine::new(WORK, Some(1.0), Vec::new())]);
        for id in [5, 6] {
            state.actors.pop_mut(id).job.lines[0].completed = 1.0;
        }
        let (_, cost) = state.actors.pop(5).craft_day_books(0, &state.factuals, Some(&state.market));
        assert!(cost > 0.0);
        state.actors.pop_mut(5).craft_books = vec![(0.0, cost); 29];
        state.actors.pop_mut(6).craft_books = vec![(3.0 * cost, cost); 29];
        state.drop_dying_crafts();
        assert_eq!(state.market.craft_drops.len(), 1);
        let drop = &state.market.craft_drops[0];
        assert_eq!((drop.pop, drop.cause), (5, CraftDeath::Loss));
        let cut = state.actors.pop(5);
        assert_eq!((cut.job.lines[0].process, cut.job.lines[0].target), (BAKE, Some(0.0)));
        assert_eq!(cut.demographics.household.count, 10.0);
        let kept = state.actors.pop(6);
        assert_eq!(kept.job.lines[0].target, Some(1.0));
        assert_eq!(kept.demographics.household.count, 10.0);
        assert_eq!(kept.craft_books.len(), 30);
        assert_eq!(kept.craft_idle_days, 0);
    }

    /// Runs `days` days. Returns the mill runs finished, the labor bought,
    /// and the days labor was sought.
    fn run(state: &mut PlayState, days: usize) -> (f64, f64, usize) {
        let (mut runs, mut hired, mut sought) = (0.0, 0.0, 0);
        for _ in 0..days {
            state.advance_turn();
            runs += state.actors.firms[&1].production_line[0].completed;
            let labor = &state.market.goods[&LABOR];
            hired += labor.volume;
            if labor.sought > 0.0 {
                sought += 1;
            }
        }
        (runs, hired, sought)
    }

    #[test]
    fn stop_production_when_no_pop_sells_labor() {
        let mut state = labor_market(0);
        state.factuals.config.pop.labor_split_share = 0.0;
        let (runs, hired, sought) = run(&mut state, 100);
        assert_eq!(runs, 0.0);
        assert_eq!(hired, 0.0);
        // Labor rots in a day, so the bakery does not batch its runs: it
        // asks for workers on the days its stock of unsold loaves is not
        // over its cover of sales, see Firm::plan_batches.
        assert!(sought > 0 && sought < 100, "labor sought on {sought} days");
    }

    #[test]
    fn give_a_founded_owner_the_labor_its_firm_spends() {
        // The mill spends one labor a run. A new owner with no job takes a
        // work line for what one run spends, and the firm can buy it first.
        let mut state = labor_market(0);
        let mut owner = Pop::new(9);
        owner.demographics.household = Household::with_count(1.0);
        owner.job = Job::none();
        crate::playstate::give_owner_labor(&mut owner, &state.factuals, MILL, 1.0);
        assert_eq!(owner.job.lines[0].process, WORK);
        let runs = owner.job.lines[0].target.unwrap();
        assert!(runs > 0.0 && runs <= 1.0 + 1e-9, "{runs}");
        assert_eq!(owner.job.lines[1].process, 0);
        // An owner that already works that labor keeps its job.
        owner.job.lines[0].target = Some(3.0);
        crate::playstate::give_owner_labor(&mut owner, &state.factuals, MILL, 1.0);
        assert_eq!(owner.job.lines[0].target, Some(3.0));
        assert_eq!(owner.job.lines[1].process, 0);
        // A process with no labor input gives none.
        let mut idle = Pop::new(10);
        idle.job = Job::none();
        state.factuals.processes.get_mut(&MILL).unwrap().inputs.clear();
        crate::playstate::give_owner_labor(&mut idle, &state.factuals, MILL, 1.0);
        assert!(idle.job.lines.iter().all(|line| line.process == 0));
    }

    #[test]
    fn switch_a_founded_owner_to_the_firm_s_largest_labor() {
        // The mill spends one work and three haul a run. An owner that works
        // another labor switches that line to haul, the larger need, and its
        // sales records start over. Its empty slot stays empty.
        const HAUL: usize = 70;
        let mut state = labor_market(0);
        let mut haul_good = state.factuals.goods[&LABOR].clone();
        haul_good.id = HAUL;
        state.factuals.goods.insert(HAUL, haul_good);
        let mut haul = Process::new(HAUL, "haul", 0)
            .with_input(ProcessInput::new(TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(HAUL, 1.0, false));
        haul.process_tags.push(ProcessTag::Labor);
        state.factuals.processes.insert(HAUL, haul);
        state.factuals.processes.get_mut(&MILL).unwrap().inputs.push(ProcessInput::new(HAUL, 3.0, false, InputType::Destroyed, false));
        let mut owner = Pop::new(9);
        owner.demographics.household = Household::with_count(1.0);
        owner.job = Job::new([JobLine::new(0, None, Vec::new()), JobLine::new(WORK, Some(2.0), Vec::new())]);
        owner.sell_through[1] = Some(0.1);
        owner.craft_held[1] = true;
        crate::playstate::give_owner_labor(&mut owner, &state.factuals, MILL, 1.0);
        assert_eq!(owner.job.lines[1].process, HAUL);
        assert_eq!(owner.job.lines[0].process, 0);
        assert!(owner.sell_through[1].is_none());
        assert!(!owner.craft_held[1]);
        assert!(owner.job.lines[1].target.unwrap() > 0.0);
    }

    #[test]
    fn name_the_labor_each_owner_s_firms_need_once_a_firm() {
        // Pop 1 owns the bakery, which spends work. A second firm of pop 1
        // doubles its count; a firm of pop 2 names pop 2; a dead firm and a
        // pop that owns none name nothing.
        let mut state = labor_market(1);
        state.mark_owner_labor();
        assert_eq!(state.actors.pop(1).owner_labor, vec![(WORK, 1)]);
        assert!(state.actors.pop(2).owner_labor.is_empty());
        assert!(state.actors.pop(4).owner_labor.is_empty());
        let mut second = state.actors.firms[&1].clone();
        second.id = 2;
        state.actors.firms.insert(2, second.clone());
        state.market.firms.insert(2);
        state.market.issue_ownership(crate::game::market::OwnershipSubject::Firm(2), 1, 1.0);
        let mut third = second.clone();
        third.id = 3;
        state.actors.firms.insert(3, third);
        state.market.firms.insert(3);
        state.market.issue_ownership(crate::game::market::OwnershipSubject::Firm(3), 2, 1.0);
        state.mark_owner_labor();
        assert_eq!(state.actors.pop(1).owner_labor, vec![(WORK, 2)]);
        assert_eq!(state.actors.pop(2).owner_labor, vec![(WORK, 1)]);
        state.actors.firms.get_mut(&3).unwrap().dead = true;
        state.mark_owner_labor();
        assert!(state.actors.pop(2).owner_labor.is_empty());
    }

    #[test]
    fn the_largest_pop_with_a_labor_line_keeps_it() {
        // Three workers of ten households run work. The one with twenty
        // keeps it; on a tie the lowest id does.
        let mut state = labor_market(3);
        state.mark_labor_keepers();
        assert_eq!(state.actors.pop(4).labor_keep, vec![WORK]);
        assert!(state.actors.pop(5).labor_keep.is_empty());
        state.actors.pop_mut(5).demographics.household = Household::with_count(20.0);
        state.mark_labor_keepers();
        assert!(state.actors.pop(4).labor_keep.is_empty());
        assert_eq!(state.actors.pop(5).labor_keep, vec![WORK]);
        assert!(state.actors.pop(6).labor_keep.is_empty());
    }

    #[test]
    fn take_up_a_labor_nobody_sells_once_the_bakery_stays_short_of_it() {
        // No pop sells labor, so the bakery asks and finds none. That
        // shortage lasts long enough that its wage is a real one, and a pop
        // that runs no labor line splits households off to sell it. At the
        // 5% band the wage takes longer than 200 days to draw a hire.
        let mut state = labor_market(0);
        let (runs, hired, sought) = run(&mut state, 300);
        assert!(state.market.labor_splits.iter().any(|row| row.process == WORK));
        assert!(runs > 0.0 && hired > 0.0);
        assert!(sought > 0);
    }

    #[test]
    fn split_bakers_off_with_their_craft_and_let_a_worker_take_up_baking() {
        // Labor trades from the start, since pop 4 sells it. Once it has
        // traded five days in a row and pays more than baking and
        // subsistence, a tenth of a baker pop splits off to work and keeps
        // baking beside it. Splits from both bakers run the same two lines,
        // so they merge into one pop. Pop 4 only works, and baking pays more
        // than the rival it weighs, so it splits households off to bake
        // alone, and the baking pops the split makes match one another and
        // merge. The bakers' craft sits at a target of 0, so it is off, not
        // dying, and is never cut.
        // The bakers glut bread here, and the day pop 4 weighs baking
        // depends on how fast that price falls. This keeps the price rules
        // the split timing was set against: the 2% band, and unsold stock
        // counted as hard from its first day.
        let mut state = labor_market(1);
        state.factuals.config.market.price_cap = 0.20;
        state.factuals.config.market.unsold_fall = 0.005;
        state.factuals.config.market.cap_lift_step = 0.01;
        state.factuals.config.market.soft_age_days = 1.0;
        state.factuals.config.pop.labor_trade_days = 5;
        state.factuals.config.pop.labor_trade_min_days = 5;
        let people: f64 = state.actors.pops.values().map(|pop| pop.demographics.total_population()).sum();
        let (runs, _, _) = run(&mut state, 150);
        assert!(runs > 0.0);
        let splits = &state.market.labor_splits;
        assert!(!splits.is_empty());
        assert!(splits.iter().all(|row| row.turn >= 5));
        // Bakers split off to work, and the pop that only works splits off to bake.
        assert!(splits.iter().filter(|row| row.from != 4).all(|row| row.process == WORK));
        assert!(splits.iter().filter(|row| row.from == 4).all(|row| row.process == BAKE));
        assert!(splits.iter().any(|row| row.from == 4));
        assert!(splits.iter().all(|row| row.households >= 1.0));
        // A new pop never merges into pop 4. One that bakes alone has no labor line.
        assert!(splits.iter().all(|row| row.merged_into != Some(4)));
        assert!(splits.iter().any(|row| row.merged_into.is_some()));
        let alone = |pop: &Pop| pop.job.lines[0].process == BAKE && pop.job.lines[1].process == 0;
        let bakers: Vec<usize> = splits.iter().filter(|row| row.from == 4).map(|row| row.merged_into.unwrap_or(row.pop)).collect();
        assert!(bakers.iter().all(|id| alone(state.actors.pop(*id))));
        assert!(state.market.craft_drops.is_empty());
        // Only one pop a day splits off to the one process.
        for process in [WORK, BAKE] {
            let turns: Vec<u64> = splits.iter().filter(|row| row.process == process).map(|row| row.turn).collect();
            assert!(turns.windows(2).all(|pair| pair[0] < pair[1]));
        }
        // A pop waits between splits.
        for from in [2, 3, 4] {
            let turns: Vec<u64> = splits.iter().filter(|row| row.from == from).map(|row| row.turn).collect();
            assert!(turns.windows(2).all(|pair| pair[1] - pair[0] > 10), "{turns:?}");
        }
        let after: f64 = state.actors.pops.values().map(|pop| pop.demographics.total_population()).sum();
        assert!(after > 0.5 * people);
    }

    #[test]
    fn not_split_a_baker_pop_under_the_minimum_households() {
        // The bakers hold ten households each, under a minimum of 25, so
        // none splits off to work however much labor pays.
        let mut state = labor_market(1);
        state.factuals.config.pop.labor_trade_days = 5;
        state.factuals.config.pop.labor_trade_min_days = 5;
        state.factuals.config.pop.split_min_households = crate::game::config::POP_SPLIT_MIN_HOUSEHOLDS;
        run(&mut state, 100);
        assert!(state.market.labor_splits.is_empty());
    }

    #[test]
    fn run_only_on_the_labor_it_hired() {
        let mut state = labor_market(1);
        let (runs, hired, _) = run(&mut state, 300);
        assert!(runs > 0.0);
        assert!(runs <= hired + 1e-9, "{runs} runs on {hired} labor");
    }

    #[test]
    fn offer_labor_whole_even_when_it_does_not_sell() {
        let mut state = labor_market(1);
        let (_, hired, _) = run(&mut state, 60);
        // The worker makes more labor than the bakery buys, but a good gone
        // by night is offered whole. Its record is kept for the visualizer,
        // and its scale is not applied.
        assert!(hired > 0.0);
        let record = &state.actors.pop(4).offer_records[&LABOR];
        assert!(record.scale < 1.0, "{record:?}");
        assert!(record.last_offered > 0.0, "{record:?}");
    }
}

#[cfg(test)]
mod add_lines_should {
    use std::collections::HashMap;

    use super::{add_line_chance, line_candidates, line_relation, PlayState};
    use crate::game::actors::Actors;
    use crate::game::factuals::Factuals;
    use crate::game::firm::lines_should::{line, mill_and_bakery, step, BAKE, COIN, GRAIN, MILL};
    use crate::game::firm::FirmPRow;
    use crate::game::ledger::CoinLedger;
    use crate::game::market::{MarketGood, OwnershipSubject};
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;

    const BEER: usize = 10;
    const BREW: usize = 11;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn charge_capital_wear_a_run_at_its_working_decay_and_never_less_than_the_least_wear() {
        use crate::game::good::Good;
        use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
        const TOOL: usize = 40;
        const ROCK: usize = 41;
        const ORE: usize = 42;
        let mut factuals = Factuals::new();
        // A tool rots 2% a day idle and wears 5% a day in use: 5% a run.
        let good = |id: usize, decay: f64, wear: f64| Good {
            id,
            name: format!("g{id}"),
            class: None,
            decay_rate: decay,
            wear_rate: wear,
            decay_result: HashMap::new(),
            mass: 1.0,
            volume: 0.0,
            tags: std::collections::HashSet::new(),
            categories: vec![],
        };
        factuals.goods.insert(TOOL, good(TOOL, 0.02, 0.05));
        factuals.goods.insert(ROCK, good(ROCK, 0.0, 0.0));
        let mut market = crate::game::market::Market::new(1);
        market.set_amv(TOOL, 10.0);
        market.set_amv(ROCK, 10.0);
        let mine = Process::new(1, "mine", 0)
            .with_input(ProcessInput::new(TOOL, 1.0, true, InputType::Capital, false))
            .with_output(ProcessOutput::new(ORE, 1.0, true));
        let (_, spend) = super::line_terms(&mine, 2.0, &market, &factuals, 0.0, &HashMap::new(), &HashMap::new());
        near(spend, 2.0 * 10.0 * 0.05);
        // With no wear rate a run wears the decay rate.
        factuals.goods.insert(TOOL, good(TOOL, 0.04, 0.0));
        let (_, spend) = super::line_terms(&mine, 2.0, &market, &factuals, 0.0, &HashMap::new(), &HashMap::new());
        near(spend, 2.0 * 10.0 * 0.04);
        // Capital that never rots still wears the least wear a run.
        let quarry = Process::new(2, "quarry", 0)
            .with_input(ProcessInput::new(ROCK, 1.0, true, InputType::Capital, false))
            .with_output(ProcessOutput::new(ORE, 1.0, true));
        let (_, spend) = super::line_terms(&quarry, 2.0, &market, &factuals, 0.0, &HashMap::new(), &HashMap::new());
        near(spend, 2.0 * 10.0 * factuals.config.deal.min_wear);
    }

    /// # Bakery Market
    ///
    /// Pop 1 owns firm 1, a bakery baking two loaves a day from bought
    /// flour, that made a profit today and holds 100 coin. A mill could
    /// grind its flour from grain, and a brewery could brew beer from
    /// grain; both are industrial. Grain is on offer, beer is 10 units
    /// short, and beer sells at 3 like flour. Returns that state.
    fn bakery_market() -> PlayState {
        let (mut firm, mut factuals, mut market) = mill_and_bakery();
        factuals.processes.insert(BREW, step(BREW, "brew", GRAIN, BEER));
        market.set_amv(BEER, 3.0);
        let mut grain = MarketGood::new();
        grain.offered = 10.0;
        grain.sought = 10.0;
        market.goods.insert(GRAIN, grain);
        let mut beer = MarketGood::new();
        beer.unmet = 10.0;
        beer.sought = 10.0;
        market.goods.insert(BEER, beer);
        firm.production_line = vec![line(BAKE, 2.0)];
        firm.property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        firm.budget.sold_value = 10.0;
        firm.profit_avg = Some(50.0);
        let mut actors = Actors::new();
        actors.pops.insert(1, Pop::new(1));
        market.pops.insert(1);
        market.firms.insert(firm.id);
        market.issue_ownership(crate::game::market::OwnershipSubject::Firm(firm.id), 1, 1.0);
        actors.firms.insert(firm.id, firm);
        PlayState { factuals, market, actors, ledger: CoinLedger::default(), turn: 0, is_paused: false }
    }

    #[test]
    fn make_a_tech_s_desire_changes_once_when_anyone_in_the_market_holds_it() {
        use crate::game::desire::{DemoDesire, DesireTarget, DesireTargetType};
        use crate::game::household::Household;
        use crate::game::scalingfactor::ScalingFactor;
        use crate::game::species::Species;
        use crate::game::demographic_source::DemographicSource;
        use crate::game::tech::{DesireChange, DesireGood, DesireScale, DesireUse, Technology};
        use std::collections::BTreeMap;
        const BREAD: usize = 77;
        let mut state = bakery_market();
        // Species 9 wants beer; its pop is 10 households.
        let beer = DemoDesire::new(1)
            .with_tier(2)
            .with_good(DesireTarget::new(BEER, DesireTargetType::Consume, 1.0))
            .with_amount(1.0);
        state.factuals.cultures.clear();
        state.factuals.species.insert(9, Species::new(9, "brewers").with_desire(beer));
        let pop = state.actors.pops.get_mut(&1).unwrap();
        pop.demographics.species = 9;
        pop.demographics.household = Household::with_count(10.0);
        let grain = |efficiency| DesireGood { good: GRAIN, efficiency, kind: DesireUse::Consume };
        let bread = DesireChange::AddDesire { goods: vec![DesireGood { good: BREAD, efficiency: 1.0, kind: DesireUse::Consume }], amount: 1.0, tier: 2, scalar: DesireScale::Household, decay: 1.0 };
        // Start tech 1 adds grain to beer at 2; tech 2, which only the
        // bakery will know, adds grain at 1 and a bread desire; tech 3 no
        // one knows.
        let mut techs = BTreeMap::new();
        for (id, start, changes) in [
            (1, true, vec![DesireChange::AddGood { to: BEER, good: grain(2.0) }]),
            (2, false, vec![DesireChange::AddGood { to: BEER, good: grain(1.0) }, bread]),
            (3, false, vec![DesireChange::RemoveDesire { with: BEER }]),
        ] {
            let mut tech = Technology::new(id, format!("tech {id}"), 10.0, &["any"]);
            tech.start = start;
            tech.desire_changes = changes;
            techs.insert(id, tech);
        }
        state.factuals.tech_tree.insert_techs(techs).unwrap();
        let held = |state: &PlayState| -> Vec<Vec<(usize, f64)>> {
            state.actors.pops[&1].desires[2].iter().map(|d| d.target.iter().map(|t| (t.good, t.efficiency)).collect()).collect()
        };
        state.apply_tech_desires();
        assert_eq!(state.market.desire_techs.iter().copied().collect::<Vec<_>>(), vec![1]);
        // The pop desire was never made here, so only the species' copy
        // changes; give the pop its copy and sync.
        let demo = state.factuals.species[&9].find_desire(1).unwrap().clone();
        let made = demo.create_desire(&state.actors.pops[&1], DemographicSource::Species(9));
        state.actors.pops.get_mut(&1).unwrap().desires[2].push(made);
        assert_eq!(held(&state), vec![vec![(BEER, 1.0), (GRAIN, 2.0)]]);
        // The bakery learns tech 2: grain stays at 2 and bread is added once.
        state.actors.firms.get_mut(&1).unwrap().tech.unlocked.insert(2);
        state.apply_tech_desires();
        state.apply_tech_desires();
        assert_eq!(state.market.desire_techs.iter().copied().collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(held(&state), vec![vec![(BEER, 1.0), (GRAIN, 2.0)], vec![(BREAD, 1.0)]]);
        assert_eq!(state.actors.pops[&1].desires[2][1].amount, 10.0);
    }

    #[test]
    fn not_offer_a_line_neither_the_firm_nor_its_market_has_unlocked() {
        // The brewery is locked behind tech 7, so only the mill is offered
        // until the firm, or its market, knows tech 7.
        let mut state = bakery_market();
        crate::game::techtree::lock_behind(&mut state.factuals, 7, &[BREW], &[]);
        let offered = |state: &PlayState| -> Vec<usize> {
            line_candidates(&state.actors.firms[&1], &state.factuals, &state.market).iter().map(|row| row.process).collect()
        };
        assert_eq!(offered(&state), vec![MILL]);
        state.actors.firms.get_mut(&1).unwrap().tech.unlocked.insert(7);
        assert_eq!(offered(&state), vec![MILL, BREW]);
        state.actors.firms.get_mut(&1).unwrap().tech.unlocked.clear();
        state.market.tech.unlocked.insert(7);
        assert_eq!(offered(&state), vec![MILL, BREW]);
    }

    #[test]
    fn learn_from_today_s_runs_and_spread_a_firm_s_tech_to_the_market() {
        use crate::game::job::{Job, JobLine};
        use crate::game::process::{InputType, Process, ProcessInput, ProcessOutput};
        use crate::game::tech::Technology;
        use std::collections::BTreeMap;
        const WHITTLE: usize = 50;
        let mut state = bakery_market();
        // A pop craft of category wood, and the bakery's line of category baking.
        let mut whittle = Process::new(WHITTLE, "whittle", 0)
            .with_input(ProcessInput::new(crate::game::good::TIME, 1.0, false, InputType::Destroyed, false))
            .with_output(ProcessOutput::new(GRAIN, 1.0, false));
        whittle.categories = vec!["wood".into()];
        state.factuals.processes.insert(WHITTLE, whittle);
        state.factuals.processes.get_mut(&BAKE).unwrap().categories = vec!["baking".into()];
        state.factuals.tech_tree.insert_techs(BTreeMap::from([
            (7, Technology::new(7, "carving", 1000.0, &["wood"])),
            (8, Technology::new(8, "ovens", 6.0, &["baking"])),
        ]))
        .unwrap();
        state.factuals.link_techs().unwrap();
        let mut craft = JobLine::new(WHITTLE, Some(3.0), Vec::new());
        craft.completed = 3.0;
        state.actors.pops.get_mut(&1).unwrap().job = Job::new([craft, JobLine::new(0, None, Vec::new())]);
        state.actors.firms.get_mut(&1).unwrap().production_line[0].completed = 4.0;
        // The pop's runs teach the market at the pop rate; the bakery's
        // teach the bakery 1 a run.
        let rate = state.factuals.config.tech.pop_experience_rate;
        assert!(rate < 1.0);
        state.learn_by_experience();
        assert!((state.market.tech.experience_toward(7) - 3.0 * rate).abs() < 1e-9);
        let firm = &state.actors.firms[&1];
        assert!((firm.tech.experience_toward(8) - 4.0).abs() < 1e-9);
        assert_eq!(state.market.tech.experience_toward(8), 0.0);
        // Two more runs pay for ovens, which the bakery alone knows.
        state.actors.firms.get_mut(&1).unwrap().production_line[0].completed = 2.0;
        state.actors.pops.get_mut(&1).unwrap().job.lines[0].completed = 0.0;
        state.turn = 5;
        state.learn_by_experience();
        assert!(state.actors.firms[&1].tech.knows(8));
        assert!(!state.market.tech.knows(8));
        let unlock = crate::game::techtree::TechUnlock { turn: 5, tech: 8, firm: Some(1), by_spread: false };
        assert_eq!(state.market.tech_unlocks, vec![unlock]);
        // One holder spreads it to the market in spread_days days.
        state.factuals.config.tech.spread_days = 10.0;
        for _ in 0..9 {
            state.spread_tech();
        }
        assert!(!state.market.tech.knows(8));
        state.spread_tech();
        assert!(state.market.tech.knows(8));
        assert!(state.market.tech_unlocks.last().unwrap().by_spread);
    }

    #[test]
    fn buy_research_at_the_market_price_up_to_the_budget_and_turn_it_into_experience() {
        use crate::game::actor::Actor;
        use crate::game::good::{Good, GoodTag};
        use crate::game::pop::SellOffer;
        use crate::game::pop_property::PopPRow;
        use crate::game::tech::Technology;
        use rand::SeedableRng;
        use std::collections::{BTreeMap, HashSet};
        const RESEARCH: usize = 60;
        let mut state = bakery_market();
        state.factuals.goods.insert(
            RESEARCH,
            Good {
                id: RESEARCH,
                name: "research".into(),
                class: None,
                decay_rate: 1.0,
                wear_rate: 0.0,
                decay_result: HashMap::new(),
                mass: 0.0,
                volume: 0.0,
                tags: HashSet::from([GoodTag::Research]),
                categories: vec![],
            },
        );
        assert_eq!(state.factuals.research_good(), Some(RESEARCH));
        state.market.set_amv(RESEARCH, 2.0);
        // The bakery's industry is baking. Kilns, tier 0, the market knows.
        // Ovens and hearths are tier 0 too; fine ovens, tier 1, need ovens.
        state.factuals.processes.get_mut(&BAKE).unwrap().categories = vec!["baking".into()];
        let mut fine = Technology::new(9, "fine ovens", 100.0, &["baking"]);
        fine.parents = vec![8];
        state.factuals.tech_tree.insert_techs(BTreeMap::from([
            (7, Technology::new(7, "kilns", 100.0, &["baking"])),
            (8, Technology::new(8, "ovens", 100.0, &["baking"])),
            (9, fine),
            (10, Technology::new(10, "hearths", 100.0, &["baking"])),
            (11, Technology::new(11, "brewing", 100.0, &["brewing"])),
        ]))
        .unwrap();
        state.market.tech.unlocked.insert(7);
        assert_eq!(state.actors.firms[&1].research_targets(&state.factuals, &state.market.tech), vec![8]);
        // A pop offers ten research. A budget of 7 at a price of 2 buys 3.
        state.actors.pops.get_mut(&1).unwrap().property.insert(RESEARCH, PopPRow::new(10.0));
        let shop = |state: &mut PlayState, budget: f64| -> (f64, f64) {
            let mut firm = state.actors.firms.remove(&1).unwrap();
            firm.research_budget = budget;
            let coin = firm.holding(COIN);
            let mut pops = vec![state.actors.pops.remove(&1).unwrap()];
            let mut offers = vec![SellOffer { seller: Actor::Pop(1), good: RESEARCH, amount: 10.0 }];
            let mut rng = rand::rngs::StdRng::seed_from_u64(3);
            crate::game::pop::shop_firm(&mut firm, &mut [], &mut [], &mut pops, &state.market, &state.factuals, &mut offers, &mut rng);
            let bought = (firm.holding(RESEARCH), coin - firm.holding(COIN));
            state.actors.pops.insert(1, pops.pop().unwrap());
            state.actors.firms.insert(1, firm);
            bought
        };
        let (units, paid) = shop(&mut state, 7.0);
        assert!((units - 3.0).abs() < 1e-9, "{units}");
        assert!((paid - 6.0).abs() < 1e-9, "{paid}");
        assert_eq!(state.actors.firms[&1].research_budget, 7.0);
        // Turned into log2(1 + 3) = 2 experience toward ovens, spent, and booked.
        state.turn = 4;
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert!((firm.tech.experience_toward(8) - 2.0).abs() < 1e-9);
        assert_eq!(firm.tech.experience_toward(10), 0.0);
        assert_eq!(firm.holding(RESEARCH), 0.0);
        assert!((firm.budget.research - 6.0).abs() < 1e-9);
        // A second focus splits it equally with hearths, the next tier 0 tech.
        state.actors.firms.get_mut(&1).unwrap().research_focus = 2;
        state.actors.firms.get_mut(&1).unwrap().property.insert(RESEARCH, FirmPRow::new().with_quantity(7.0));
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert!((firm.tech.experience_toward(8) - 3.5).abs() < 1e-9);
        assert!((firm.tech.experience_toward(10) - 1.5).abs() < 1e-9);
        // With nothing left to research in its industry, the firm buys none.
        state.market.tech.unlocked.extend([8, 9, 10]);
        let (units, paid) = shop(&mut state, 7.0);
        assert_eq!((units, paid), (0.0, 0.0));
        // No budget buys none either.
        state.market.tech.unlocked.remove(&10);
        let (units, _) = shop(&mut state, 0.0);
        assert_eq!(units, 0.0);
    }

    #[test]
    fn convert_general_and_specialized_research_by_the_targets_it_suits() {
        use crate::game::good::{Good, GoodTag};
        use crate::game::tech::Technology;
        use std::collections::{BTreeMap, HashSet};
        const GENERAL: usize = 60;
        const BAKING: usize = 61;
        const BREWING: usize = 62;
        let research = |id: usize, categories: &[&str]| Good {
            id,
            name: format!("research {id}"),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 0.0,
            volume: 0.0,
            tags: HashSet::from([GoodTag::Research]),
            categories: categories.iter().map(|tag| tag.to_string()).collect(),
        };
        let mut state = bakery_market();
        state.factuals.goods.insert(GENERAL, research(GENERAL, &[]));
        state.factuals.goods.insert(BAKING, research(BAKING, &["baking"]));
        state.factuals.goods.insert(BREWING, research(BREWING, &["brewing"]));
        assert_eq!(state.factuals.research_goods(), vec![GENERAL, BAKING, BREWING]);
        for (good, price) in [(GENERAL, 2.0), (BAKING, 3.0), (BREWING, 5.0)] {
            state.market.set_amv(good, price);
        }
        state.factuals.processes.get_mut(&BAKE).unwrap().categories = vec!["baking".into()];
        state
            .factuals
            .tech_tree
            .insert_techs(BTreeMap::from([
                (7, Technology::new(7, "kilns", 100.0, &["baking"])),
                (8, Technology::new(8, "ovens", 1000.0, &["baking"])),
                (10, Technology::new(10, "hearths", 1000.0, &["baking"])),
            ]))
            .unwrap();
        state.market.tech.unlocked.insert(7);
        state.turn = 4;
        let hold = |state: &mut PlayState, good: usize, units: f64| {
            state.actors.firms.get_mut(&1).unwrap().property.insert(good, FirmPRow::new().with_quantity(units));
        };
        // The single general good converts as log2(1 + units): 3 gives 2.
        hold(&mut state, GENERAL, 3.0);
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.research_targets(&state.factuals, &state.market.tech), vec![8]);
        assert!((firm.tech.experience_toward(8) - 2.0).abs() < 1e-12);
        assert_eq!(firm.holding(GENERAL), 0.0);
        assert!((firm.budget.research - 6.0).abs() < 1e-9);
        state.actors.firms.get_mut(&1).unwrap().tech.experience.clear();
        state.actors.firms.get_mut(&1).unwrap().budget.research = 0.0;
        // Baking research suits the baking target. Brewing research suits
        // none, so it stays held. 3 baking gives log2(4) = 2.
        hold(&mut state, BAKING, 3.0);
        hold(&mut state, BREWING, 5.0);
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert!((firm.tech.experience_toward(8) - 2.0).abs() < 1e-12);
        assert_eq!(firm.holding(BAKING), 0.0);
        assert_eq!(firm.holding(BREWING), 5.0);
        assert!((firm.budget.research - 9.0).abs() < 1e-9);
        // General and baking research together: log2(1 + 7) = 3, split by
        // units. Two targets split the general half equally, and the baking
        // half goes to both, since both are baking.
        state.actors.firms.get_mut(&1).unwrap().tech.experience.clear();
        state.actors.firms.get_mut(&1).unwrap().research_focus = 2;
        hold(&mut state, GENERAL, 3.0);
        hold(&mut state, BAKING, 4.0);
        state.convert_research();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.research_targets(&state.factuals, &state.market.tech), vec![8, 10]);
        let total = firm.tech.experience_toward(8) + firm.tech.experience_toward(10);
        assert!((total - 3.0).abs() < 1e-12, "{total}");
        assert!((firm.tech.experience_toward(8) - 1.5).abs() < 1e-12);
        assert!((firm.tech.experience_toward(10) - 1.5).abs() < 1e-12);
        assert_eq!(firm.holding(BREWING), 5.0);
        // No target keeps every research good held.
        state.market.tech.unlocked.extend([8, 10]);
        hold(&mut state, GENERAL, 2.0);
        state.convert_research();
        assert_eq!(state.actors.firms[&1].holding(GENERAL), 2.0);
    }

    #[test]
    fn buy_eligible_research_goods_in_id_order_within_one_budget() {
        use crate::game::actor::Actor;
        use crate::game::good::{Good, GoodTag};
        use crate::game::pop::SellOffer;
        use crate::game::pop_property::PopPRow;
        use crate::game::tech::Technology;
        use rand::SeedableRng;
        use std::collections::{BTreeMap, HashSet};
        const GENERAL: usize = 60;
        const BAKING: usize = 61;
        const BREWING: usize = 62;
        let research = |id: usize, categories: &[&str]| Good {
            id,
            name: format!("research {id}"),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: HashMap::new(),
            mass: 0.0,
            volume: 0.0,
            tags: HashSet::from([GoodTag::Research]),
            categories: categories.iter().map(|tag| tag.to_string()).collect(),
        };
        let mut state = bakery_market();
        state.factuals.goods.insert(GENERAL, research(GENERAL, &[]));
        state.factuals.goods.insert(BAKING, research(BAKING, &["baking"]));
        state.factuals.goods.insert(BREWING, research(BREWING, &["brewing"]));
        for good in [GENERAL, BAKING, BREWING] {
            state.market.set_amv(good, 2.0);
        }
        state.factuals.processes.get_mut(&BAKE).unwrap().categories = vec!["baking".into()];
        state
            .factuals
            .tech_tree
            .insert_techs(BTreeMap::from([
                (7, Technology::new(7, "kilns", 100.0, &["baking"])),
                (8, Technology::new(8, "ovens", 1000.0, &["baking"])),
            ]))
            .unwrap();
        state.market.tech.unlocked.insert(7);
        for good in [GENERAL, BAKING, BREWING] {
            state.actors.pops.get_mut(&1).unwrap().property.insert(good, PopPRow::new(10.0));
        }
        // A budget of 15 at a price of 2 pays for 7 units. General research,
        // the lowest id, goes first and takes the 4 offered. Baking research
        // takes the 3 left. Brewing research suits no target.
        let mut firm = state.actors.firms.remove(&1).unwrap();
        firm.research_budget = 15.0;
        let coin = firm.holding(COIN);
        let mut pops = vec![state.actors.pops.remove(&1).unwrap()];
        let mut offers = vec![
            SellOffer { seller: Actor::Pop(1), good: BREWING, amount: 10.0 },
            SellOffer { seller: Actor::Pop(1), good: BAKING, amount: 10.0 },
            SellOffer { seller: Actor::Pop(1), good: GENERAL, amount: 4.0 },
        ];
        let mut rng = rand::rngs::StdRng::seed_from_u64(3);
        crate::game::pop::shop_firm(&mut firm, &mut [], &mut [], &mut pops, &state.market, &state.factuals, &mut offers, &mut rng);
        assert_eq!(firm.holding(GENERAL), 4.0);
        assert_eq!(firm.holding(BAKING), 3.0);
        assert_eq!(firm.holding(BREWING), 0.0);
        assert!((coin - firm.holding(COIN) - 14.0).abs() < 1e-9);
    }

    #[test]
    fn weight_a_related_line_over_an_unrelated_one() {
        // The mill makes the bakery's flour, so it carries the input
        // weight of 6. The brewery ties to nothing. Both clear 2 on a spend
        // of 1, so both score the same and stay open, the mill at six times
        // the weight.
        let state = bakery_market();
        let firm = &state.actors.firms[&1];
        let factuals = &state.factuals;
        let lines: Vec<&crate::game::process::Process> = firm
            .production_line
            .iter()
            .filter_map(|line| factuals.get_process(line.process))
            .collect();
        let ties = line_relation(&factuals.processes[&MILL], &lines, factuals).unwrap();
        assert!(ties.input && !ties.output && !ties.shared);
        near(ties.factor(factuals), 6.0);
        assert_eq!(line_relation(&factuals.processes[&BREW], &lines, factuals), None);
        let found = line_candidates(firm, factuals, &state.market);
        let weights: HashMap<usize, f64> = found.iter().map(|row| (row.process, row.weight)).collect();
        assert_eq!(weights.len(), 2, "{found:?}");
        // Past the selection part, the mill weighs six times the brewery.
        let rest = |process: usize| {
            let row = found.iter().find(|row| row.process == process).unwrap();
            assert!(row.profit_weight > 0.0);
            near(row.weight, row.profit_weight * row.relation_factor * row.security_factor);
            row.weight / row.profit_weight
        };
        near(rest(MILL) / rest(BREW), 6.0);
    }

    #[test]
    fn charge_the_managerial_cost_to_an_unrelated_line_only() {
        // A cost of 5 a day sinks the brewery's margin of 2; the mill pays none.
        let mut state = bakery_market();
        state.factuals.config.firm.unrelated_line_cost = 5.0;
        let found = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market);
        let processes: Vec<usize> = found.iter().map(|row| row.process).collect();
        assert_eq!(processes, vec![MILL]);
    }

    #[test]
    fn take_the_chance_down_by_the_factor_for_each_line() {
        let factuals = Factuals::new();
        // A one-line firm tries on 10% of days, and each line past the
        // first halves that.
        near(add_line_chance(&factuals, 1, 0.0), 0.10);
        near(add_line_chance(&factuals, 2, 0.0), 0.05);
        near(add_line_chance(&factuals, 3, 0.0), 0.025);
        near(add_line_chance(&factuals, 4, 0.0), 0.0125);
        // A gap raises the chance: half a run's gap triples it, held to 50%.
        near(add_line_chance(&factuals, 1, 0.5), 0.3);
        near(add_line_chance(&factuals, 1, 1.0), 0.5);
        near(add_line_chance(&factuals, 1, 5.0), 0.5);
        near(add_line_chance(&factuals, 2, 1.0), 0.25);
        // A factor of 0 stops a firm with two lines from adding a third.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 0.0;
        state.actors.firms.get_mut(&1).unwrap().production_line.push(line(MILL, 1.0));
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 2);
    }

    #[test]
    fn let_an_owner_pay_for_a_line_its_firm_cannot() {
        // The bakery made no profit and has no smoothed profit, so it adds
        // nothing on its own. Once beer has been short ten days its owner,
        // with 100 spare coin, pays the brewery's cost into the firm.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        firm.budget.sold_value = 0.0;
        firm.profit_avg = Some(0.0);
        state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(100.0));
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
        assert!(state.market.reinvestments.is_empty());
        state.market.goods.get_mut(&BEER).unwrap().shortage_pressure = state.factuals.config.market.pressure_select_min;
        let cost = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market)
            .iter()
            .find(|row| row.process == BREW)
            .unwrap()
            .cost;
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line.len(), 2);
        assert_eq!(firm.production_line[1].process, BREW);
        near(firm.line_fund, cost);
        near(firm.owner_funded, cost);
        near(firm.property[&COIN].quantity, 100.0 + cost);
        near(state.actors.pops[&1].holding(COIN), 100.0 - cost);
        assert_eq!(state.market.reinvestments.len(), 1);
        assert_eq!(state.market.reinvestments[0].good, BEER);
        assert_eq!(state.market.reinvestments[0].pop, 1);
        // No share of spare coin, or too little of it, pays for nothing.
        for (share, coin) in [(0.0, 100.0), (0.5, 2.0 * cost - 1e-6)] {
            let mut state = bakery_market();
            state.factuals.config.firm.add_line_chance = 1.0;
            state.factuals.config.firm.add_line_factor = 1.0;
            state.factuals.config.pop.starting_coin_days = 0.0;
            state.factuals.config.firm.owner_reinvest_share = share;
            let firm = state.actors.firms.get_mut(&1).unwrap();
            firm.budget.sold_value = 0.0;
            firm.profit_avg = Some(0.0);
            state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(coin));
            state.market.goods.get_mut(&BEER).unwrap().short_days = 10;
            state.add_firm_lines();
            assert_eq!(state.actors.firms[&1].production_line.len(), 1, "share {share} coin {coin}");
        }
    }

    #[test]
    fn add_no_line_to_a_settling_firm_whoever_would_pay() {
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.actors.firms.get_mut(&1).unwrap().budget.sold_value = 0.0;
        state.market.goods.get_mut(&BEER).unwrap().shortage_pressure = state.factuals.config.market.pressure_select_min;
        state.actors.firms.get_mut(&1).unwrap().settling = true;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
        // The same firm, settled, adds the line.
        state.actors.firms.get_mut(&1).unwrap().settling = false;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 2);
        // An owner with coin to pay in is held back just the same.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.factuals.config.pop.starting_coin_days = 0.0;
        state.actors.pops.get_mut(&1).unwrap().property.insert(COIN, PopPRow::new(1000.0));
        state.market.goods.get_mut(&BEER).unwrap().short_days = 10;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        firm.budget.sold_value = 0.0;
        firm.profit_avg = Some(0.0);
        firm.settling = true;
        state.add_firm_lines();
        assert!(state.market.reinvestments.is_empty());
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
    }

    #[test]
    fn add_a_line_for_a_good_nobody_supplies_to_a_firm_without_a_profit_today() {
        // No sales today is no profit, so the bakery adds nothing until
        // beer has been short ten days with no firm supplying it. Then only
        // the brewery is drawn from, paid out of the smoothed profit.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.actors.firms.get_mut(&1).unwrap().budget.sold_value = 0.0;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
        state.market.goods.get_mut(&BEER).unwrap().shortage_pressure = state.factuals.config.market.pressure_select_min;
        assert!(state.idle_short_goods().contains(&BEER));
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line.len(), 2);
        assert_eq!(firm.production_line[1].process, BREW);
        // A firm with no smoothed profit adds nothing.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        firm.budget.sold_value = 0.0;
        firm.profit_avg = Some(0.0);
        state.market.goods.get_mut(&BEER).unwrap().short_days = 10;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
    }

    #[test]
    fn count_worked_labor_as_reachable_on_a_day_nobody_offers_it() {
        // Nobody offers grain, so the brewery is out of reach until grain
        // counts as worked.
        let mut state = bakery_market();
        state.market.goods.get_mut(&GRAIN).unwrap().offered = 0.0;
        let firm = &state.actors.firms[&1];
        let found = line_candidates(firm, &state.factuals, &state.market);
        assert!(found.iter().all(|row| row.process != BREW), "{found:?}");
        let found = super::line_candidates_worked(firm, &state.factuals, &state.market, &std::collections::HashSet::from([GRAIN]), &HashMap::new());
        assert!(found.iter().any(|row| row.process == BREW), "{found:?}");
    }

    #[test]
    fn add_a_line_to_the_firm_without_a_second_owner_pop() {
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line.len(), 2);
        let added = &firm.production_line[1];
        assert!([MILL, BREW].contains(&added.process), "{added:?}");
        assert_eq!(added.target, Some(state.factuals.config.firm.found_target));
        assert_eq!(state.actors.pops.len(), 1);
        assert_eq!(state.market.pops.len(), 1);
        assert_eq!(state.market.firms.len(), 1);
        assert_eq!(state.market.firms_held_by(1), vec![1]);
        assert!(state.market.foundings.is_empty());
    }

    #[test]
    fn add_no_line_to_a_firm_without_spare_coin() {
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.actors.firms.get_mut(&1).unwrap().reserve_target = 100.0;
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
    }

    #[test]
    fn add_only_a_line_whose_good_has_demand() {
        // Beer is sought only 0.5 past what is offered, under the 1 unit of
        // one least brew. The bakery's own two runs a day use flour, so only
        // the mill has demand, and it is the line added.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.market.goods.get_mut(&BEER).unwrap().unmet = 0.5;
        state.market.goods.get_mut(&BEER).unwrap().sought = 0.5;
        let found = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market);
        let beer = found.iter().find(|row| row.process == BREW).unwrap();
        near(beer.demand, 0.5);
        near(beer.run_output, 1.0);
        let mill = found.iter().find(|row| row.process == MILL).unwrap();
        near(mill.demand, 2.0);
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line.len(), 2);
        assert_eq!(firm.production_line[1].process, MILL);
        let pick = firm.line_log[0];
        assert_eq!(pick.process, MILL);
        assert_eq!(pick.relation, Some(6.0));
        assert_eq!(pick.pool, 1);
        assert_eq!(pick.all_pool, 2);
        near(pick.share, 1.0);
    }

    #[test]
    fn add_no_line_that_the_first_lines_next_run_needs_the_coin_for() {
        // The bakery's next run buys 2 flour at 3: 6 coin. A purse of 6 has
        // nothing spare, and a purse of 100 does.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        let firm = state.actors.firms.get_mut(&1).unwrap();
        near(firm.first_line_cost(&state.factuals, &state.market), 6.0);
        firm.property.insert(COIN, FirmPRow::new().with_quantity(6.0));
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
        state.actors.firms.get_mut(&1).unwrap().property.insert(COIN, FirmPRow::new().with_quantity(100.0));
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 2);
    }

    #[test]
    fn weight_by_return_on_cost_and_not_by_price() {
        // A margin of 2 on a spend of 1 is a return of 2: weight ln 3.
        let (weight, roi) = super::profit_weight(2.0, 1.0);
        near(weight, 3.0_f64.ln());
        near(roi, 2.0);
        // A dear good on a thin margin gets the floor, not its price.
        let (thin, _) = super::profit_weight(0.05, 10.0);
        near(thin, 0.01);
        // A margin of 1000 on a spend of 10 weighs about four and a half
        // times one that doubles its money, not five hundred times.
        let (rich, _) = super::profit_weight(1000.0, 10.0);
        assert!(rich / weight < 5.0 && rich > weight, "{rich}");
    }

    #[test]
    fn multiply_the_ties_that_hold_and_leave_out_shared_capital() {
        use crate::game::process::{InputType, ProcessInput};
        let state = bakery_market();
        let factuals = &state.factuals;
        let bake = &factuals.processes[&BAKE];
        // Flour into bread: a line making bread and needing flour.
        // This one makes flour from bread, so it makes a bakery input and
        // needs a bakery output: 6 times 6.
        let both = step(20, "loop", 4, 3);
        let ties = line_relation(&both, &[bake], factuals).unwrap();
        assert!(ties.input && ties.output);
        near(ties.factor(factuals), 36.0);
        // A candidate sharing only a tool, as capital, with the bakery ties
        // to nothing, so the unrelated cost applies to it.
        let tool = |process: crate::game::process::Process| {
            process.with_input(ProcessInput::new(77, 1.0, true, InputType::Capital, false))
        };
        let with_tool = tool(step(21, "bake with tool", 3, 4));
        let cap_only = tool(step(22, "other", 55, 56));
        assert_eq!(line_relation(&cap_only, &[&with_tool], factuals), None);
        // Spending the same flour does tie them, at the shared weight.
        let shares = step(23, "pasta", 3, 57);
        let ties = line_relation(&shares, &[&with_tool], factuals).unwrap();
        assert!(ties.shared && !ties.input && !ties.output);
        near(ties.factor(factuals), 1.25);
    }

    #[test]
    fn weight_a_line_that_makes_what_the_firm_struggles_to_buy() {
        // The bakery sought 10 flour a day and got 2: a shortfall of 0.8, so
        // the mill's weight is multiplied by 1 + 4 * 0.8. The brewery makes
        // nothing the firm spends.
        let mut state = bakery_market();
        state.actors.firms.get_mut(&1).unwrap().input_gap.insert(3, (10.0, 2.0));
        let found = line_candidates(&state.actors.firms[&1], &state.factuals, &state.market);
        let mill = found.iter().find(|row| row.process == MILL).unwrap();
        let brew = found.iter().find(|row| row.process == BREW).unwrap();
        near(mill.security_factor, 4.2);
        near(brew.security_factor, 1.0);
        near(mill.demand_security, 8.0);
        assert_eq!(mill.reason, crate::game::firm::LineReason::Security);
        // The shortfall alone is demand: the mill passes the gate with no
        // own use and no market demand for flour.
        state.actors.firms.get_mut(&1).unwrap().production_line[0].target = Some(0.0);
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.market.goods.get_mut(&BEER).unwrap().unmet = 0.0;
        state.market.goods.get_mut(&BEER).unwrap().sought = 0.0;
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line.len(), 2);
        assert_eq!(firm.production_line[1].process, MILL);
        assert_eq!(firm.line_log[0].reason, crate::game::firm::LineReason::Security);
        near(firm.line_log[0].security_factor, 4.2);
    }

    #[test]
    fn pay_for_a_new_line_out_of_profit_and_not_the_purse() {
        // The purse holds 100 and could pay for either line, but the firm's
        // profit surplus is 0.5 a day, so five days of it, 2.5, cannot pay
        // for a line that costs more. No line is added until the surplus
        // can.
        let mut state = bakery_market();
        state.factuals.config.firm.add_line_chance = 1.0;
        state.factuals.config.firm.add_line_factor = 1.0;
        state.actors.firms.get_mut(&1).unwrap().profit_avg = Some(0.5);
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
        state.actors.firms.get_mut(&1).unwrap().profit_avg = Some(-3.0);
        state.add_firm_lines();
        assert_eq!(state.actors.firms[&1].production_line.len(), 1);
        state.actors.firms.get_mut(&1).unwrap().profit_avg = Some(50.0);
        state.add_firm_lines();
        let firm = &state.actors.firms[&1];
        assert_eq!(firm.production_line.len(), 2);
        assert_eq!(firm.line_age.get(&firm.production_line[1].process), Some(&0));
    }
}


#[cfg(test)]
mod religion_should {
    use super::coin_ledger_should::{closed_market, DUCKATS};
    use crate::game::demographic_source::DemographicSource;
    use crate::game::desire::{DemoDesire, DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::Good;
    use crate::game::institution::InstitutionData;
    use crate::game::religion::{Religion, NO_RELIGION};

    const FAITH: usize = 1;
    const SERVICES: usize = 109;

    /// A religion whose believers want services, at common tier.
    fn faith(attraction: f64) -> Religion {
        let mut demo = DemoDesire::new(7)
            .with_good(DesireTarget::new(SERVICES, DesireTargetType::Consume, 1.0))
            .with_amount(1.0);
        demo.tier = 1;
        Religion::new(FAITH, "faith").with_attraction(attraction).with_desire(demo)
    }

    fn religious_desires(state: &super::PlayState, id: usize) -> usize {
        state.actors.pop(id).desires.iter().flatten().filter(|desire| desire.source == DemographicSource::Religion(FAITH)).count()
    }

    #[test]
    fn give_a_convert_its_religion_s_desires_and_take_them_when_it_falls_away() {
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(Religion::new(NO_RELIGION, "none")).with_religion(faith(1.0));
        let factuals = std::mem::replace(&mut state.factuals, Factuals::new());
        let pop = state.actors.pop_mut(2);
        pop.set_religion(FAITH, &factuals);
        assert_eq!(pop.demographics.religion, FAITH);
        let desire = pop.desires[1].iter().find(|desire| desire.source == DemographicSource::Religion(FAITH)).unwrap();
        // Scaled to the pop's ten households.
        assert_eq!(desire.amount, 10.0);
        pop.set_religion(NO_RELIGION, &factuals);
        assert_eq!(pop.demographics.religion, NO_RELIGION);
        assert!(pop.desires.iter().flatten().all(|desire| desire.source != DemographicSource::Religion(FAITH)));
        state.factuals = factuals;
    }

    #[test]
    fn convert_every_reconsidering_pop_when_the_placeholder_draws_no_one() {
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0)).with_religion(faith(1.0));
        state.factuals.config.religion.reconsider_chance = 1.0;
        state.drift_religions();
        for id in [1, 2, 3] {
            assert_eq!(state.actors.pop(id).demographics.religion, FAITH);
            assert_eq!(religious_desires(&state, id), 1);
        }
    }

    #[test]
    fn let_every_believer_fall_away_when_only_the_placeholder_draws() {
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(Religion::new(NO_RELIGION, "none")).with_religion(faith(0.0));
        let factuals = std::mem::replace(&mut state.factuals, Factuals::new());
        for id in [1, 2, 3] {
            state.actors.pop_mut(id).set_religion(FAITH, &factuals);
        }
        state.factuals = factuals;
        state.factuals.config.religion.reconsider_chance = 1.0;
        state.drift_religions();
        for id in [1, 2, 3] {
            assert_eq!(state.actors.pop(id).demographics.religion, NO_RELIGION);
            assert_eq!(religious_desires(&state, id), 0);
        }
    }

    #[test]
    fn change_no_one_without_the_placeholder_or_when_the_chance_is_zero() {
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(faith(1.0));
        state.factuals.config.religion.reconsider_chance = 1.0;
        state.drift_religions();
        assert!([1, 2, 3].iter().all(|&id| state.actors.pop(id).demographics.religion == NO_RELIGION));
        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new()).with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0)).with_religion(faith(1.0));
        state.factuals.config.religion.reconsider_chance = 0.0;
        state.drift_religions();
        assert!([1, 2, 3].iter().all(|&id| state.actors.pop(id).demographics.religion == NO_RELIGION));
    }

    #[test]
    fn balance_the_coin_ledger_every_day_with_a_church() {
        let mut state = closed_market();
        let services = Good {
            id: SERVICES,
            name: "religious services".into(),
            class: None,
            decay_rate: 1.0,
            wear_rate: 0.0,
            decay_result: Default::default(),
            mass: 0.0,
            volume: 0.0,
            tags: Default::default(),
            categories: vec![],
        };
        state.factuals.goods.insert(SERVICES, services);
        let mut church = InstitutionData::church(1, "church", FAITH);
        church.services_good = Some(SERVICES);
        church.poor_gift_per_household = 0.5;
        church.festival_reserve_per_household = 2.0;
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new())
            .with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0))
            .with_religion(faith(1.0))
            .with_institution(church);
        state.factuals.config.religion.reconsider_chance = 1.0;
        let start: f64 = state.coin_holdings().values().sum();
        let mut tithe = 0.0;
        let mut moved = 0.0;
        for _ in 0..30 {
            state.advance_turn();
            let day = &state.actors.institution(1).last_day;
            tithe += day.tithe;
            moved += day.coin_moved();
        }
        assert!(tithe > 0.0);
        assert!(moved > tithe);
        let mut minted = 0.0;
        let mut sinks = 0.0;
        for day in &state.ledger.days {
            let flows = day.coins[&DUCKATS];
            assert!(flows.balances(), "turn {} is off by {}", day.turn, flows.imbalance());
            minted += flows.sources();
            sinks += flows.sinks();
        }
        let end: f64 = state.coin_holdings().values().sum();
        assert!((end - (start + minted - sinks)).abs() <= 1e-9 * start.max(end), "{end} != {}", start + minted - sinks);
    }

    #[test]
    fn put_church_research_on_the_market_spread_over_techs_and_not_on_firms() {
        use std::collections::BTreeMap;

        use rand::rngs::StdRng;
        use rand::{RngCore, SeedableRng};

        use crate::game::good::TIME;
        use crate::game::pop_property::PopPRow;
        use crate::game::tech::Technology;
        use crate::playstate::CHURCH_RESEARCH_SALT;

        let mut state = closed_market();
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new())
            .with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0))
            .with_religion(faith(1.0))
            .with_institution(InstitutionData::church(1, "church", FAITH));
        let factuals = std::mem::replace(&mut state.factuals, Factuals::new());
        for id in [1, 2, 3] {
            let pop = state.actors.pop_mut(id);
            pop.set_religion(FAITH, &factuals);
            pop.property.insert(TIME, PopPRow::new(100.0));
        }
        state.factuals = factuals;
        // Techs 1, 2, and 3 are of different categories and can be learned.
        // Tech 4 needs 5, which is unknown, so it cannot be learned yet.
        let mut blocked = Technology::new(4, "later", 1000.0, &["stone"]);
        blocked.parents = vec![5];
        state
            .factuals
            .tech_tree
            .insert_techs(BTreeMap::from([
                (1, Technology::new(1, "a", 1000.0, &["metal"])),
                (2, Technology::new(2, "b", 1000.0, &["cloth"])),
                (3, Technology::new(3, "c", 1000.0, &["wood"])),
                (blocked.id, blocked),
                (5, Technology::new(5, "stone", 1000.0, &["stone"])),
            ]))
            .unwrap();
        state.factuals.link_techs().unwrap();
        // No firm aims at any research.
        state.market.firms.clear();
        state.market.day_seed = 3;
        state.turn = 7;
        let mut day = crate::game::ledger::LedgerDay::default();
        state.institutions_day(&mut day);
        let made = state.actors.institution(1).last_day.research;
        assert!(made > 0.0, "the church made research");

        // The same split as learn: a weight per target in id order.
        let mut rng = StdRng::seed_from_u64(3 ^ CHURCH_RESEARCH_SALT);
        let weights: Vec<f64> = (0..4).map(|_| rng.next_u64() as f64 / u64::MAX as f64).collect();
        let total: f64 = weights.iter().sum();
        let market = &state.market.tech;
        let mut reached = 0;
        for (k, tech) in [1, 2, 3, 5].into_iter().enumerate() {
            let want = made * weights[k] / total;
            assert!((market.experience_toward(tech) - want).abs() < 1e-9, "tech {tech}");
            if market.experience_toward(tech) > 0.0 {
                reached += 1;
            }
        }
        assert!(reached > 1, "spread over more than one tech");
        assert_eq!(market.experience_toward(4), 0.0);
        assert!(state.market.tech_unlocks.is_empty());
        for firm in state.actors.firms.values() {
            assert_eq!(firm.holding(107), 0.0);
            assert!(firm.tech.experience.is_empty());
        }
    }

    #[test]
    fn record_a_market_unlock_from_church_research() {
        use std::collections::BTreeMap;

        use crate::game::good::TIME;
        use crate::game::pop_property::PopPRow;
        use crate::game::tech::Technology;
        use crate::game::techtree::TechUnlock;

        let mut state = closed_market();
        let mut church = InstitutionData::church(1, "church", FAITH);
        church.research_per_time = 10.0;
        state.factuals = std::mem::replace(&mut state.factuals, Factuals::new())
            .with_religion(Religion::new(NO_RELIGION, "none").with_attraction(0.0))
            .with_religion(faith(1.0))
            .with_institution(church);
        let factuals = std::mem::replace(&mut state.factuals, Factuals::new());
        for id in [1, 2, 3] {
            let pop = state.actors.pop_mut(id);
            pop.set_religion(FAITH, &factuals);
            pop.property.insert(TIME, PopPRow::new(100.0));
        }
        state.factuals = factuals;
        state.factuals.tech_tree.insert_techs(BTreeMap::from([(1, Technology::new(1, "a", 0.001, &["metal"]))])).unwrap();
        state.factuals.link_techs().unwrap();
        state.turn = 4;
        let mut day = crate::game::ledger::LedgerDay::default();
        state.institutions_day(&mut day);
        assert!(state.market.tech.knows(1));
        assert_eq!(state.market.tech_unlocks, vec![TechUnlock { turn: 4, tech: 1, firm: None, by_spread: false }]);
    }
}

