use crate::game::util::HashMap;

use crate::game::{
    factuals::Factuals, firm::Firm, institution::Institution, market::Market, nation::Nation, par, pop::Pop,
    scalingfactor::ScalingFactor,
};

/// # Actors
///
/// Common storage for active game actors (pops, firms, institutions, and nations).
/// The market and other systems should hold membership ids / indexes, not
/// duplicate ownership of these entities.
#[derive(Debug)]
pub struct Actors {
    pub pops: HashMap<usize, Pop>,
    pub firms: HashMap<usize, Firm>,
    /// Live institutions, keyed by id. Each one's definition is in
    /// [`Factuals::institutions`].
    pub institutions: HashMap<usize, Institution>,
    /// Live nations (governments), keyed by id.
    pub nations: HashMap<usize, Nation>,
}

impl Actors {
    /// # New
    ///
    /// Empty pop, firm, institution, and nation maps.
    pub fn new() -> Self {
        Self {
            pops: HashMap::default(),
            firms: HashMap::default(),
            institutions: HashMap::default(),
            nations: HashMap::default(),
        }
    }

    /// # Pop
    ///
    /// The pop stored under `id`.
    ///
    /// Panics if that pop is missing.
    pub fn pop(&self, id: usize) -> &Pop {
        self.pops
            .get(&id)
            .unwrap_or_else(|| panic!("pop {id} is not in Actors"))
    }

    /// # Pop Mut
    ///
    /// Mutable access to the pop stored under `id`.
    ///
    /// Panics if that pop is missing.
    pub fn pop_mut(&mut self, id: usize) -> &mut Pop {
        self.pops
            .get_mut(&id)
            .unwrap_or_else(|| panic!("pop {id} is not in Actors"))
    }

    /// # Firm
    ///
    /// The firm stored under `id`.
    ///
    /// Panics if that firm is missing.
    pub fn firm(&self, id: usize) -> &Firm {
        self.firms
            .get(&id)
            .unwrap_or_else(|| panic!("firm {id} is not in Actors"))
    }

    /// # Firm Mut
    ///
    /// Mutable access to the firm stored under `id`.
    ///
    /// Panics if that firm is missing.
    pub fn firm_mut(&mut self, id: usize) -> &mut Firm {
        self.firms
            .get_mut(&id)
            .unwrap_or_else(|| panic!("firm {id} is not in Actors"))
    }

    /// # Institution
    ///
    /// The institution stored under `id`.
    ///
    /// Panics if that institution is missing.
    pub fn institution(&self, id: usize) -> &Institution {
        self.institutions
            .get(&id)
            .unwrap_or_else(|| panic!("institution {id} is not in Actors"))
    }

    /// # Institution Mut
    ///
    /// Mutable access to the institution stored under `id`.
    ///
    /// Panics if that institution is missing.
    pub fn institution_mut(&mut self, id: usize) -> &mut Institution {
        self.institutions
            .get_mut(&id)
            .unwrap_or_else(|| panic!("institution {id} is not in Actors"))
    }

    /// # Nation
    ///
    /// The nation stored under `id`.
    ///
    /// Panics if that nation is missing.
    pub fn nation(&self, id: usize) -> &Nation {
        self.nations
            .get(&id)
            .unwrap_or_else(|| panic!("nation {id} is not in Actors"))
    }

    /// # Nation Mut
    ///
    /// Mutable access to the nation stored under `id`.
    ///
    /// Panics if that nation is missing.
    pub fn nation_mut(&mut self, id: usize) -> &mut Nation {
        self.nations
            .get_mut(&id)
            .unwrap_or_else(|| panic!("nation {id} is not in Actors"))
    }

    /// # Day Start
    ///
    /// Gives each pop its morning goods and records them on the market.
    ///
    /// `market` is the market. `factuals` supplies `labor.time_per_labor`.
    /// Each pop gains good 0 at that rate per unit of household labor. The
    /// default is [`crate::game::config::TIME_PER_LABOR`]. A positive amount
    /// is recorded with [`Market::record_supply`]. A pop not listed on the
    /// market still receives the goods, and they are not recorded.
    pub fn start_day(&mut self, market: &mut Market, factuals: &Factuals) {
        let time_per_labor = factuals.config.labor.time_per_labor;
        let time_gen = [(0, ScalingFactor::Labor(time_per_labor))];
        for (pop_id, pop) in self.pops.iter_mut() {
            let added = pop.start_day(&time_gen);
            if !market.pops.contains(pop_id) {
                continue;
            }
            for (good_id, amount) in added {
                if amount > 0.0 {
                    market.record_supply(good_id, amount);
                }
            }
        }
    }

    /// # Record Keeping
    ///
    /// Closes the day for each pop and each firm.
    ///
    /// `factuals` supplies the world. Each pop runs [`Pop::record_keeping`]
    /// on a worker thread, see [`crate::game::par`]. Each firm then runs [`Firm::record_keeping`] on
    /// a worker thread, see [`crate::game::par`].
    pub fn record_keeping(&mut self, factuals: &Factuals) {
        let pops = &mut self.pops;
        par::for_each_mut(par::by_id(pops), |pop| pop.record_keeping());
        let firms = &mut self.firms;
        par::for_each_mut(par::by_id(firms), |firm| firm.record_keeping(factuals));
    }

    /// # Decay
    ///
    /// Decays each pop's goods and desires, and each firm's goods.
    ///
    /// `factuals` supplies the goods. Each pop runs [`Pop::decay_goods`] and
    /// [`Pop::decay_desires`] on a worker thread, see [`crate::game::par`]. Each firm runs
    /// [`Firm::decay_goods`] on a worker thread, see [`crate::game::par`].
    pub fn decay(&mut self, factuals: &Factuals) -> HashMap<usize, f64> {
        self.decay_priced(factuals, &|_| 1.0)
    }

    /// # Decay Priced
    ///
    /// [`Self::decay`] with `price` valuing a good, so a firm's storage cover
    /// goes to the stock with the most value at risk, see
    /// [`crate::game::storage`].
    pub fn decay_priced(&mut self, factuals: &Factuals, price: &(dyn Fn(usize) -> f64 + Sync)) -> HashMap<usize, f64> {
        let pops = &mut self.pops;
        let firms = &mut self.firms;
        par::for_each_mut(par::by_id(pops), |pop| {
            pop.decay_goods(factuals);
            pop.decay_desires();
        });
        par::for_each_mut(par::by_id(firms), |firm| firm.decay_goods_priced(factuals, price));
        let mut nation_ids: Vec<usize> = self.nations.keys().copied().collect();
        nation_ids.sort_unstable();
        let mut nation_decayed: HashMap<usize, f64> = HashMap::default();
        for id in nation_ids {
            if let Some(nation) = self.nations.get_mut(&id) {
                for (good, lost) in nation.decay_goods(factuals) {
                    *nation_decayed.entry(good).or_insert(0.0) += lost;
                }
            }
        }
        nation_decayed
    }

    /// # Planning
    ///
    /// Runs planning for each pop and firm.
    ///
    /// `factuals` supplies the world. `market` is the market. Each actor
    /// runs on a worker thread, see [`crate::game::par`]. A pop or firm listed on the market plans
    /// against it. One that is not listed plans with no market.
    pub fn planning(&mut self, factuals: &Factuals, market: &Market) {
        let pops = &mut self.pops;
        let firms = &mut self.firms;
        par::for_each_mut(par::by_id(pops), |pop| {
            if pop.controlled { return; }
            let read = market.pops.contains(&pop.id).then_some(market);
            pop.planning(factuals, read);
        });
        par::for_each_mut(par::by_id(firms), |firm| {
            let read = market.firms.contains(&firm.id).then_some(market);
            if firm.controlled {
                firm.write_controlled_auction_intent(factuals, read);
                return;
            }
            firm.planning(factuals, read);
        });
    }

    /// # Sentiments
    ///
    /// Runs sentiments for each pop.
    ///
    /// `market` is the market, and `untradeable` the goods wealth leaves
    /// out. Each pop runs on a worker thread, see [`crate::game::par`]. A pop
    /// listed on the market prices its wealth against it. The mood is
    /// updated first, then stored satisfaction is dropped.
    pub fn sentiments(&mut self, market: &Market, untradeable: &[usize]) {
        let pops = &mut self.pops;
        par::for_each_mut(par::by_id(pops), |pop| {
            let read = market.pops.contains(&pop.id).then_some(market);
            pop.update_sentiments(read, untradeable);
            pop.calculate_sol();
        });
    }
}
