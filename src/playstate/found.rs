//! Firm founding, labor splits, and line helpers.
//!
//! Split from playstate.rs.

use super::PlayState;
use crate::game::econ_module::{grant_investment_loan, investment_offer, line_boost, note_boosted_line};
use crate::game::factuals::Factuals;
use crate::game::market::Market;
use crate::game::pop::Pop;
use crate::game::firm::Firm;
use crate::game::firm::{
    FirmPRow,
    LineEvent,
    LineEventKind,
    LineReason,
    ProductionLine,
    inputs_obtainable,
};
use crate::game::good::TIME;
use crate::game::job::{Job, JobLine};
use crate::game::market::{FirmFounding, LaborSplit, OwnerReinvestment, OwnershipSubject};
use crate::game::pop::{firm_purse, line_value, purchase_cost};
use crate::game::process::{InputType, Process, ProcessTag};
use rand::Rng;
use rand::SeedableRng;
use rand::rngs::StdRng;
use crate::game::util::{HashMap, HashSet};

/// Stands for the merchant in a founding candidate's `process` slot, see
/// [`PlayState::found_once`]; no real process has this id. A merchant is
/// recorded under good 0, which no firm makes, so it closes no good to others.
const MERCHANT_CANDIDATE: usize = usize::MAX;
/// Stands for the domestic merchant in a founding candidate's `process` slot,
/// like [`MERCHANT_CANDIDATE`]: no real process has this id, and it is recorded
/// under good 0 too.
const DOMESTIC_MERCHANT_CANDIDATE: usize = usize::MAX - 1;

/// Sentinel process id for a bank firm in [`PlayState::found_once`].
const BANK_CANDIDATE: usize = usize::MAX - 2;

/// # Is Trader Candidate
///
/// Whether a founding candidate's `process` slot stands for a trading firm, a
/// border merchant or a domestic merchant, and not a real process. A trader has
/// no line and no labor for its owner.
fn is_trader_candidate(process: usize) -> bool {
    process == MERCHANT_CANDIDATE || process == DOMESTIC_MERCHANT_CANDIDATE || process == BANK_CANDIDATE
}

/// A local merchant as a founding candidate: the trade's profit and cost on
/// the same terms as a process, see [`PlayState::merchant_candidate`].
#[derive(Debug, Clone, Copy)]
struct MerchantCandidate {
    /// Days of its owner share's basic needs the merchant is seeded with.
    capital_days: f64,
    /// Coin a real first batch needs, see [`ExternalMarket::first_batch_cost`].
    ///
    /// [`ExternalMarket::first_batch_cost`]: crate::game::trade::ExternalMarket::first_batch_cost
    batch: f64,
    /// Expected profit a day, see [`ExternalMarket::trade_terms`].
    ///
    /// [`ExternalMarket::trade_terms`]: crate::game::trade::ExternalMarket::trade_terms
    margin: f64,
    /// The selection terms: that profit on that day's cost, so the return on
    /// cost is exactly the trade potential, as a process's is its margin over
    /// its spend.
    terms: crate::game::market::SelectTerms,
}

impl PlayState {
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
    pub(crate) fn found_firm(&mut self) {
        let config = &self.factuals.config.firm;
        let (chance, repeat) = (config.found_chance.clamp(0.0, 1.0), config.found_repeat_factor.clamp(0.0, 1.0));
        if chance <= 0.0 || self.market.principal().is_none() {
            return;
        }
        let mut rng = StdRng::seed_from_u64(self.turn ^ 0xF0F0);
        let mut today: HashMap<usize, u32> = HashMap::default();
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
    ///
    /// # Merchants
    ///
    /// While the market has an external market (trade is on for the scenario,
    /// see [`ExternalMarketData::enabled`](crate::game::trade::ExternalMarketData::enabled)),
    /// with profitable opportunities, see
    /// [`crate::game::trade::ExternalMarket::trade_potential`], and fewer live
    /// local merchants than it has opportunities (at most [`crate::game::econ_module::MAX_MERCHANTS`]), a
    /// merchant is one more candidate beside the processes, see
    /// [`Self::merchant_candidate`]. It is scored by [`selection_scores`] with the
    /// processes: its profit and spend are the day's, see
    /// [`crate::game::trade::ExternalMarket::trade_terms`], so its return on cost is the trade
    /// potential, the same scale as a process's margin over spend. Founders,
    /// cooldowns, the household split, the owner split and the draw are those
    /// of any firm. It is viable for a founder that can fund
    /// the larger of `merchant_capital_days` of its owner share's basic needs and
    /// the first batch (or the former alone if it cannot fund the batch), with a
    /// margin above `firm.found_min_margin`. It has no line and no labor for the
    /// owner, see [`Self::open_merchant`]. The day's roll is the same one as for
    /// any firm, so no separate chance applies.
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
            // Charter/ban gate: if a nation bans or charters this good,
            // an unchartered new firm cannot be founded to sell it.
            if let Some(nation) = self.actors.nations.values().next() {
                let categories = self.factuals.goods.get(&output.good)
                    .map(|g| g.categories.as_slice()).unwrap_or(&[]);
                if nation.is_banned(output.good, categories) || nation.is_chartered(output.good, categories) {
                    continue;
                }
            }
            let row = self.market.goods.get(&output.good);
            let flooded = row.is_some_and(|row| row.offered > row.sought * 2.0 && row.offered > 1.0);
            if flooded || !inputs_reachable(process, &self.market, &worked) {
                continue;
            }
            let terms = select_terms(process, target, &self.market, &self.factuals, 0.0, &HashMap::default(), &floors);
            if founded_lately(output.good, terms.pressure) {
                continue;
            }
            goods.push((output.good, id, terms));
        }
        let merchant = self.merchant_candidate();
        if let Some(m) = merchant {
            goods.push((0, MERCHANT_CANDIDATE, m.terms));
        }
        let domestic = self.domestic_merchant_candidate();
        if let Some(m) = domestic {
            goods.push((0, DOMESTIC_MERCHANT_CANDIDATE, m.terms));
        }
        let bank = self.bank_candidate();
        if let Some(m) = bank {
            goods.push((0, BANK_CANDIDATE, m.terms));
        }
        let trader = |process: usize| match process {
            MERCHANT_CANDIDATE => merchant,
            DOMESTIC_MERCHANT_CANDIDATE => domestic,
            BANK_CANDIDATE => bank,
            _ => None,
        };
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
                        if is_trader_candidate(process) {
                            if let Some(m) = trader(process) {
                                let base_cost = m.capital_days * day * share;
                                if let Some(cost) = merchant_cost(base_cost, m.batch, spare, m.margin, min_margin) {
                                    viable.push((weight, cost, good, process));
                                }
                            }
                            continue;
                        }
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
                        if is_trader_candidate(process) {
                            if let Some(m) = trader(process) {
                                let base_cost = m.capital_days * half_day;
                                if let Some(cost) = merchant_cost(base_cost, m.batch, capital, m.margin, min_margin) {
                                    viable.push((weight, cost, good, process));
                                }
                            }
                            continue;
                        }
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
                if let Some(worker) = worker.filter(|_| !is_trader_candidate(process)) {
                    give_owner_labor(worker, &self.factuals, process, target);
                }
                if let Some(owner) = owner {
                    self.market.pops.insert(pop_id);
                    self.actors.pops.insert(pop_id, owner);
                }
                if process == MERCHANT_CANDIDATE {
                    self.open_merchant(chosen.pop, pop_id, cost, false);
                } else if process == DOMESTIC_MERCHANT_CANDIDATE {
                    self.open_domestic_merchant(chosen.pop, pop_id, cost, false);
                } else if process == BANK_CANDIDATE {
                    self.open_bank(chosen.pop, pop_id, cost, false);
                } else {
                    self.open_firm(chosen.pop, pop_id, good, process, cost, false);
                }
            }
            Kind::Split => {
                let removed = self.market.pop_removals().iter().map(|row| row.id);
                let child_id = self.actors.pops.keys().copied().chain(removed).max().unwrap_or(0) + 1;
                let mut child = self.actors.pops.get_mut(&chosen.pop).expect("splitting owner is present").split_half(child_id);
                child.pay_out(principal, cost);
                if !is_trader_candidate(process) {
                    give_owner_labor(&mut child, &self.factuals, process, target);
                }
                self.market.pops.insert(child_id);
                self.actors.pops.insert(child_id, child);
                if process == MERCHANT_CANDIDATE {
                    self.open_merchant(chosen.pop, child_id, cost, true);
                } else if process == DOMESTIC_MERCHANT_CANDIDATE {
                    self.open_domestic_merchant(chosen.pop, child_id, cost, true);
                } else if process == BANK_CANDIDATE {
                    self.open_bank(chosen.pop, child_id, cost, true);
                } else {
                    self.open_firm(chosen.pop, child_id, good, process, cost, true);
                }
            }
        }
        true
    }

    /// # Merchant Candidate
    ///
    /// The local merchant as a founding candidate for [`Self::found_once`], if
    /// one may be founded today.
    ///
    /// Needs a principal currency, an external market (so trade is on for the
    /// scenario), a positive
    /// [`trade_potential`](crate::game::trade::ExternalMarket::trade_potential) and a
    /// first batch to fund, see [`crate::game::trade::ExternalMarket::first_batch_cost`],
    /// and fewer live local merchants than it has opportunities, at most
    /// [`crate::game::econ_module::MAX_MERCHANTS`]. Its profit and spend a day are those of every
    /// profitable opportunity, see [`crate::game::trade::ExternalMarket::trade_terms`], so
    /// its return on cost is the potential, as a process's is its margin over its spend. Its
    /// salability is the middle 0.5, it has no demand gap and no pressure.
    ///
    /// TODO(future): once multi-level firms exist, an existing firm that finds
    /// most of its output is exported (or its inputs imported) should be able
    /// to grow by adding a trade arm, instead of only a new firm being founded.
    fn merchant_candidate(&self) -> Option<MerchantCandidate> {
        use crate::game::econ_module::BorderMerchant;
        let terms = BorderMerchant::founding_terms(&self.market)?;
        let live = self.actors.firms.values().filter(|firm| !firm.is_dead() && firm.is_local_border_merchant()).count();
        if live >= BorderMerchant::founding_cap(terms.opportunities) {
            return None;
        }
        Some(MerchantCandidate {
            capital_days: BorderMerchant::founding_capital_days(&self.market),
            batch: terms.batch,
            margin: terms.profit,
            terms: terms.select_terms(),
        })
    }

    /// # Domestic Merchant Candidate
    ///
    /// The domestic merchant as a founding candidate for [`Self::found_once`],
    /// if one may be founded today.
    ///
    /// Needs a principal currency and dips in storable goods, see
    /// [`DomesticMerchant::founding_terms`], on goods a new firm may sell: a good
    /// a nation bans or charters is left out, as for the processes. Fewer live
    /// domestic merchants than it has dips, at most
    /// [`MAX_DOMESTIC_MERCHANTS`], so a market with no dips, such as a flat one
    /// or a first day with no price history, founds none, and the world does not
    /// fill with identical merchants. Its profit and spend a day are those of
    /// every dip, so its return on cost is the founding score, on the same scale
    /// as a process's margin over its spend. It has no demand gap and no
    /// pressure, and its salability is the middle.
    fn domestic_merchant_candidate(&self) -> Option<MerchantCandidate> {
        use crate::game::econ_module::{DomesticMerchant, FOUNDING_CAPITAL_DAYS, MAX_DOMESTIC_MERCHANTS};
        self.market.principal()?;
        let nation = self.actors.nations.values().next();
        let allowed = |good: usize| {
            let categories = self.factuals.goods.get(&good).map(|g| g.categories.as_slice()).unwrap_or(&[]);
            nation.is_none_or(|n| !n.is_banned(good, categories) && !n.is_chartered(good, categories))
        };
        let terms = DomesticMerchant::founding_terms(&self.market, &self.factuals, &allowed)?;
        let live = self.actors.firms.values().filter(|firm| !firm.is_dead() && firm.is_domestic_merchant()).count();
        if live >= terms.opportunities.min(MAX_DOMESTIC_MERCHANTS) {
            return None;
        }
        Some(MerchantCandidate {
            capital_days: FOUNDING_CAPITAL_DAYS,
            batch: terms.batch,
            margin: terms.profit,
            terms: terms.select_terms(),
        })
    }

    /// # Open Merchant
    ///
    /// Starts a border merchant firm owned by pop `owner`, with `capital` of
    /// the principal already paid out of `founder`'s side. `owner_split` marks
    /// the owner split route, as for [`Self::open_firm`].
    ///
    /// It has no production line, only a border merchant module, see
    /// [`crate::game::econ_module::BorderMerchant`], so it never starves and
    /// lives until the trade phase winds it up. See [`Self::open_trader`].
    /// Returns the firm id.
    pub(crate) fn open_merchant(&mut self, founder: usize, owner: usize, capital: f64, owner_split: bool) -> usize {
        let idle_limit = self.market.external.as_ref().map_or(0, |ext| ext.merchant_idle_days);
        self.open_trader(founder, owner, capital, owner_split, "merchants", |firm| {
            let _ = crate::game::econ_module::try_add_module(firm, crate::game::econ_module::EconomicModule::new_border_merchant(idle_limit));
        })
    }

    /// # Open Domestic Merchant
    ///
    /// Starts a domestic merchant firm owned by pop `owner`, with `capital` of
    /// the principal already paid out of `founder`'s side. `owner_split` marks
    /// the owner split route, as for [`Self::open_firm`].
    ///
    /// It has no production line, only a
    /// [`crate::game::econ_module::DomesticMerchant`] module, so it lives while
    /// the module is active. See [`Self::open_trader`]. Returns the firm id.
    pub(crate) fn open_domestic_merchant(&mut self, founder: usize, owner: usize, capital: f64, owner_split: bool) -> usize {
        self.open_trader(founder, owner, capital, owner_split, "domestic merchants", |firm| {
            let _ = crate::game::econ_module::try_add_module(firm, crate::game::econ_module::EconomicModule::new_domestic_merchant());
        })
    }

    /// A bank firm as a founding candidate for [`Self::found_once`], if spare
    /// coin supports one and the market is below its bank cap.
    fn bank_candidate(&self) -> Option<MerchantCandidate> {
        use crate::game::econ_module::{Bank, BANK_FOUNDING_CAPITAL_DAYS};
        let coin = self.market.principal()?;
        if let Some(nation) = self.actors.nations.values().next() {
            let categories = self
                .factuals
                .goods
                .get(&coin)
                .map(|g| g.categories.as_slice())
                .unwrap_or(&[]);
            if nation.is_banned(coin, categories) || nation.is_chartered(coin, categories) {
                return None;
            }
        }
        let terms = Bank::founding_terms(&self.market, &self.actors.pops, &self.actors.firms, &self.factuals)?;
        Some(MerchantCandidate {
            capital_days: BANK_FOUNDING_CAPITAL_DAYS,
            batch: terms.batch,
            margin: terms.profit,
            terms: terms.select_terms(),
        })
    }

    /// Starts a bank firm owned by pop `owner`, carrying an
    /// [`crate::game::econ_module::Bank`] module.
    pub(crate) fn open_bank(&mut self, founder: usize, owner: usize, capital: f64, owner_split: bool) -> usize {
        self.open_trader(founder, owner, capital, owner_split, "bank", |firm| {
            let _ = crate::game::econ_module::try_add_module(firm, crate::game::econ_module::EconomicModule::new_bank());
        })
    }

    /// # Open Trader
    ///
    /// Starts a trading firm named `name` owned by pop `owner`, with `capital`
    /// of the principal already paid out of `founder`'s side, and lets `mark`
    /// give it its trade. `owner_split` marks the owner split route, as for
    /// [`Self::open_firm`].
    ///
    /// The firm takes the next free id and has no production line. It holds its
    /// capital out of the excess dividend over `firm.found_hold_days`, the
    /// `owner` gets the whole of it, and the founding goes on the market's
    /// events and on [`Market::foundings`] under good 0, which no firm ever
    /// makes, so it does not close a good to the other founders. Returns the
    /// firm id.
    fn open_trader(
        &mut self,
        founder: usize,
        owner: usize,
        capital: f64,
        owner_split: bool,
        name: &str,
        mark: impl FnOnce(&mut Firm),
    ) -> usize {
        let Some(principal) = self.market.principal() else {
            return 0;
        };
        let hold_days = self.factuals.config.firm.found_hold_days;
        let listed = self.market.firms.iter().copied();
        let mut firm_id = self.actors.firms.keys().copied().chain(listed).max().unwrap_or(0) + 1;
        while self.market.issued_ownership(OwnershipSubject::Firm(firm_id)) > 0.0 {
            firm_id += 1;
        }
        self.market.record_event(crate::game::market::SimEvent::FoundFirm { pop: founder, firm: firm_id });
        if owner != founder {
            self.market.record_event(crate::game::market::SimEvent::Split { parent: founder, child: owner });
        }
        let mut firm = Firm::new(firm_id, name.to_string());
        firm.property.insert(principal, FirmPRow::new().with_quantity(capital));
        firm.starting_capital = Some(capital);
        firm.held_days = hold_days;
        mark(&mut firm);
        let owner_personality = self.actors.pops.get(&owner).map(|pop| pop.personality).unwrap_or_default();
        firm.personality = crate::game::personality::Personality::drawn(self.turn.rotate_left(32) ^ firm_id as u64)
            .inherit(&owner_personality, crate::game::personality::OWNER_SHARE);
        self.market.firms.insert(firm_id);
        self.market.issue_ownership(OwnershipSubject::Firm(firm_id), owner, 1.0);
        self.market.foundings.push(FirmFounding {
            turn: self.turn,
            firm: firm_id,
            owner,
            founder,
            good: 0,
            owner_split,
        });
        self.actors.firms.insert(firm_id, firm);
        if let Some(owner_pop) = self.actors.pops.get_mut(&owner) {
            if let Some(firm) = self.actors.firms.get_mut(&firm_id) {
                crate::game::share::mint_for_firm(&mut self.factuals, firm, owner_pop);
            }
        }
        firm_id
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
        let mut costs: HashMap<usize, Vec<f64>> = HashMap::default();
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
    pub(crate) fn open_firm(&mut self, founder: usize, owner: usize, good: usize, process: usize, capital: f64, owner_split: bool) -> usize {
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
        self.market.record_event(crate::game::market::SimEvent::FoundFirm { pop: founder, firm: firm_id });
        if owner != founder {
            self.market.record_event(crate::game::market::SimEvent::Split { parent: founder, child: owner });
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
        firm.add_production_line(ProductionLine {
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
        let mut served = HashSet::default();
        let mut profitable = HashSet::default();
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
    pub(crate) fn idle_short_goods(&self) -> HashSet<usize> {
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
        let mut goods = HashSet::default();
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
    /// off. A firm adds at most one line a day. The per-line factor is
    /// kept beside the managerial cost: a firm whose management fulfillment is
    /// under `firm.management.expand_min_fulfillment` adds no line, and each
    /// candidate's margin is net of the managerial work its line
    /// would add to the firm's overhead, see [`line_candidates`].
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
            let Some(firm) = self.actors.firms.get(&id).filter(|firm| !firm.is_dead() && !firm.controlled) else {
                continue;
            };
            let roll = rng.r#gen::<f64>();
            // A firm still settling in adds no line, and its owner pays in
            // for none, see [`Firm::settling`].
            if !firm.has_production_lines() || firm.settling {
                continue;
            }
            // A firm that cannot get the managerial work its
            // complexity needs is stretched, and adds no line until it can,
            // see [`Firm::management`].
            if firm.management.fulfillment < config.management.expand_min_fulfillment {
                continue;
            }
            // A firm that did not make a profit today may still add a line
            // for a good nobody is supplying, when its smoothed profit is
            // positive. That line is paid out of the same surplus.
            let relaxed = !firm.made_a_profit();
            let self_funds = !(relaxed && (idle_short.is_empty() || firm.profit_surplus() <= 0.0));
            // Its owner may pay in for a line that makes a good buyers have
            // gone short of.
            let owner = self
                .market
                .ownership_graph
                .primary_pop_owner(id)
                .or_else(|| self.market.owners_of(OwnershipSubject::Firm(id)).first().copied());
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
            if roll >= add_line_chance(&self.factuals, firm.production_line_count(), gap_ratio) {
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
            // Last, a firm that made a profit today and is above its reserve
            // may borrow the gap a line costs beyond what it can fund, when
            // the line's profit pays the loan, see
            // [`crate::game::econ_module::investment_offer`].
            let mut bank_funded = false;
            if viable.is_empty() && !relaxed && above_reserve >= 0.0 {
                if let Some(coin) = principal {
                    viable = all
                        .iter()
                        .filter(wanted)
                        .filter(|row| row.cost > spare.max(0.0) + 1e-9)
                        .filter(|row| obtainable(row))
                        .filter(|row| investment_offer(&self.actors.firms, firm, coin, row.cost, spare, row.margin).is_some())
                        .copied()
                        .collect();
                    bank_funded = !viable.is_empty();
                    if bank_funded {
                        owner_paid = false;
                    }
                }
            }
            let Some(pick) = pick_line(&viable, &mut rng) else {
                continue;
            };
            let process = pick.process;
            let all_total: f64 = all.iter().map(|row| row.weight).sum();
            let all_top = all.iter().map(|row| row.weight).fold(0.0, f64::max);
            let chosen = *viable.iter().find(|row| row.process == process).expect("pick is viable");
            let good = factuals.get_process(process).and_then(|row| row.outputs.first()).map_or(0, |row| row.good);
            // A firm that made a profit, is above its reserve and faces unmet
            // demand of at least 1.5 runs may lean into growth: open the line
            // at 1.5x to 2.0x the usual target and borrow the larger cost,
            // see [`line_boost`]. The loan is the cost beyond what the firm
            // already has for the line: its spare, plus the owner's payment
            // when the owner is paying in, counted once. A refused loan leaves
            // the usual line below.
            let boost_plan = match (principal, factuals.get_process(process)) {
                (Some(coin), Some(row))
                    if !relaxed
                        && above_reserve >= 0.0
                        && !firm.is_bank()
                        && chosen.run_output > 1e-9 =>
                {
                    line_boost(firm.personality.aggression, chosen.demand / chosen.run_output)
                        .filter(|boost| inputs_obtainable(row, target * boost, Some(firm), market, Some(&worked), factuals))
                        .and_then(|boost| {
                            let base = spare.max(0.0) + if owner_paid { owner_budget.min(chosen.cost).max(0.0) } else { 0.0 };
                            investment_offer(&self.actors.firms, firm, coin, chosen.cost * boost, base, chosen.margin * boost)
                                .map(|offer| (boost, offer))
                        })
                }
                _ => None,
            };
            let usual_offer = if bank_funded {
                principal.and_then(|coin| investment_offer(&self.actors.firms, firm, coin, chosen.cost, spare, chosen.margin))
            } else {
                None
            };
            // The bank lends the gap into the firm's line fund before the line
            // is added, so a failed loan leaves the firm as it was.
            let mut final_target = target;
            let mut boosted = false;
            if let (Some((boost, offer)), Some(coin)) = (boost_plan, principal) {
                if grant_investment_loan(&mut self.actors.firms, id, coin, offer) > 0.0 {
                    note_boosted_line(&mut self.actors.firms, offer.bank, boost);
                    final_target = target * boost;
                    boosted = true;
                }
            }
            if bank_funded && !boosted {
                let lent = match (usual_offer, principal) {
                    (Some(offer), Some(coin)) => grant_investment_loan(&mut self.actors.firms, id, coin, offer),
                    _ => 0.0,
                };
                if lent <= 0.0 {
                    continue;
                }
            }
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
            firm.add_production_line(ProductionLine {
                process,
                target: Some(final_target),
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
    pub(crate) fn merge_idle_owners(&mut self) {
        let grace = u64::from(self.factuals.config.firm.owner_grace_days);
        let turn = self.turn;
        let mut ids: Vec<usize> = self.market.pops.iter().copied().collect();
        ids.sort_unstable();
        // Note who holds no live firm and who has one again.
        let graph = crate::game::ownership_graph::OwnershipGraph::build_from_maps(
            &self.market,
            &self.actors.pops,
            &self.actors.firms,
        );
        for &id in &ids {
            let held = self.market.firms_held_by(id);
            let live = graph.pop_owns_live_firm(id)
                || held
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
    pub(crate) fn split_for_labor(&mut self) {
        let share = self.factuals.config.pop.labor_split_share;
        let wait = self.factuals.config.pop.labor_split_wait_days;
        let per_day = self.factuals.config.pop.labor_splits_per_day;
        let min_households = self.factuals.config.pop.split_min_households;
        if share == 0.0 {
            return;
        }
        let mut taken: HashMap<usize, u32> = HashMap::default();
        let mut full: HashSet<usize> = HashSet::default();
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
            self.market.record_event(crate::game::market::SimEvent::Split { parent: id, child: new_id });
            let named = &self.factuals.processes[&process];
            let step = self.factuals.config.pop.plan_step_share * worker.time_grant(&self.factuals);
            let time_per = named.work_time(&self.factuals);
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
        let from_hh = gone.demographics.household.count;
        let to_hh = into.demographics.household.count;
        into.demographics
            .household
            .absorb(&gone.demographics.household, from_hh);
        into.rescale();
        into.absorb_property(&mut gone);
        if let (Some(cap), Some(more)) = (into.population_cap.as_mut(), gone.population_cap) {
            *cap += more;
        }
        self.market.relations.merge_pop_reputation(id, target, from_hh, to_hh);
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

#[allow(dead_code)]
fn materials_offered(process: &crate::game::process::Process, market: &Market) -> bool {
    process.inputs.iter().filter(|input| {
        input.good != crate::game::good::TIME
            && !input.is_optional()
            && matches!(input.input_type, crate::game::process::InputType::Destroyed | crate::game::process::InputType::Consumed)
    }).all(|input| market.goods.get(&input.good).is_some_and(|row| row.offered > 0.0))
}


/// The capital a merchant founding costs a founder holding `funds`, or `None`
/// when it is not viable.
///
/// `base` is the founder's share of the basic-needs days the merchant is
/// seeded with. A founder that can fund the larger of that and the first
/// trade `batch` pays it, so the merchant can trade on its first day;
/// otherwise it pays `base` alone. Not viable on no cost, on funds short of the
/// cost, or on a `margin` no better than `min_margin`, the test a process
/// meets too.
fn merchant_cost(base: f64, batch: f64, funds: f64, margin: f64, min_margin: f64) -> Option<f64> {
    let target = base.max(batch);
    let cost = if funds + 1e-9 >= target { target } else { base };
    (cost > 0.0 && funds + 1e-9 >= cost && margin > min_margin).then_some(cost)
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

#[allow(dead_code)]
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

pub(crate) fn split_households(share: f64, count: f64, min: f64) -> Option<f64> {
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
pub(crate) fn add_line_chance(factuals: &Factuals, lines: usize, gap_ratio: f64) -> f64 {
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
pub(crate) fn give_owner_labor(owner: &mut Pop, factuals: &Factuals, process: usize, target: f64) {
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
    let time_per = labor.work_time(factuals);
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
/// firm's lines, see [`line_relation`], and 0 otherwise, plus the marginal
/// cost of the managerial work the line adds to the firm's overhead
/// at market prices, see [`crate::game::econ_module::marginal_cost`] (more
/// for an unrelated line, and 0 while the firm's owner buffer covers its demand). Its margin is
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
#[allow(dead_code)]
pub(crate) fn line_candidates(firm: &Firm, factuals: &Factuals, market: &Market) -> Vec<LineCandidate> {
    line_candidates_worked(firm, factuals, market, &HashSet::default(), &HashMap::default())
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
    let running: HashSet<usize> = firm.production_lines().map(|line| line.process).collect();
    let made = firm.produced_goods(factuals);
    let firm_lines: Vec<&Process> = firm
        .production_lines()
        .filter_map(|line| factuals.get_process(line.process))
        .collect();
    let mut own_use: HashMap<usize, f64> = HashMap::default();
    for line in firm.production_lines() {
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
        // The day's cost of managing the line: the flat unrelated-line cost,
        // plus the managerial work the firm's complexity would grow
        // by, which is more for an unrelated line, see
        // [`crate::game::econ_module::marginal_cost`].
        let managerial = crate::game::econ_module::marginal_cost(firm, process, target, factuals, market);
        let wage = if ties.is_none() { config.unrelated_line_cost } else { 0.0 } + managerial;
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
pub(crate) fn founding_margin(
    process: &Process, target: f64, market: &Market, factuals: &Factuals, wage: f64, floors: &HashMap<usize, f64>,
) -> f64 {
    line_margin(process, target, market, factuals, wage, &HashMap::default(), floors)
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
pub(crate) fn line_terms(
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
pub(crate) fn merge_target(pops: &HashMap<usize, Pop>, market: &Market, id: usize) -> Option<usize> {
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
pub(crate) fn largest_pop(pops: &HashMap<usize, Pop>, market: &Market, except: usize) -> Option<usize> {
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
pub(crate) fn take_listed<T>(all: &mut HashMap<usize, T>, listed: &HashSet<usize>) -> Vec<T> {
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
