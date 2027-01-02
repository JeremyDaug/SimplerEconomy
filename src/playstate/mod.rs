use std::collections::BTreeMap;
use crate::game::util::{HashMap, HashSet};

use rand::rngs::StdRng;
use rand::Rng;
use rand::SeedableRng;

use crate::game::actors::Actors;
use crate::game::factuals::Factuals;
use crate::game::ledger::{CoinFlows, CoinLedger, LedgerDay};
use crate::game::firm::Firm;
use crate::game::good::TIME;
use crate::game::market::{CraftDeath, CraftDrop, Market, OwnershipSubject};
use crate::game::pop::Pop;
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

/// Deterministic salt for seeding starting pop personalities across `[-1, 1]`.
pub const POP_PERSONALITY_SALT: u64 = 0x504F_5050_5EED;

/// Deterministic salt for seeding starting firm personalities across `[-1, 1]`.
pub const FIRM_PERSONALITY_SALT: u64 = 0x4649_524D_5EED;

/// # Play State
///
/// This is the highest level of our game, overseeing a the state of the current game.
///
/// It stores all active data for one game. V1 has exactly one market.
#[derive(Debug)]
pub struct PlayState {
    pub factuals: Factuals,
    /// The player's pop, if any. A fixed 1-household owner of [`Self::player_firm`].
    pub player_pop: Option<usize>,
    /// The firm the player controls, if any.
    pub player_firm: Option<usize>, // Highly static, Arc or & for sharing/multithreading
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
        self.advance_turn_with_player_seed(true);
    }

    /// # Advance Turn With Player Seed
    ///
    /// Runs one simulation day. When `seed_player_on_day_1` is false, day 1
    /// does not automatically call [`Self::seed_player`], allowing a client
    /// to warm up the market first and call [`Self::seed_player_starter`]
    /// once the market is established.
    pub fn advance_turn_with_player_seed(&mut self, seed_player_on_day_1: bool) {
        self.turn += 1;
        // A reader had its chance to take yesterday's actions; drop them.
        self.market.start_event_day();
        self.market.relations.sync_tuning(&self.factuals.config.relations);
        self.market.subfirm_stats = crate::game::subfirm::SubfirmDayStats::default();
        self.market.anchor_prices(&self.factuals);
        if self.turn == 1 {
            self.seed_starting_coin();
            self.seed_starting_land_use();
            self.seed_starting_shares();
            self.seed_government();
        }
        self.factuals.pick_bucket_goods(&self.market, self.turn);
        if self.turn == 1 {
            self.seed_external_market();
        }
        let mut day = self.open_ledger_day();
        if self.turn == 1 && seed_player_on_day_1 {
            let seeded = self.seed_player();
            if seeded > 0.0 {
                if let Some(coin) = self.market.principal() {
                    if let Some(flows) = day.coins.get_mut(&coin) {
                        flows.minted += seeded;
                    }
                }
            }
        }
        self.start_of_day();
        self.player_action_phase();
        self.apply_player_demographic_changes();
        self.drift_religions();
        let market_borrowed = self.market_day();
        // AI firms consider adding or dropping a savings bank after the day's banking.
        {
            crate::game::econ_module::run_finance_adoption(&self.market, &self.factuals, &mut self.actors, self.turn);
        }
        if let Some(coin) = self.market.principal() {
            let today_events = self.market.take_relation_events();
            let mut rel = std::mem::take(&mut self.market.relations);
            crate::game::relations::apply_daily_trade_and_dividend_events(
                &mut rel,
                &self.factuals.config.relations,
                &today_events,
                coin,
                &self.market,
                &self.actors.pops,
                &self.actors.firms,
            );
            self.market.relations = rel;
        }
        if let Some(coin) = self.market.principal() {
            if market_borrowed.minted > 0.0 {
                day.coins.entry(coin).or_default().minted += market_borrowed.minted;
            }
            if market_borrowed.from_foreign > 0.0 {
                day.coins.entry(coin).or_default().border_in += market_borrowed.from_foreign;
            }
            let fid_flows = self.market.take_fiduciary_flows();
            fid_flows.apply_to(day.coins.entry(coin).or_default());
        }
        // Coin that crossed the border in the market day.
        if let Some(ext) = self.market.external.as_ref() {
            for (&coin, &amount) in &ext.today.border_in {
                day.coins.entry(coin).or_default().border_in += amount;
            }
            for (&coin, &amount) in &ext.today.border_out {
                day.coins.entry(coin).or_default().border_out += amount;
            }
        }
        self.government_day(&mut day);
        self.release_holds();
        self.production();
        self.government_post_production(&mut day);
        self.institutions_day(&mut day);
        self.convert_research();
        self.learn_by_experience();
        self.spread_tech();
        self.apply_tech_desires();
        self.consumption();
        self.sentiments();
        self.migrate();
        self.growth(&mut day);
        self.decay(&mut day);
        self.rescale();
        self.record_keeping();
        self.planning(&mut day);
        self.found_firm();
        // Refresh ownership graph after founding, then drift firm personalities
        // 1 step per day using a start-of-drift snapshot (pop -> parent, parent -> child).
        self.market.ownership_graph = crate::game::ownership_graph::OwnershipGraph::build_from_maps(
            &self.market,
            &self.actors.pops,
            &self.actors.firms,
        );
        crate::game::ownership_graph::drift_firms_one_step(
            &self.market.ownership_graph,
            &self.actors.pops,
            &mut self.actors.firms,
            self.factuals.config.firm.personality_inherit_rate,
        );
        self.add_firm_lines();
        // Subfirm creation (spin-offs, direct founding) and rescue capital injections.
        let spinoffs = crate::game::subfirm::run_spinoffs(
            self.turn,
            &mut self.factuals,
            &mut self.market,
            &mut self.actors.firms,
        );
        self.market.subfirm_stats.spinoffs += spinoffs.len();
        let direct_foundings = crate::game::subfirm::run_direct_subfirm_founding(
            self.turn,
            &mut self.factuals,
            &mut self.market,
            &mut self.actors.firms,
        );
        self.market.subfirm_stats.direct_foundings += direct_foundings.len();
        let rescue_outcomes = crate::game::subfirm::run_rescue_buyouts(
            &mut self.factuals,
            &self.market,
            &mut self.actors.firms,
        );
        for o in &rescue_outcomes {
            self.market.subfirm_stats.rescue_coin += o.coin_injected;
            let a = crate::game::actor::Actor::Firm(o.investor_id);
            let b = crate::game::actor::Actor::Firm(o.target_id);
            match o.disposition {
                crate::game::subfirm::RescueDisposition::Rescued => {
                    self.market.subfirm_stats.rescue_rescued += 1;
                    self.market.relations.add_mutual_relation(a, b, 0.12);
                }
                crate::game::subfirm::RescueDisposition::Merged => {
                    self.market.subfirm_stats.rescue_merged += 1;
                    self.market.relations.add_mutual_relation(a, b, 0.08);
                }
                crate::game::subfirm::RescueDisposition::Liquidated => {
                    self.market.subfirm_stats.rescue_liquidated += 1;
                    self.market.relations.add_mutual_relation(a, b, -0.15);
                    self.market.relations.add_local_reputation(a, -0.05);
                }
            }
        }
        if rescue_outcomes.iter().any(|o| !matches!(o.disposition, crate::game::subfirm::RescueDisposition::Rescued)) {
            self.liquidate_dead_firms(&mut day);
        }
        self.market.ownership_graph = crate::game::ownership_graph::OwnershipGraph::build_from_maps(
            &self.market,
            &self.actors.pops,
            &self.actors.firms,
        );
        self.market.relations.daily_step(&self.factuals.config.relations);
        crate::game::relations::run_firm_diplomacy(&self.factuals, &mut self.market, &self.actors.firms);
        crate::game::mutual::classify_mutual_structures(&self.factuals, &self.market, &self.actors.pops, &mut self.actors.firms);
        crate::game::mutual::recheck_mutual_structures(&mut self.factuals, &self.market, &mut self.actors.pops, &mut self.actors.firms);
        crate::game::listing::run_listing_day(self);
        crate::game::partnership::refresh_partnerships(&self.factuals, &mut self.market, &mut self.actors.firms);
        let cofounded = crate::game::mutual::run_association_cofounding(
            self.turn,
            &mut self.factuals,
            &mut self.market,
            &mut self.actors.pops,
            &mut self.actors.firms,
        );
        self.market.mutual_stats.associations_cofounded += cofounded.len();
        let merged_partners = crate::game::partnership::run_partnership_mergers(
            &self.factuals,
            &self.market,
            &mut self.actors.pops,
            &mut self.actors.firms,
        );
        if !merged_partners.is_empty() {
            self.market.mutual_stats.partnership_mergers += merged_partners.len();
            self.liquidate_dead_firms(&mut day);
            self.market.ownership_graph = crate::game::ownership_graph::OwnershipGraph::build_from_maps(
                &self.market,
                &self.actors.pops,
                &self.actors.firms,
            );
            crate::game::partnership::refresh_partnerships(&self.factuals, &mut self.market, &mut self.actors.firms);
        }
        crate::game::coordination::refresh_structure_counts(
            &mut self.market.mutual_stats,
            self.market.active_partnerships.len(),
            &self.actors.firms,
        );
        self.merge_idle_owners();
        // Catch firms removed or merged later in the day (e.g. partnership mergers) so no
        // dead-firm relation or reputation entries survive the turn.
        self.market.relations.prune_stale_firms(&self.actors.firms);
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
        if let Some(coin) = self.market.principal() {
            let money_supply = day.coins.get(&coin).map(|f| f.closing).unwrap_or(0.0);
            let trade_val: f64 = self.market.goods.iter().map(|(&id, g)| g.volume * self.market.price(id)).filter(|v| v.is_finite() && *v > 0.0).sum();
            self.market.update_countercyclical_buffer(money_supply, trade_val, self.factuals.get_finance_config());
        }
        self.ledger.days.push(day);
    }

    /// # Seed External Market
    ///
    /// Opens the outside market from the loaded data, when there is any.
    ///
    /// A market that already has an external market keeps it, so a caller
    /// can set one up by hand. Otherwise one is built from
    /// [`Factuals::external_market`]: each good at its base price. With no
    /// data there is no trade across the border.
    fn seed_external_market(&mut self) {
        if self.market.external.is_some() {
            return;
        }
        if let Some(data) = self.factuals.external_market.as_ref() {
            self.market.external = Some(crate::game::trade::ExternalMarket::from_data(data));
        }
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
    /// # Seed Starting Personalities
    ///
    /// Gives starting pops and firms whose personality is still at the neutral
    /// default a deterministic spread across `[-1, 1]` via `Personality::drawn`,
    /// so scenarios span passive holding companies through tightly integrated
    /// conglomerates from day 1. Leaves any explicitly configured personality
    /// untouched.
    pub fn seed_starting_personalities(&mut self) {
        let neutral = crate::game::personality::Personality::default();
        let mut pop_ids: Vec<usize> = self.actors.pops.keys().copied().collect();
        pop_ids.sort_unstable();
        for id in pop_ids {
            if let Some(pop) = self.actors.pops.get_mut(&id) {
                if pop.personality == neutral {
                    pop.personality = crate::game::personality::Personality::drawn(
                        POP_PERSONALITY_SALT ^ (id as u64),
                    );
                }
            }
        }
        let mut firm_ids: Vec<usize> = self.actors.firms.keys().copied().collect();
        firm_ids.sort_unstable();
        for id in firm_ids {
            if let Some(firm) = self.actors.firms.get_mut(&id) {
                if firm.personality == neutral {
                    firm.personality = crate::game::personality::Personality::drawn(
                        FIRM_PERSONALITY_SALT ^ (id as u64),
                    );
                }
            }
        }
        let mut nation_ids: Vec<usize> = self.actors.nations.keys().copied().collect();
        nation_ids.sort_unstable();
        for id in nation_ids {
            if let Some(nation) = self.actors.nations.get_mut(&id) {
                if nation.personality == neutral {
                    if let Some(ruler_id) = nation.ruler {
                        if let Some(ruler) = self.actors.pops.get(&ruler_id) {
                            nation.personality = ruler.personality;
                        }
                    }
                }
            }
        }
    }


    /// # Seed Player
    ///
    /// Creates the player's pop and firm if they do not exist.
    ///
    /// The pop is a fixed 1-household owner. The firm is empty and owned
    /// by that pop. Both have [`controlled`] set so planning is skipped.
    ///
    /// [`controlled`]: crate::game::pop::Pop::controlled
    pub fn seed_player(&mut self) -> f64 {
        if self.player_pop.is_some() {
            return 0.0;
        }
        let pop_id = self.actors.pops.keys().max().copied().unwrap_or(0) + 1;
        let mut pop = crate::game::pop::Pop::new(pop_id);
        pop.controlled = true;
        pop.demographics.household.count = 1.0;
        // Starting coin for the player.
        if let Some(coin) = self.market.principal() {
            pop.property.insert(coin, crate::game::pop_property::PopPRow::default());
            if let Some(row) = pop.property.get_mut(&coin) {
                row.quantity = 10.0;
            }
        }
        self.actors.pops.insert(pop_id, pop);
        self.market.pops.insert(pop_id);
        self.player_pop = Some(pop_id);

        let firm_id = self.actors.firms.keys().max().copied().unwrap_or(0) + 1;
        let mut firm = crate::game::firm::Firm::new(firm_id, "Player firm".to_string());
        firm.controlled = true;
        if let Some(coin) = self.market.principal() {
            firm.property.insert(coin, crate::game::firm::FirmPRow::new().with_quantity(10.0));
        }
        self.actors.firms.insert(firm_id, firm);
        self.market.firms.insert(firm_id);
        self.market.issue_ownership(
            crate::game::market::OwnershipSubject::Firm(firm_id),
            pop_id,
            1.0,
        );
        if let (Some(firm), Some(owner)) = (self.actors.firms.get_mut(&firm_id), self.actors.pops.get_mut(&pop_id)) {
            crate::game::share::mint_for_firm(&mut self.factuals, firm, owner);
        }
        self.player_firm = Some(firm_id);
        20.0
    }

    /// # Player Commercial Process
    ///
    /// Whether process is an ordinary commercial production line the player
    /// firm may run. This is the same filter as the production editor picker:
    /// subsistence, labor, institution, internal, and research lines are out,
    /// as are untradeable or auctioned outputs, labor outputs, minting and
    /// administration, land or shoreline rent, and restricted service outputs.
    /// Restricted immobile housing stays commercial.
    pub fn is_player_commercial_process(&self, process: &crate::game::process::Process) -> bool {
        use crate::game::good::GoodTag;
        use crate::game::process::ProcessTag;
        if process.outputs.is_empty() {
            return false;
        }
        if process.process_tags.iter().any(|t| {
            matches!(
                t,
                ProcessTag::Subsistence | ProcessTag::Labor | ProcessTag::Institution | ProcessTag::Internal
            )
        }) {
            return false;
        }
        let out_good = process.outputs[0].good;
        if self.factuals.is_untradeable(out_good) || self.factuals.is_auctioned(out_good) {
            return false;
        }
        let non_commercial = self.factuals.get_good(out_good).is_some_and(|g| {
            g.name.contains("labor")
                || g.name.contains("work")
                || g.name == "craftsmanship"
                || g.name == "research"
        });
        if non_commercial {
            return false;
        }
        if process.categories.iter().any(|c| c == "minting" || c == "admin") {
            return false;
        }
        let service_or_rent = process.outputs.iter().any(|o| {
            self.factuals.get_good(o.good).is_some_and(|g| {
                let restricted = g.tags.contains(&GoodTag::Restricted);
                let immobile = g.tags.contains(&GoodTag::Immobile);
                g.tags.contains(&GoodTag::LandUse) || (restricted && !immobile)
            })
        });
        !service_or_rent
    }

    /// # Pick Starter Process
    ///
    /// Chooses an available, viable production process on the current market
    /// for a newly seeded player firm. Only player-commercial processes are
    /// eligible. Prefers lines whose output has real demand and whose required
    /// inputs, including capital, are offered on the market.
    /// Returns Some((process_id, daily_running_cost)), or None if no
    /// unlocked process exists.
    pub fn pick_starter_process(&self) -> Option<(usize, f64)> {
        use crate::game::process::InputType;
        let holders = [&self.market.tech];
        let mut best: Option<(i32, f64, usize, f64)> = None;
        let mut ids: Vec<usize> = self.factuals.processes.keys().copied().collect();
        ids.sort_unstable();
        for pid in ids {
            if pid == 0 {
                continue;
            }
            let Some(process) = self.factuals.get_process(pid) else { continue };
            if !self.factuals.tech_tree.is_process_open(process, &holders) {
                continue;
            }
            if !self.is_player_commercial_process(process) {
                continue;
            }
            let out_good = process.outputs[0].good;
            let out_row = self.market.goods.get(&out_good);
            let demand = out_row.map_or(0.0, |mg| mg.sought.max(mg.volume));
            let salability = out_row.map_or(0.0, |mg| mg.salability);
            let active_sales = salability > 0.3 && demand > 0.0;
            let mut inputs_offered = true;
            let mut needs_auctioned = false;
            for input in &process.inputs {
                if input.is_optional() || input.good == TIME {
                    continue;
                }
                if self.factuals.is_auctioned(input.good) {
                    needs_auctioned = true;
                }
                let members: Vec<usize> = if input.is_bucket() {
                    input.bucket.clone()
                } else {
                    vec![input.good]
                };
                let offered = members.iter().any(|&g| {
                    self.market.goods.get(&g).is_some_and(|row| row.offered > 0.0 || row.volume > 0.0)
                });
                if !offered {
                    inputs_offered = false;
                }
            }
            let needs_capital = process.inputs.iter().any(|i| {
                !i.is_optional() && matches!(i.input_type, InputType::Capital | InputType::Factor)
            });
            let input_cost: f64 = process
                .inputs
                .iter()
                .filter(|i| i.good != TIME && !i.is_optional())
                .map(|i| {
                    let price = if i.is_bucket() {
                        i.bucket.iter().map(|&g| self.market.price(g)).filter(|p| p.is_finite() && *p > 0.0).fold(f64::INFINITY, f64::min)
                    } else {
                        self.market.price(i.good)
                    };
                    let price = if price.is_finite() { price.max(0.0) } else { 0.0 };
                    i.amount * price
                })
                .sum();
            let output_val: f64 = process
                .outputs
                .iter()
                .map(|o| o.amount * self.market.price(o.good).max(0.0))
                .sum();
            let margin = output_val - input_cost;
            let roi = if input_cost > 1e-6 { margin / input_cost } else { margin };
            let tier = if !needs_auctioned && inputs_offered && active_sales && margin > 0.0 && !needs_capital {
                6
            } else if !needs_auctioned && inputs_offered && active_sales && margin > 0.0 {
                5
            } else if !needs_auctioned && inputs_offered && margin > 0.0 {
                4
            } else if inputs_offered && margin > 0.0 {
                3
            } else if margin > 0.0 {
                2
            } else {
                1
            };
            let modest = (output_val / (output_val + input_cost).max(1e-6)).clamp(0.05, 1.0);
            let demand_score = if demand > 0.0 { 1.0 } else { 0.0 };
            let score = roi.clamp(-5.0, 5.0) * modest + demand_score + salability;
            let better = match best {
                None => true,
                Some((bt, bs, _, _)) => tier > bt || (tier == bt && score > bs),
            };
            if better {
                best = Some((tier, score, pid, input_cost));
            }
        }
        best.map(|(_, _, pid, cost)| (pid, cost))
    }

    /// Daily runs for a starter line. One run is kept unless that run's output
    /// is larger than the market currently takes of that good, in which case
    /// the target is the share of a run that matches that demand.
    pub fn starter_target(&self, process_id: usize) -> f64 {
        let Some(process) = self.factuals.get_process(process_id) else { return 1.0 };
        let Some(output) = process.outputs.first() else { return 1.0 };
        if output.amount <= 0.0 {
            return 1.0;
        }
        let demand = self.market.goods.get(&output.good).map_or(0.0, |row| row.volume.max(row.sought));
        if demand > 0.0 && output.amount > demand {
            (demand / output.amount).clamp(0.1, 1.0)
        } else {
            1.0
        }
    }

    /// # Seed Player Starter
    ///
    /// Creates the player's 1-household owner pop (with desires copied from an
    /// existing pop or species, and no subsistence work) and player firm with
    /// one working production line and starting coin sized to `buffer_days`
    /// of daily running costs and owner basic needs. Books the minted coin
    /// in the latest ledger day so the coin ledger stays balanced.
    ///
    /// Does nothing and returns 0 when a player already exists.
    pub fn seed_player_starter(&mut self, buffer_days: f64) -> f64 {
        if self.player_pop.is_some() {
            return 0.0;
        }
        let days = buffer_days.clamp(5.0, 60.0);
        let pop_id = self.actors.pops.keys().max().copied().unwrap_or(0) + 1;
        let mut pop = crate::game::pop::Pop::new(pop_id);
        pop.controlled = true;
        pop.subsistence_rate = 0.0;
        pop.demographics.household.count = 1.0;

        // Copy species, culture, and desires from an existing live pop so the
        // owner pop has real basic/common/luxury needs to shop for.
        if let Some(template) = self
            .actors
            .pops
            .values()
            .filter(|p| !p.desires.iter().all(|t| t.is_empty()))
            .min_by_key(|p| p.id)
        {
            pop.demographics.species = template.demographics.species;
            pop.demographics.culture = template.demographics.culture;
            let hh = template.demographics.household.count.max(1.0);
            pop.desires = template
                .desires
                .iter()
                .map(|tier| {
                    tier.iter()
                        .map(|d| {
                            let mut c = d.clone();
                            c.amount /= hh;
                            c
                        })
                        .collect()
                })
                .collect();
        }

        let owner_basic = pop.day_savings(&self.market).max(0.0);
        let starter = self.pick_starter_process();
        let line_cost = starter.map(|(_, c)| c).unwrap_or(owner_basic).max(0.0);

        let pop_coin = crate::game::share::round_coin(owner_basic * 5.0);
        let firm_coin = crate::game::share::round_coin((line_cost + owner_basic) * days);
        let total_minted = pop_coin + firm_coin;

        if let Some(coin) = self.market.principal() {
            let row = pop.property.entry(coin).or_default();
            row.quantity = pop_coin;
        }
        self.actors.pops.insert(pop_id, pop);
        self.market.pops.insert(pop_id);
        self.player_pop = Some(pop_id);

        // Never reuse a dead firm's ID whose share good still exists on pops/firms.
        let max_share_fid = self
            .factuals
            .goods
            .keys()
            .filter_map(|&g| g.checked_sub(crate::game::good::SHARE_BASE))
            .max()
            .unwrap_or(0);
        let firm_id = self
            .actors
            .firms
            .keys()
            .copied()
            .chain(self.market.firms.iter().copied())
            .chain(std::iter::once(max_share_fid))
            .max()
            .unwrap_or(0)
            + 1;
        let mut firm = crate::game::firm::Firm::new(firm_id, "Player Firm".to_string());
        firm.controlled = true;
        firm.owner_pay_multiple = Some(1.0);
        firm.profit_payout_share = Some(0.0);
        firm.excess_payout_share = Some(0.0);
        firm.reserve_days = Some(self.factuals.config.firm.dividend_buffer_days);
        if let Some(coin) = self.market.principal() {
            firm.property.insert(coin, crate::game::firm::FirmPRow::new().with_quantity(firm_coin));
        }
        if let Some((pid, _)) = starter {
            firm.add_production_line(crate::game::econ_module::ProductionLine {
                process: pid,
                target: Some(self.starter_target(pid)),
                inputs: Vec::new(),
                attempted: 0.0,
                completed: 0.0,
            });
        }
        self.actors.firms.insert(firm_id, firm);
        self.market.firms.insert(firm_id);
        self.market.issue_ownership(
            crate::game::market::OwnershipSubject::Firm(firm_id),
            pop_id,
            1.0,
        );
        if let (Some(firm), Some(owner)) = (self.actors.firms.get_mut(&firm_id), self.actors.pops.get_mut(&pop_id)) {
            crate::game::share::mint_for_firm(&mut self.factuals, firm, owner);
        }
        self.player_firm = Some(firm_id);

        // Book the starting coin in the ledger so sources match closing holdings.
        if let Some(coin) = self.market.principal() {
            if let Some(last_day) = self.ledger.days.last_mut() {
                let flows = last_day.coins.entry(coin).or_default();
                flows.minted += total_minted;
                flows.closing += total_minted;
            }
        }
        total_minted
    }

    /// # Transfer Owner To Firm
    ///
    /// Moves up to `amount` of principal coin from the player owner pop to
    /// `firm_id`. Conserves total coin. Returns the coin moved.
    pub fn transfer_owner_to_firm(&mut self, firm_id: usize, amount: f64) -> f64 {
        if !(amount.is_finite() && amount > 0.0) {
            return 0.0;
        }
        let Some(pop_id) = self.player_pop else { return 0.0 };
        let Some(coin) = self.market.principal() else { return 0.0 };
        if !self.actors.firms.contains_key(&firm_id) {
            return 0.0;
        }
        let taken = match self.actors.pops.get_mut(&pop_id) {
            Some(pop) => pop.pay_up_to(coin, crate::game::share::round_coin(amount)),
            None => 0.0,
        };
        if taken > 0.0 {
            if let Some(firm) = self.actors.firms.get_mut(&firm_id) {
                firm.receive_good(coin, taken);
            }
        }
        taken
    }

    /// # Issue Firm Shares
    ///
    /// Issues up to `count` whole shares from `firm_id`'s treasury (or mints
    /// up to the share cap) to the player owner pop in exchange for share value
    /// from the owner's purse, or transfers from treasury when `paid` is false.
    /// Returns the number of shares issued.
    pub fn issue_firm_shares(&mut self, firm_id: usize, count: f64) -> f64 {
        let want = count.floor().max(0.0);
        if want < 1.0 {
            return 0.0;
        }
        let Some(pop_id) = self.player_pop else { return 0.0 };
        let share_good = crate::game::share::share_id(firm_id);
        let Some(firm) = self.actors.firms.get(&firm_id) else { return 0.0 };
        // Before listing, the owner and the firm may move shares between
        // each other at no cost. After listing that free transfer stops.
        if firm.is_listed() {
            return 0.0;
        }
        let cap = firm.share_cap.floor();
        let room = (cap - firm.outstanding_shares()).max(0.0).floor();
        let issued = want.min(room);
        if issued < 1.0 {
            return 0.0;
        }
        if let Some(firm) = self.actors.firms.get_mut(&firm_id) {
            let treasury = firm.property.get(&share_good).map(|r| r.quantity).unwrap_or(0.0);
            let from_treasury = issued.min(treasury).floor();
            if from_treasury > 0.0 {
                if let Some(row) = firm.property.get_mut(&share_good) {
                    row.quantity = (row.quantity - from_treasury).max(0.0);
                }
            }
            firm.shares_outstanding += issued;
        }
        if let Some(owner) = self.actors.pops.get_mut(&pop_id) {
            let row = owner.property.entry(share_good).or_default();
            row.quantity += issued;
            row.fresh += issued;
        }
        issued
    }

    /// # Buyback Firm Shares
    ///
    /// Buys back up to `count` whole shares of `firm_id` from the player
    /// owner pop into the firm's treasury at the firm's blended share value,
    /// always keeping at least 1 share outstanding. Conserves total coin.
    /// Returns `(shares_bought, coin_paid)`.
    pub fn buyback_firm_shares(&mut self, firm_id: usize, count: f64) -> (f64, f64) {
        let want = count.floor().max(0.0);
        if want < 1.0 {
            return (0.0, 0.0);
        }
        let Some(pop_id) = self.player_pop else { return (0.0, 0.0) };
        let Some(coin) = self.market.principal() else { return (0.0, 0.0) };
        let share_good = crate::game::share::share_id(firm_id);
        let Some(firm) = self.actors.firms.get(&firm_id) else { return (0.0, 0.0) };
        let Some(owner) = self.actors.pops.get(&pop_id) else { return (0.0, 0.0) };
        let owner_held = owner.holding(share_good).floor();
        // Keep at least 1 share outstanding so the firm never becomes ownerless.
        let max_by_out = (firm.shares_outstanding - 1.0).max(0.0).floor();
        let max_shares = want.min(owner_held).min(max_by_out);
        if max_shares < 1.0 {
            return (0.0, 0.0);
        }
        let sv = crate::game::share::value_share(firm, &self.market, share_good);
        let price = crate::game::share::blended(&sv).max(0.01);
        let firm_cash = firm.holding(coin);
        let affordable = (firm_cash / price).floor();
        let bought = max_shares.min(affordable);
        if bought < 1.0 {
            return (0.0, 0.0);
        }
        let cost = crate::game::share::round_coin(bought * price);
        let paid = match self.actors.firms.get_mut(&firm_id) {
            Some(firm) => firm.release_good(coin, cost),
            None => 0.0,
        };
        if let Some(owner) = self.actors.pops.get_mut(&pop_id) {
            owner.property.entry(coin).or_default().quantity += paid;
            if let Some(row) = owner.property.get_mut(&share_good) {
                row.quantity = (row.quantity - bought).max(0.0);
            }
        }
        if let Some(firm) = self.actors.firms.get_mut(&firm_id) {
            firm.property.entry(share_good).or_insert_with(crate::game::firm::FirmPRow::new).quantity += bought;
            firm.shares_outstanding = (firm.shares_outstanding - bought).max(1.0);
        }
        (bought, paid)
    }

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
            let is_restricted = self.actors.firms.get(&firm_id).is_some_and(|f| f.is_membership_restricted());
            if is_restricted {
                if let Some(firm) = self.actors.firms.get_mut(&firm_id) {
                    firm.property.entry(share).or_default().quantity += held;
                    firm.shares_outstanding = (firm.shares_outstanding - held).max(0.0);
                    if firm.shares_outstanding <= 1e-9 {
                        firm.dead = true;
                    }
                }
                continue;
            }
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
    #[cfg(any(debug_assertions, test))]
    fn check_holders(&self) {
        if self.market.pops.is_empty() {
            return;
        }
        for &id in &self.market.firms {
            let Some(firm) = self.actors.firms.get(&id).filter(|firm| !firm.is_dead()) else {
                continue;
            };
            let holders = crate::game::share::holders(id, &self.actors.pops, &self.actors.firms, &self.market);
            let nation_holds = self
                .actors
                .nations
                .values()
                .any(|nation| nation.holding(crate::game::share::share_id(id)) > 1e-9);
            assert!(
                !holders.is_empty() || nation_holds,
                "turn {}: live firm {} has no holder",
                self.turn,
                firm.id
            );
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
        let mut nation_ids: Vec<usize> = self.actors.nations.keys().copied().collect();
        nation_ids.sort_unstable();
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
            let nations = nation_ids
                .iter()
                .map(|id| self.actors.nations[id].holding(coin));
            held.insert(coin, pops.chain(firms).chain(institutions).chain(nations).sum());
        }
        held
    }

    /// # Open Ledger Day
    ///
    /// Starts today's ledger, with each currency's opening holdings from
    /// [`Self::coin_holdings`]. Returns that day.
    pub(crate) fn open_ledger_day(&self) -> LedgerDay {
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
    pub(crate) fn close_ledger_day(&self, day: &mut LedgerDay) {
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
        for nation in self.actors.nations.values_mut() {
            nation.last_day = crate::game::nation::NationDay::default();
            nation.reset_daily_module_stats();
        }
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
            // Apply charity pull (+100%) and government pull (+200%) as
            // additive percentage bonuses: +100% alone is 2x, +200% alone is
            // 3x, and both on the same religion stack to +300% (4x). Both
            // marks clear so they last one draw.
            let charity = pop.charity_pull.take();
            let government = pop.government_pull.take();
            for (rid, weight) in &mut draw {
                let mut mult = 1.0_f64;
                if charity == Some(*rid) {
                    mult += 1.0;
                }
                if government == Some(*rid) {
                    mult += 2.0;
                }
                *weight *= mult;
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
                let generosity = done.poor_gifts + done.festival;
                if generosity > 0.0 {
                    let pop_scale: f64 = self.actors.pops.values().map(|p| p.holding(coin).max(0.0)).sum::<f64>().max(generosity);
                    let rel = crate::game::relations::relative_size(generosity, pop_scale);
                    self.market.relations.add_local_reputation(crate::game::actor::Actor::Institution(id), (0.04 * rel).max(0.005));
                }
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
    fn market_day(&mut self) -> crate::game::nation::BorrowOutcome {
        // Apply player price modes before the market opens.
        for firm in self.actors.firms.values_mut() {
            if firm.controlled && !firm.price_modes.is_empty() {
                firm.apply_price_modes(&self.market, &self.factuals);
            }
        }
        let mut pops = take_listed(&mut self.actors.pops, &self.market.pops);
        let mut firms = take_listed(&mut self.actors.firms, &self.market.firms);
        self.market.player_banking.pop = self.player_pop;
        self.market.player_banking.firm = self.player_firm;
        self.market.day_seed = self.turn ^ (self.market.id as u64);
        *self.market.day_rng.lock().unwrap() = StdRng::seed_from_u64(self.market.day_seed);
        let mut rng = StdRng::seed_from_u64(self.market.day_seed);
        // Banned goods from the nation's Ban modules (V1 has one nation).
        let mut banned = crate::game::util::HashSet::default();
        if let Some(nation) = self.actors.nations.values().next() {
            for (id, good) in &self.factuals.goods {
                if nation.is_banned(*id, &good.categories) {
                    banned.insert(*id);
                }
            }
        }
        let mut nation = self.actors.nations.values_mut().next();
        // The foreign trader joins the day's firms, last by id, and is swept
        // out over the border after, see [`crate::game::trade`].
        let trading = self.market.external.is_some();
        if let Some(ext) = self.market.external.as_mut() {
            ext.today = crate::game::trade::TradeDayStats::default();
        }
        if trading {
            firms.push(crate::game::trade::foreign_trader());
        }
        let minted = self
            .market
            .market_day(&self.factuals, &mut pops, &mut firms, &mut rng, &banned, nation.as_deref_mut());
        for pop in pops {
            self.actors.pops.insert(pop.id, pop);
        }
        let mut external = self.market.external.take();
        for mut firm in firms {
            if firm.id == crate::game::trade::FOREIGN_TRADER_ID {
                if let Some(ext) = external.as_mut() {
                    ext.sweep_foreign_trader(&self.market, &mut firm);
                }
                continue;
            }
            self.actors.firms.insert(firm.id, firm);
        }
        self.market.external = external;
        minted
    }

    /// # Government Day
    ///
    /// Fills each nation's tax bag from the day's sales and collects.
    ///
    /// Seeds a default nation and ruler pop on the first call if none exist.
    /// Collection is partial; unpaid tax is the dodge hook. The ruler
    /// receives `ruler_share` of what was collected.
    /// Deterministic household-weighted average of one day's basic needs
    /// across pops (sorted by ascending id), falling back to the lowest-id
    /// pop's `day_savings`, or `1.0` when no pops exist.
    fn days_needs(&self) -> f64 {
        let mut ids: Vec<usize> = self.actors.pops.keys().copied().collect();
        ids.sort_unstable();
        let mut weighted = 0.0;
        let mut total_households = 0.0;
        for &id in &ids {
            let pop = &self.actors.pops[&id];
            let h = pop.demographics.household.count.max(0.0);
            if h > 0.0 {
                weighted += pop.day_savings(&self.market) * h;
                total_households += h;
            }
        }
        if total_households > 0.0 {
            weighted / total_households
        } else if let Some(&first) = ids.first() {
            self.actors.pops[&first].day_savings(&self.market)
        } else {
            1.0
        }
    }

    /// One day of a tier's needs **per household** across all pops: the
    /// summed whole-pop [`crate::game::pop::Pop::tier_cost`] over the summed
    /// household count, in ascending pop id order so the sum is deterministic.
    /// Falls back to `1.0` (tier 0) or `0.0` (other tiers) with no households.
    ///
    /// [`Self::days_needs`] keeps its whole-pop meaning for tax rates and
    /// public pricing; per-household money, like a soldier's wage, uses this.
    fn household_tier_needs(&self, tier: usize) -> f64 {
        let mut ids: Vec<usize> = self.actors.pops.keys().copied().collect();
        ids.sort_unstable();
        let mut cost = 0.0;
        let mut households = 0.0;
        for &id in &ids {
            let pop = &self.actors.pops[&id];
            let h = pop.demographics.household.count.max(0.0);
            if h > 0.0 {
                cost += pop.tier_cost(&self.market, tier);
                households += h;
            }
        }
        if households > 0.0 {
            cost / households
        } else if tier == 0 {
            1.0
        } else {
            0.0
        }
    }

    /// One day of basic needs per household. See [`Self::household_tier_needs`].
    fn household_days_needs(&self) -> f64 {
        self.household_tier_needs(0)
    }

    fn government_day(&mut self, day: &mut LedgerDay) {
        if self.actors.nations.is_empty() {
            self.seed_government();
            self.seed_player();
        }
        let Some(coin) = self.market.principal() else { return; };
        let days_needs = self.days_needs();
        let mut ids: Vec<usize> = self.actors.nations.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let mut nation = self.actors.nations.remove(&id).expect("nation");
            // Feature gate: foreign borrow is open when the market (or an
            // owned firm) knows a tech that lists gov:foreign_borrow.
            let holders = self.market.feature_holders(
                crate::game::actor::Actor::Nation(id),
                &self.actors.firms,
            );
            nation.foreign_borrow_open = self.factuals.tech_tree.is_feature_open(
                "gov:foreign_borrow",
                &holders,
            );
            // Drift nation personality toward its leaders (currently ruler pop).
            if let Some(ruler_id) = nation.ruler {
                if let Some(ruler) = self.actors.pops.get(&ruler_id) {
                    nation.drift_personality(&[(ruler.personality, 1.0)]);
                }
            }
            // Create any missing owned firms (PublicProvision + internal bureaucracy firm).
            let mut next_id = self.actors.firms.keys().max().copied().unwrap_or(0) + 1;
            nation.ensure_owned_firms(&mut self.factuals, &mut self.market, &mut self.actors.firms, &mut next_id);
            let households: f64 = self.actors.pops.values().map(|p| p.demographics.household.count).sum();
            nation.sync_bureaucracy_firm_target(&mut self.actors.firms, &self.factuals, households);
            // Allocate held bureaucracy and enforcement across modules by priority before taxing.
            nation.allocate_admin_capacity(households, &self.market);
            nation.record_provision_sales(&self.market.sold);
            nation.fill_tax_bags(&self.market.sold, days_needs, &mut self.actors, &self.factuals);
            nation.fill_actor_taxes(&mut self.actors, &self.market, &self.factuals, days_needs);
            // Tariffs were paid into the treasury at the border in the market day.
            let collected = nation.collect_taxes(coin, &mut self.actors) + nation.last_day.tariff_collected;
            let nation_actor = crate::game::actor::Actor::Nation(id);
            for (&fid, firm) in &self.actors.firms {
                if !firm.is_dead() && firm.pending_tax > 1e-6 {
                    let scale = (firm.holding(coin).max(0.0) + firm.pending_tax).max(1e-6);
                    let rel = crate::game::relations::relative_size(firm.pending_tax, scale);
                    self.market.relations.add_relation(nation_actor, crate::game::actor::Actor::Firm(fid), -0.05 * rel);
                    self.market.relations.add_local_reputation(crate::game::actor::Actor::Firm(fid), -0.02 * rel);
                }
            }
            nation.last_day.tax_collected = collected;
            nation.update_revenue_ema(collected);

            // Accrue interest, service debt from treasury above minimum operating reserve, and update debt brake.
            let interest = nation.daily_interest_due();
            nation.accrue_interest();
            nation.last_day.interest_paid = interest;
            // Per-household money: soldier households are paid per household, so
            // price their needs per household, not per pop (`days_needs`).
            let basic_needs = self.household_days_needs();
            let common_needs = self.household_tier_needs(1);
            let min_reserve = (nation.military.hired * basic_needs.max(crate::game::nation::Nation::MIN_SOLDIER_WAGE))
                .max(nation.revenue_ema);
            let serviced = nation.service_debt_with_firms(coin, min_reserve, &mut self.actors.firms);
            let foreign_rep = self.market.relations.effective_foreign_reputation(nation_actor);
            nation.update_foreign_rate_with_reputation(
                serviced.foreign_paid,
                foreign_rep,
                self.factuals.config.relations.foreign_debt_rep_scale,
            );
            if serviced.foreign_paid > 0.0 {
                day.coins.entry(coin).or_default().border_out += serviced.foreign_paid;
                let scale = (nation.foreign_debt + serviced.foreign_paid).max(1e-6);
                let rel = crate::game::relations::relative_size(serviced.foreign_paid, scale);
                self.market.relations.add_foreign_reputation(nation_actor, (0.03 * rel).max(0.003));
            }
            if serviced.printed_destroyed > 0.0 {
                day.coins.entry(coin).or_default().destroyed += serviced.printed_destroyed;
            }
            nation.update_debt_brake();

            // Rough GDP: sum of today's traded value across goods.
            let gdp: f64 = self.market.sold.values().map(|(_, v)| *v).sum();
            nation.check_crises(gdp, collected);
            nation.apply_crises();
            let target = nation.legitimacy_target(&self.actors);
            nation.drift_legitimacy(target);
            // Adjust soldier enforcement/military split before drift_authority clears enforcement_pressure.
            nation.adjust_enforcement_share(households);
            let auth_target = nation.authority_target(households);
            nation.drift_authority(auth_target);
            // Full Default countdown: if both crisis flags persist past the scaled
            // grace window, complete default (close expenses, cancel debt, regime collapse).
            let defaulted = nation.step_default_countdown_with_firms(self.turn, target, &mut self.actors.firms);
            if defaulted {
                self.market.relations.add_local_reputation(nation_actor, -0.40);
                self.market.relations.add_foreign_reputation(nation_actor, -0.50);
            }
            // Periodic autocratic law review (accelerated in crisis; waived authority
            // triggers for fiscal rescue in Full Default; skipped on exact collapse day).
            if !defaulted {
                nation.review_laws(self.turn, target, households, &self.market, &self.factuals);
            }
            // Tick active temporary decrees (SpecialTax collection, GoodwillDisbursement payout, buff timers).
            let (_, disbursed) = nation.tick_decrees(&mut self.actors.pops, coin);
            if disbursed > 0.0 {
                let scale = (days_needs * households.max(1.0)).max(disbursed);
                let rel = crate::game::relations::relative_size(disbursed, scale);
                self.market.relations.add_local_reputation(nation_actor, (0.12 * rel).max(0.02));
            }

            // Debt-bounded daily budget envelope: military standing army + market subsidies.
            // Collapsed to 0.0 during Full Default (and on the day of total default);
            // TODO(future): also collapse any transfers/stipends to joined `nation.institutions`.
            let (_total_budget, military_budget, subsidy_budget) = if defaulted {
                (0.0, 0.0, 0.0)
            } else {
                nation.budget_envelope(coin)
            };
            nation.size_subsidies(&self.market, subsidy_budget);
            // The wage covers basic needs at minimum, rising toward common needs
            // once the army is at its manpower cap and the budget has room.
            let gear = nation.soldier_gear_upkeep(&self.market, &self.factuals);
            let (soldier_wage, target_size) = crate::game::nation::Nation::plan_standing_army(
                basic_needs,
                common_needs,
                gear,
                military_budget,
                (households * 0.20).floor(),
            );
            nation.military.target_size = target_size;
            self.reconcile_standing_army(&mut nation);
            // Force and armor roll toward what today's men and held gear support.
            nation.update_military_ratings(&self.factuals);

            // Pay hired soldiers (bounded by debt_cap), agents, and politicos in deterministic pop id order.
            // Wages come from treasury coin on hand; no new debt is printed in a budgetary crisis.
            let (_, wage_borrowed) = nation.pay_soldiers_financed(&mut self.actors.pops, &mut self.actors.firms, coin, soldier_wage, !nation.in_budgetary_crisis());
            if wage_borrowed.minted > 0.0 {
                day.coins.entry(coin).or_default().minted += wage_borrowed.minted;
            }
            if wage_borrowed.from_foreign > 0.0 {
                day.coins.entry(coin).or_default().border_in += wage_borrowed.from_foreign;
            }
            let collected_share = collected * 0.02;
            let mut pop_ids: Vec<usize> = self.actors.pops.keys().copied().collect();
            pop_ids.sort_unstable();
            for pop_id in pop_ids {
                let Some(pop) = self.actors.pops.get_mut(&pop_id) else { continue; };
                match pop.role {
                    crate::game::pop::PopRole::GovernmentAgent => {
                        // Clerk wage. Restricted to clerical/bureaucracy in planning.
                        let paid = nation.pay_out(coin, 1.0);
                        if paid > 0.0 {
                            pop.receive_payment(coin, paid);
                            nation.last_day.wages_paid += paid;
                        }
                    }
                    crate::game::pop::PopRole::Politico => {
                        // Cut of tax revenue. Small legitimacy push.
                        if collected_share > 0.0 {
                            let paid = nation.pay_out(coin, collected_share);
                            if paid > 0.0 {
                                pop.receive_payment(coin, paid);
                                nation.last_day.wages_paid += paid;
                            }
                        }
                        nation.legitimacy_push += 0.01;
                    }
                    crate::game::pop::PopRole::Owner => {
                        // Marked; ownership itself is on the market.
                    }
                    _ => {}
                }
            }

            // Remainder dividend to the ruler pop once debt is clear and treasury exceeds buffer
            // (skipped during Full Default or on the day of total default).
            if !defaulted {
                nation.pay_ruler_dividend(coin, &mut self.actors.pops);
            }
            self.actors.nations.insert(id, nation);
        }
    }

    /// Reconciles hired `PopRole::Soldier` households toward `nation.military.target_size`,
    /// recruiting from surplus civilian pops or demobilizing excess back to civilian pops
    /// while conserving total households, people, and coin/property.
    fn reconcile_standing_army(&mut self, nation: &mut crate::game::nation::Nation) {
        let mut soldier_ids: Vec<usize> = self
            .actors
            .pops
            .values()
            .filter(|p| p.role == crate::game::pop::PopRole::Soldier && self.market.pops.contains(&p.id))
            .map(|p| p.id)
            .collect();
        soldier_ids.sort_unstable();

        let mut hired: f64 = soldier_ids
            .iter()
            .map(|id| self.actors.pops[id].demographics.household.count)
            .sum();
        let drafted: f64 = self
            .actors
            .pops
            .values()
            .filter(|p| p.role == crate::game::pop::PopRole::Conscript && self.market.pops.contains(&p.id))
            .map(|p| p.demographics.household.count)
            .sum();

        let target = nation.military.target_size.max(0.0);
        let currencies = self.market.currencies.clone();
        let skills: Vec<usize> = Vec::new();

        if hired + 0.5 < target {
            // Recruit up to a gentle daily pace from willing civilian pops with surplus households.
            let shortfall = target - hired;
            let mut want = (shortfall * 0.2).max(1.0).min(shortfall);
            let mut donors: Vec<usize> = self
                .actors
                .pops
                .values()
                .filter(|p| {
                    p.role == crate::game::pop::PopRole::None
                        && Some(p.id) != nation.ruler
                        && self.market.pops.contains(&p.id)
                        && !self.market.holds_shares(p.id)
                        && p.demographics.household.count >= 3.0
                })
                .map(|p| p.id)
                .collect();
            donors.sort_unstable_by(|a, b| {
                self.actors.pops[b]
                    .demographics
                    .household
                    .count
                    .total_cmp(&self.actors.pops[a].demographics.household.count)
                    .then(a.cmp(b))
            });

            let mut garrison_id = soldier_ids.first().copied();
            for donor_id in donors {
                if want < 1.0 {
                    break;
                }
                let avail = (self.actors.pops[&donor_id].demographics.household.count - 2.0).floor();
                let take = avail.min(want.floor());
                if take < 1.0 {
                    continue;
                }
                let new_id = self.next_pop_id();
                let mut recruits = self
                    .actors
                    .pops
                    .get_mut(&donor_id)
                    .expect("donor")
                    .split_off(new_id, take, &currencies, &skills);
                recruits.role = crate::game::pop::PopRole::Soldier;

                if let Some(gid) = garrison_id {
                    let garrison = self.actors.pops.get_mut(&gid).expect("garrison");
                    garrison.pre_growth_population = garrison.demographics.total_population();
                    garrison
                        .demographics
                        .household
                        .absorb(&recruits.demographics.household, recruits.demographics.household.count);
                    garrison.rescale();
                    garrison.absorb_property(&mut recruits);
                } else {
                    self.actors.pops.insert(new_id, recruits);
                    self.market.pops.insert(new_id);
                    garrison_id = Some(new_id);
                }
                hired += take;
                want -= take;
            }
        } else if hired > target + 0.5 {
            // The cap is hard: everything above target_size is demobilized now,
            // whether budget cuts or migration into the garrison put it there.
            let excess = hired - target;
            let mut drop_want = excess;
            let civ_target = self
                .actors
                .pops
                .values()
                .filter(|p| {
                    p.role == crate::game::pop::PopRole::None
                        && Some(p.id) != nation.ruler
                        && self.market.pops.contains(&p.id)
                })
                .map(|p| p.id)
                .min();

            for sid in soldier_ids {
                if drop_want < 1.0 {
                    break;
                }
                let count = self.actors.pops[&sid].demographics.household.count;
                if count - drop_want < 1.0 {
                    // Whole garrison pop returns to civilian life (or merges into a civilian pop).
                    if let Some(cid) = civ_target {
                        let mut gone = self.actors.pops.remove(&sid).expect("soldier pop");
                        let from_hh = gone.demographics.household.count;
                        let into = self.actors.pops.get_mut(&cid).expect("civ target");
                        let to_hh = into.demographics.household.count;
                        into.pre_growth_population = into.demographics.total_population();
                        into.demographics
                            .household
                            .absorb(&gone.demographics.household, from_hh);
                        into.rescale();
                        into.absorb_property(&mut gone);
                        self.market.relations.merge_pop_reputation(sid, cid, from_hh, to_hh);
                        self.market.pass_ownership(sid, cid);
                        self.market.unlist_merged(sid, cid);
                    } else if let Some(pop) = self.actors.pops.get_mut(&sid) {
                        pop.role = crate::game::pop::PopRole::None;
                    }
                    hired = (hired - count).max(0.0);
                    drop_want = (drop_want - count).max(0.0);
                } else {
                    let take = drop_want.floor().min(count - 1.0);
                    if take < 1.0 {
                        continue;
                    }
                    let new_id = self.next_pop_id();
                    let mut discharged = self
                        .actors
                        .pops
                        .get_mut(&sid)
                        .expect("soldier pop")
                        .split_off(new_id, take, &currencies, &skills);
                    discharged.role = crate::game::pop::PopRole::None;
                    if let Some(cid) = civ_target {
                        let into = self.actors.pops.get_mut(&cid).expect("civ target");
                        into.pre_growth_population = into.demographics.total_population();
                        into.demographics
                            .household
                            .absorb(&discharged.demographics.household, discharged.demographics.household.count);
                        into.rescale();
                        into.absorb_property(&mut discharged);
                    } else {
                        self.actors.pops.insert(new_id, discharged);
                        self.market.pops.insert(new_id);
                    }
                    hired = (hired - take).max(0.0);
                    drop_want = (drop_want - take).max(0.0);
                }
            }
        }

        nation.military.hired = hired;
        nation.military.drafted = drafted;
        nation.military.size = hired + drafted;
    }

    /// # Government Post-Production
    ///
    /// Runs after production so `firm.budget.output_value` and
    /// `firm.budget.input_cost` reflect today's runs:
    /// 1. Fills and collects VAT.
    /// 2. Covers daily operating losses on government-owned firms, booking
    ///    any printed debt coin onto `day`.
    fn government_post_production(&mut self, day: &mut LedgerDay) {
        let Some(coin) = self.market.principal() else { return; };
        let days_needs = self.days_needs();
        let mut ids: Vec<usize> = self.actors.nations.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let mut nation = self.actors.nations.remove(&id).expect("nation");
            nation.fill_vat(&mut self.actors, days_needs);
            let collected = nation.collect_taxes(coin, &mut self.actors);
            nation.last_day.tax_collected += collected;
            let borrowed = nation.cover_firm_losses_financed(&mut self.actors.firms, coin);
            if borrowed.minted > 0.0 {
                day.coins.entry(coin).or_default().minted += borrowed.minted;
            }
            if borrowed.from_foreign > 0.0 {
                day.coins.entry(coin).or_default().border_in += borrowed.from_foreign;
            }
            nation.finalize_module_stats();
            self.actors.nations.insert(id, nation);
        }
    }

    /// # Seed Government
    ///
    /// Creates nation 1 and a 5-household ruler pop if none exist.
    ///
    /// When the world defines a `beer` good, attaches a 10% vice tax on it.
    /// Copies species, culture, religion, and desires from the lowest-id pop
    /// when one exists so the ruler pop is not a bare husk.
    pub fn seed_government(&mut self) {
        if !self.actors.nations.is_empty() {
            return;
        }
        let mut nation = crate::game::nation::Nation::new(1, "Kingdom");
        // Example 10% vice tax on beer when present in world goods.
        if let Some((&beer_id, _)) = self
            .factuals
            .goods
            .iter()
            .filter(|(_, g)| g.name == "beer")
            .min_by_key(|(id, _)| **id)
        {
            nation.modules.push(crate::game::module::Module::SalesTax {
                target: crate::game::module::GoodTarget {
                    goods: vec![beer_id],
                    ..Default::default()
                },
                rate: crate::game::module::Price::Static(0.1),
                kind: crate::game::module::TaxKind::Percent,
                applies_to: crate::game::module::AppliesTo::Both,
                bureaucracy_cost: 0.0,
            });
        }
        // Seed ruler pop with 5 households, initialized from the lowest-id pop when one exists.
        let ruler_id = self.next_pop_id();
        let mut ruler = crate::game::pop::Pop::new(ruler_id);
        if let Some(template) = self.actors.pops.keys().min().and_then(|id| self.actors.pops.get(id)) {
            ruler.demographics.species = template.demographics.species;
            ruler.demographics.culture = template.demographics.culture;
            ruler.demographics.religion = template.demographics.religion;
            ruler.demographics.household = template.demographics.household.clone();
            ruler.desires = template.desires.clone();
        }
        // Buy-and-resell bread subsidy when present in world goods (dynamically sized by budget).
        if let Some((&bread_id, _)) = self
            .factuals
            .goods
            .iter()
            .filter(|(_, g)| g.name == "bread")
            .min_by_key(|(id, _)| **id)
        {
            nation.modules.push(crate::game::module::Module::PublicProvision {
                good: bread_id,
                target_units: 0.0,
                pricing: crate::game::module::PublicPricing::Margin(-0.30),
                allow_debt: true,
                owned_firm: None,
            });
        }
        ruler.demographics.household.count = 5.0;
        nation.personality = ruler.personality;
        self.actors.pops.insert(ruler_id, ruler);
        self.market.pops.insert(ruler_id);
        nation.ruler = Some(ruler_id);
        self.actors.nations.insert(1, nation);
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
        // Pay the owner from the firm.
        if let (Some(pop_id), Some(firm_id)) = (self.player_pop, self.player_firm) {
            let pay = firms.get(&firm_id).map(|f| f.owner_pay).unwrap_or(0.0);
            if pay > 0.0 {
                if let Some(coin) = self.market.principal() {
                    let moved = if let Some(firm) = firms.get_mut(&firm_id) {
                        if let Some(row) = firm.property.get_mut(&coin) {
                            let take = pay.min(row.quantity);
                            row.quantity -= take;
                            take
                        } else { 0.0 }
                    } else { 0.0 };
                    if moved > 0.0 {
                        if let Some(pop) = pops.get_mut(&pop_id) {
                            let row = pop.property.entry(coin).or_default();
                            row.quantity += moved;
                        }
                    }
                }
            }
        }
        // Transfer player pop's produced labor to the player firm.
        if let (Some(pop_id), Some(firm_id)) = (self.player_pop, self.player_firm) {
            let produced: Vec<(usize, f64)> = pops.get(&pop_id)
                .map(|p| {
                    p.property
                        .iter()
                        .filter(|(g, r)| {
                            r.produced > 0.0
                                && factuals.get_good(**g).is_some_and(|good| {
                                    good.name == "labor"
                                        || good.name.ends_with("_labor")
                                        || good.name == "craftsmanship"
                                })
                        })
                        .map(|(&g, r)| (g, r.produced))
                        .collect()
                })
                .unwrap_or_default();
            if !produced.is_empty() {
                if let Some(pop) = pops.get_mut(&pop_id) {
                    for (good, amount) in &produced {
                        if let Some(row) = pop.property.get_mut(good) {
                            row.quantity = (row.quantity - amount).max(0.0);
                            row.fresh = row.fresh.min(row.quantity);
                            row.produced = 0.0;
                        }
                    }
                }
                if let Some(firm) = firms.get_mut(&firm_id) {
                    for (good, amount) in produced {
                        let row = firm.property.entry(good).or_insert_with(|| crate::game::firm::FirmPRow::new());
                        row.quantity += amount;
                    }
                }
            }
        }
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
                let craft = self.factuals.get_process(line.process).is_some_and(|process| process.is_craft_in(&self.factuals));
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
            for line in firm.production_lines() {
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
    /// Allocates a fresh pop id strictly above all live, removed, and previously seen pop ids.
    pub(crate) fn next_pop_id(&mut self) -> usize {
        let removed = self.market.pop_removals().iter().map(|row| row.id);
        let next = self
            .actors
            .pops
            .keys()
            .copied()
            .chain(removed)
            .chain(std::iter::once(self.market.highest_pop_id))
            .max()
            .unwrap_or(0)
            + 1;
        self.market.highest_pop_id = self.market.highest_pop_id.max(next);
        next
    }

    pub(crate) fn prune_pops(&mut self, day: &mut LedgerDay) {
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
                    let from_hh = gone.demographics.household.count;
                    let to_hh = pops.get(&target).map_or(0.0, |p| p.demographics.household.count);
                    pops.get_mut(&target)
                        .expect("merge target is present")
                        .absorb_property(&mut gone);
                    pops.insert(id, gone);
                    self.market.relations.merge_pop_reputation(id, target, from_hh, to_hh);
                    self.market.pass_ownership(id, target);
                    for firm in self.actors.firms.values_mut() {
                        if let Some(bank) = firm.bank_mut() {
                            bank.migrate_actor(
                                crate::game::actor::Actor::Pop(id),
                                crate::game::actor::Actor::Pop(target),
                            );
                        }
                    }
                }
                None => {
                    self.market.relations.remove_actor(crate::game::actor::Actor::Pop(id));
                    self.pass_shares(id, None);
                    for firm in self.actors.firms.values_mut() {
                        if let Some(bank) = firm.bank_mut() {
                            bank.write_off_actor(crate::game::actor::Actor::Pop(id));
                        }
                    }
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
            self.market.record_event(crate::game::market::SimEvent::DiePop { id });
        }
    }

    /// # Decay
    ///
    /// Decays goods and desires.
    ///
    /// Hands the pops and firms to [`Actors::decay`]. Each firm then books
    /// what rotted and the day's depreciation as losses with
    /// [`Firm::book_rot`], priced on the market when it is listed there.
    fn decay(&mut self, day: &mut LedgerDay) {
        let market = &self.market;
        let nation_decayed = self.actors.decay_priced(&self.factuals, &|good| market.price(good));
        for &coin in &self.market.currencies {
            if let Some(&lost) = nation_decayed.get(&coin) {
                if lost > 0.0 {
                    day.coins.entry(coin).or_default().decayed += lost;
                }
            }
        }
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
        // Role production limits: compare the process's actual output goods.
        for pop in self.actors.pops.values_mut() {
            let allowed: Option<usize> = match pop.role {
                crate::game::pop::PopRole::Soldier | crate::game::pop::PopRole::Conscript => Some(112),
                crate::game::pop::PopRole::GovernmentAgent => Some(110), // clerical work
                _ => None,
            };
            if let Some(only) = allowed {
                for line in &mut pop.job.lines {
                    let produces_only = self
                        .factuals
                        .processes
                        .get(&line.process)
                        .is_some_and(|proc| proc.outputs.iter().any(|output| output.good == only));
                    if !produces_only {
                        line.target = Some(0.0);
                    }
                }
            }
        }
        // Charter gate on pop crafts: zero lines whose output good the pop may not sell.
        if let Some(nation) = self.actors.nations.values().next() {
            for pop in self.actors.pops.values_mut() {
                for line in &mut pop.job.lines {
                    let Some(proc) = self.factuals.processes.get(&line.process) else {
                        continue;
                    };
                    let blocked = proc.outputs.iter().any(|output| {
                        let categories = self
                            .factuals
                            .goods
                            .get(&output.good)
                            .map(|g| g.categories.as_slice())
                            .unwrap_or(&[]);
                        !nation.may_sell_with_ownership(crate::game::actor::Actor::Pop(pop.id), output.good, categories, Some(&self.market.ownership_graph))
                    });
                    if blocked {
                        line.target = Some(0.0);
                    }
                }
            }
        }
        // Integrated parents bail out starving / short-runway children before planning kills them.
        for f in self.actors.firms.values_mut() {
            if f.support_cooldown > 0 {
                f.support_cooldown = f.support_cooldown.saturating_sub(1);
            }
        }
        let bailouts = crate::game::subfirm::run_integrated_bailouts(&self.factuals, &self.market, &mut self.actors.firms);
        if let Some(coin) = self.market.principal() {
            for &(parent_id, child_id, amt) in &bailouts {
                let c_scale = self.actors.firms.get(&child_id).map_or(amt, |f| f.holding(coin).max(amt));
                let rel = crate::game::relations::relative_size(amt, c_scale);
                self.market.relations.add_mutual_relation(
                    crate::game::actor::Actor::Firm(parent_id),
                    crate::game::actor::Actor::Firm(child_id),
                    (0.08 * rel).max(0.02),
                );
            }
        }
        let partner_support = crate::game::partnership::run_partnership_support(&self.factuals, &self.market, &mut self.actors.firms);
        for (from_id, to_id, amt) in partner_support {
            self.market.mutual_stats.support_payments += 1;
            self.market.mutual_stats.support_coin += amt;
            self.market.relations.add_mutual_relation(
                crate::game::actor::Actor::Firm(from_id),
                crate::game::actor::Actor::Firm(to_id),
                0.05,
            );
        }
        let group_fin = crate::game::mutual::run_group_dues_and_support(&self.factuals, &self.market, &mut self.actors.firms);
        for &(from_id, to_id, _) in &group_fin.transfers {
            self.market.relations.add_mutual_relation(
                crate::game::actor::Actor::Firm(from_id),
                crate::game::actor::Actor::Firm(to_id),
                0.025,
            );
        }
        self.market.mutual_stats.dues_payments += group_fin.dues_payments;
        self.market.mutual_stats.dues_coin += group_fin.dues_coin;
        self.market.mutual_stats.support_payments += group_fin.support_payments;
        self.market.mutual_stats.support_coin += group_fin.support_coin;
        self.market.subfirm_stats.bailouts += bailouts.len();
        self.market.subfirm_stats.bailout_coin += bailouts.iter().map(|(_, _, amt)| *amt).sum::<f64>();
        // Refresh cached target profiles for Acquire valuation + vertical supply fit scoring.
        self.market.target_profiles = crate::game::subfirm::build_target_profiles(
            &self.factuals,
            &self.market,
            &self.actors.firms,
        );
        self.actors.planning(&self.factuals, &self.market);
        // Cap soldier/conscript enforcement production time to the nation's enforcement_share dial.
        let enforcement_share = self
            .actors
            .nations
            .values()
            .next()
            .map(|n| n.military.enforcement_share.clamp(0.0, 1.0))
            .unwrap_or(0.5);
        for pop in self.actors.pops.values_mut() {
            if !matches!(
                pop.role,
                crate::game::pop::PopRole::Soldier | crate::game::pop::PopRole::Conscript
            ) {
                continue;
            }
            let budget = pop.time_grant(&self.factuals);
            let max_enf_time = (budget * enforcement_share).max(0.0);
            for line in &mut pop.job.lines {
                let proc_opt = self.factuals.processes.get(&line.process);
                let makes_enforcement = proc_opt
                    .is_some_and(|proc| proc.outputs.iter().any(|output| output.good == crate::game::good::ENFORCEMENT));
                if makes_enforcement {
                    let time_per: f64 = proc_opt
                        .map(|proc| {
                            proc.inputs
                                .iter()
                                .filter(|i| i.good == crate::game::good::TIME)
                                .map(|i| i.amount)
                                .sum::<f64>()
                        })
                        .unwrap_or(1.0);
                    let denom = if time_per > 0.0 { time_per } else { 1.0 };
                    let max_runs = max_enf_time / denom;
                    if let Some(target) = line.target {
                        line.target = Some(target.min(max_runs));
                    }
                } else {
                    line.target = Some(0.0);
                }
            }
        }
        self.run_closure_then_liquidate(day);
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
        let mut counts: HashMap<(usize, usize), u32> = HashMap::default();
        for id in firm_ids {
            let Some(firm) = self.actors.firms.get(&id).filter(|firm| !firm.is_dead()) else {
                continue;
            };
            let owner = self
                .market
                .ownership_graph
                .primary_pop_owner(id)
                .or_else(|| self.market.owners_of(OwnershipSubject::Firm(id)).into_iter().next());
            let Some(owner) = owner else {
                continue;
            };
            let mut named: Vec<usize> = Vec::new();
            for line in firm.production_lines() {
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
        let mut best: HashMap<usize, (f64, usize)> = HashMap::default();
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
        let mut counts: HashMap<usize, u32> = HashMap::default();
        let mut chronic: HashMap<usize, u32> = HashMap::default();
        let mut gaps: HashMap<usize, f64> = HashMap::default();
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
                .production_lines()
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
        let mut groups: crate::game::util::HashMap<(usize, usize, usize, usize), Vec<usize>> =
            crate::game::util::HashMap::default();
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
        self.market.record_event(crate::game::market::SimEvent::Migration { from: src, to: dest, households });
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

    fn run_closure_then_liquidate(&mut self, day: &mut LedgerDay) {
        let closure_flows = crate::game::econ_module::run_bank_closure(
            &self.market,
            self.turn,
            &self.factuals,
            &mut self.actors.pops,
            &mut self.actors.firms,
            &mut self.actors.institutions,
            &mut self.actors.nations,
        );
        if let Some(coin) = self.market.principal() {
            closure_flows.apply_to(day.coins.entry(coin).or_default());
        }
        self.liquidate_dead_firms(day);
    }

    pub(crate) fn liquidate_dead_firms(&mut self, day: &mut LedgerDay) {
        let closure_flows = crate::game::econ_module::run_bank_closure(
            &self.market,
            self.turn,
            &self.factuals,
            &mut self.actors.pops,
            &mut self.actors.firms,
            &mut self.actors.institutions,
            &mut self.actors.nations,
        );
        if let Some(coin) = self.market.principal() {
            closure_flows.apply_to(day.coins.entry(coin).or_default());
        }
        // Loop because parent collapse loss-sharing can cascade into integrated children.
        loop {
            let mut dead: Vec<usize> = self.actors.firms.iter()
                .filter(|(_, f)| f.is_dead())
                .map(|(id, _)| *id)
                .collect();
            if dead.is_empty() {
                break;
            }
            // Banks still settling stay dead but are not liquidated yet.
            if dead.iter().all(|id| self.actors.firms.get(id).is_some_and(crate::game::econ_module::bank_closure_pending)) {
                break;
            }
            dead.sort_unstable();
            // Step 1: Highly integrated children absorb dying parents' uncovered losses.
            if let Some(coin) = self.market.principal() {
                for &pid in &dead {
                    let absorbed = crate::game::subfirm::absorb_parent_collapse_losses(
                        pid,
                        coin,
                        &self.factuals,
                        &mut self.actors.firms,
                    );
                    for (child_id, amt, collapsed) in absorbed {
                        self.market.relations.add_relation(
                            crate::game::actor::Actor::Firm(child_id),
                            crate::game::actor::Actor::Firm(pid),
                            -0.20,
                        );
                        self.market.subfirm_stats.parent_collapse_absorptions += 1;
                        self.market.subfirm_stats.parent_collapse_coin += amt;
                        if collapsed {
                            self.market.subfirm_stats.parent_collapse_cascades += 1;
                        }
                    }
                }
            }
            // Refresh dead set in case an integrated child collapsed under its parent's losses.
            let mut all_dead: Vec<usize> = self.actors.firms.iter()
                .filter(|(_, f)| f.is_dead())
                .map(|(id, _)| *id)
                .collect();
            all_dead.sort_unstable();
            // Step 2: Liquidate parents before their dying children so shares pass up to live holders.
            let ordered = crate::game::subfirm::liquidation_order(&all_dead, &self.actors.firms);
            for id in ordered {
            let heir = largest_pop(&self.actors.pops, &self.market, 0);
            if self.actors.firms.get(&id).is_some_and(crate::game::econ_module::bank_closure_pending) {
                continue;
            }
            if let Some(mut firm) = self.actors.firms.remove(&id) {
                if let Some(coin) = self.market.principal() {
                    // 1. If this closing firm is a bank, pay depositors pro rata
                    //    from its coin before share::liquidate pays shareholders.
                    if let Some(bank) = firm.bank_mut() {
                        let deposits: Vec<(crate::game::actor::Actor, f64)> =
                            bank.deposits.iter().map(|(&a, &v)| (a, v)).collect();
                        bank.deposits.clear();
                        bank.pending_withdrawals.clear();
                        bank.loans.clear();
                        let total_dep: f64 = deposits.iter().map(|(_, v)| v.max(0.0)).sum();
                        let avail = firm.holding(coin);
                        if total_dep > crate::game::econ_module::BANK_MIN_AMOUNT
                            && avail > crate::game::econ_module::BANK_MIN_AMOUNT
                        {
                            let ratio = (avail / total_dep).min(1.0);
                        if ratio < 1.0 - 1e-6 {
                            let hit = self.factuals.config.relations.bank_failure_reputation_hit * (1.0 - ratio);
                            self.market.relations.add_local_reputation(crate::game::actor::Actor::Firm(id), hit);
                        }
                            for (actor, bal) in deposits {
                                if bal <= crate::game::econ_module::BANK_MIN_AMOUNT {
                                    continue;
                                }
                                let want = (bal * ratio).min(firm.holding(coin));
                                if want <= crate::game::econ_module::BANK_MIN_AMOUNT {
                                    continue;
                                }
                                match actor {
                                    crate::game::actor::Actor::Pop(pid) => {
                                        if let Some(pop) = self.actors.pops.get_mut(&pid) {
                                            let paid = firm.release_good(coin, want);
                                            if paid > 0.0 {
                                                pop.receive_payment(coin, paid);
                                            }
                                        }
                                    }
                                    crate::game::actor::Actor::Firm(fid) => {
                                        if let Some(other) = self.actors.firms.get_mut(&fid) {
                                            if !other.is_dead() {
                                                let paid = firm.release_good(coin, want);
                                                if paid > 0.0 {
                                                    other.receive_good(coin, paid);
                                                }
                                            }
                                        }
                                    }
                                    crate::game::actor::Actor::Nation(nid) => {
                                        if let Some(nation) = self.actors.nations.get_mut(&nid) {
                                            let paid = firm.release_good(coin, want);
                                            if paid > 0.0 {
                                                nation.receive(coin, paid);
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        // Drop any sovereign bonds held by this closed bank.
                        for nation in self.actors.nations.values_mut() {
                            nation.bonds.retain(|b| b.holder != crate::game::actor::Actor::Firm(id));
                        }
                    }

                    // 2. If this dying firm held deposits or unpaid loans at live banks,
                    //    pull its deposit back first, then recover owed loan principal
                    //    before share::liquidate pays shareholders.
                    let mut bank_ids: Vec<usize> = self
                        .actors
                        .firms
                        .iter()
                        .filter(|(_, f)| !f.is_dead() && f.is_bank())
                        .map(|(&bid, _)| bid)
                        .collect();
                    bank_ids.sort_unstable();
                    let self_actor = crate::game::actor::Actor::Firm(id);
                    for bid in bank_ids {
                        let Some(bank_firm) = self.actors.firms.get_mut(&bid) else {
                            continue;
                        };
                        // Return dying firm's deposit from this live bank (up to bank cash).
                        let dep_bal = bank_firm
                            .bank_mut()
                            .and_then(|b| {
                                b.pending_withdrawals.remove(&self_actor);
                                b.deposits.remove(&self_actor)
                            })
                            .unwrap_or(0.0);
                        if dep_bal > crate::game::econ_module::BANK_MIN_AMOUNT {
                            let returned = bank_firm.release_good(coin, dep_bal);
                            if returned > 0.0 {
                                firm.receive_good(coin, returned);
                                if let Some(b) = bank_firm.bank_mut() {
                                    b.stats.withdrawals_paid += returned;
                                }
                            }
                        }
                        // Recover unpaid loans owed by this dying firm to this live bank.
                        let owed: f64 = bank_firm
                            .bank_mut()
                            .map(|b| {
                                let mut sum = 0.0;
                                b.loans.retain(|loan| {
                                    if loan.borrower == self_actor {
                                        sum += loan.principal;
                                        false
                                    } else {
                                        true
                                    }
                                });
                                sum
                            })
                            .unwrap_or(0.0);
                        if owed > crate::game::econ_module::BANK_MIN_AMOUNT {
                            let recovered = firm.release_good(coin, owed);
                            if recovered > 0.0 {
                                bank_firm.receive_good(coin, recovered);
                            }
                            let loss = (owed - recovered).max(0.0);
                            if let Some(b) = bank_firm.bank_mut() {
                                b.stats.loans_repaid += recovered;
                                if loss > crate::game::econ_module::BANK_MIN_AMOUNT {
                                    b.stats.loan_defaults += loss;
                                    b.day_net -= loss;
                                }
                            }
                        }
                    }
                }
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
            self.market.relations.remove_actor(crate::game::actor::Actor::Firm(id));
            if let Some(firm) = self.actors.firms.remove(&id) {
                self.market.keep_liquidated_checking_bank(&firm, self.turn);
            }
            self.market.firms.remove(&id);
            }
        }
    }
}

mod found;
#[allow(unused_imports)]
pub(crate) use found::{split_households, give_owner_labor, LineCandidate};
#[cfg(test)]
mod tests;
use found::{largest_pop, merge_target, take_listed};
pub(crate) use found::line_relation;
