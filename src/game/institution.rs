//! Institutions: organizations that are not strictly profit seeking. V1
//! has one kind, the church of a religion. See `docs/handoff/religion.md`.
//!
//! Every coin an institution takes or gives moves between it and a pop. No
//! institution mints or destroys coin.

use std::collections::{BTreeMap, HashMap};

use rand::seq::SliceRandom;
use rand::rngs::StdRng;
use rand::SeedableRng;

use serde::Deserialize;

use crate::game::factuals::Factuals;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::pop::Pop;

/// Coin at or under this many units counts as none, for the gift to the
/// poor in [`Institution::run_day`].
pub const NO_COIN: f64 = 1e-9;
/// Coin per household below which a pop is poor enough for the gift.
pub const POOR_LINE: f64 = 2.0;

/// # Institution Kind
///
/// What an institution is. V1 has only the church.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstitutionKind {
    /// The church or temple of a religion. Its believers tithe, the
    /// wealthy among them buy charity, and it hires priests to serve
    /// everyone. See [`Institution::run_day`].
    #[default]
    Church,
}

/// # Institution Data
///
/// The fixed definition of one institution, loaded with the religions, see
/// [`crate::game::religion::ReligionSet::load_from_toml`]. Its live state is
/// an [`Institution`] in [`crate::game::actors::Actors`].
///
/// Every number but `tithe_rate` is a first-pass default, kept here so the
/// data can tune it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct InstitutionData {
    /// The unique id. [`crate::game::actor::Actor::Institution`] names it.
    pub id: usize,
    /// The name of the institution.
    pub name: String,
    /// What the institution is.
    #[serde(default)]
    pub kind: InstitutionKind,
    /// The religion this institution is tied to. Its believers tithe to it.
    pub religion: usize,
    /// Share of a believer's coin paid each day as the tithe. No threshold:
    /// every believer pays, however little it holds. `0..=1`.
    #[serde(default = "default_tithe_rate")]
    pub tithe_rate: f64,
    /// The charity good believers buy from this institution, if it sells
    /// one.
    #[serde(default)]
    pub charity_good: Option<usize>,
    /// Coin per unit of charity. Fixed on the institution, not the good.
    /// Flat for now; may later track the price of a day's needs. Finite and `> 0`.
    #[serde(default = "default_one")]
    pub charity_price: f64,
    /// Coin per household a believer keeps before it buys charity. Only
    /// coin above this line is spent on it. Finite and `>= 0`.
    #[serde(default = "default_charity_wealth")]
    pub charity_wealth_per_household: f64,
    /// Processes this institution may run. Each must carry
    /// [`crate::game::process::ProcessTag::Institution`]. Empty means the
    /// church uses its built-in services rate.
    #[serde(default)]
    pub processes: Vec<usize>,
    /// Pluggable pieces. Charity, services, and research live here when
    /// present; their prices are on the module. A host with none of them
    /// falls back to the flat fields below.
    #[serde(default)]
    pub modules: Vec<crate::game::module::Module>,
    /// The religious services good this institution gives away, if any.
    #[serde(default)]
    pub services_good: Option<usize>,
    /// Coin per unit of services. Fixed on the institution, not the good.
    /// `0` gives them free. Finite and `>= 0`.
    #[serde(default)]
    pub services_price: f64,
    /// Units of services the institution aims to make each day per
    /// believer household. Finite and `>= 0`.
    #[serde(default = "default_one")]
    pub services_per_household: f64,
    /// Units of services one unit of priest time makes. Finite and `> 0`.
    #[serde(default = "default_one")]
    pub services_per_time: f64,
    /// Priest time the institution's own running needs each day per
    /// believer household. Finite and `>= 0`.
    #[serde(default = "default_bureaucracy")]
    pub bureaucracy_time_per_household: f64,
    /// Share of the institution's coin it may give to the poor in a day.
    /// `0..=1`.
    #[serde(default = "default_poor_share")]
    pub poor_share: f64,
    /// Coin given each day to each household of a poor pop.
    /// Flat for now; may later track the price of a day's needs. Finite and `>= 0`.
    #[serde(default = "default_one")]
    pub poor_gift_per_household: f64,
    /// Coin per believer household the institution keeps in reserve. Above
    /// it, the festival pays out. Flat for now; may later track the price
    /// of a day's needs. Finite and `>= 0`.
    #[serde(default = "default_festival_reserve")]
    pub festival_reserve_per_household: f64,
    /// A research good named by the institution. The church's research goes
    /// to the market as experience, so its day does not read this.
    #[serde(default)]
    pub research_good: Option<usize>,
    /// Experience on the market's tech one unit of priest time makes on the
    /// side.
    /// Finite and `>= 0`. `0` makes none.
    #[serde(default = "default_research_per_time")]
    pub research_per_time: f64,
}

/// Default [`InstitutionData::tithe_rate`]: 10% of a believer's coin.
pub const TITHE_RATE: f64 = 0.1;
/// Default [`InstitutionData::charity_wealth_per_household`].
pub const CHARITY_WEALTH_PER_HOUSEHOLD: f64 = 10.0;
/// Default [`InstitutionData::bureaucracy_time_per_household`].
pub const BUREAUCRACY_TIME_PER_HOUSEHOLD: f64 = 0.1;
/// Default [`InstitutionData::poor_share`].
pub const POOR_SHARE: f64 = 0.5;
/// Default [`InstitutionData::festival_reserve_per_household`].
pub const FESTIVAL_RESERVE_PER_HOUSEHOLD: f64 = 10.0;
/// Default [`InstitutionData::research_per_time`].
pub const RESEARCH_PER_TIME: f64 = 0.05;

/// # Default Tithe Rate
///
/// Serde default. Returns [`TITHE_RATE`].
fn default_tithe_rate() -> f64 {
    TITHE_RATE
}

/// # Default One
///
/// Serde default for a price, a rate, or a gift of 1. Returns 1.
fn default_one() -> f64 {
    1.0
}

/// # Default Charity Wealth
///
/// Serde default. Returns [`CHARITY_WEALTH_PER_HOUSEHOLD`].
fn default_charity_wealth() -> f64 {
    CHARITY_WEALTH_PER_HOUSEHOLD
}

/// # Default Bureaucracy
///
/// Serde default. Returns [`BUREAUCRACY_TIME_PER_HOUSEHOLD`].
fn default_bureaucracy() -> f64 {
    BUREAUCRACY_TIME_PER_HOUSEHOLD
}

/// # Default Poor Share
///
/// Serde default. Returns [`POOR_SHARE`].
fn default_poor_share() -> f64 {
    POOR_SHARE
}

/// # Default Festival Reserve
///
/// Serde default. Returns [`FESTIVAL_RESERVE_PER_HOUSEHOLD`].
fn default_festival_reserve() -> f64 {
    FESTIVAL_RESERVE_PER_HOUSEHOLD
}

/// # Default Research Per Time
///
/// Serde default. Returns [`RESEARCH_PER_TIME`].
fn default_research_per_time() -> f64 {
    RESEARCH_PER_TIME
}

impl InstitutionData {
    /// # Church
    ///
    /// A church of `religion` with this id and name, and every default.
    /// It sells no charity and gives no services until those goods are set.
    pub fn church(id: usize, name: impl Into<String>, religion: usize) -> Self {
        Self {
            id,
            name: name.into(),
            kind: InstitutionKind::Church,
            religion,
            tithe_rate: TITHE_RATE,
            charity_good: None,
            charity_price: 1.0,
            charity_wealth_per_household: CHARITY_WEALTH_PER_HOUSEHOLD,
            processes: Vec::new(),
            modules: Vec::new(),
            services_good: None,
            services_price: 0.0,
            services_per_household: 1.0,
            services_per_time: 1.0,
            bureaucracy_time_per_household: BUREAUCRACY_TIME_PER_HOUSEHOLD,
            poor_share: POOR_SHARE,
            poor_gift_per_household: 1.0,
            festival_reserve_per_household: FESTIVAL_RESERVE_PER_HOUSEHOLD,
            research_good: None,
            research_per_time: RESEARCH_PER_TIME,
        }
    }

    /// # Check
    ///
    /// Checks each number against the bound on its field. Returns the first
    /// problem as a message, or `Ok`.
    pub fn check(&self) -> Result<(), String> {
        let id = self.id;
        let share = |name: &str, value: f64| {
            if value.is_finite() && (0.0..=1.0).contains(&value) {
                Ok(())
            } else {
                Err(format!("institution {id} needs {name} in 0..=1, got {value}"))
            }
        };
        let at_least_0 = |name: &str, value: f64| {
            if value.is_finite() && value >= 0.0 {
                Ok(())
            } else {
                Err(format!("institution {id} needs a finite {name} >= 0, got {value}"))
            }
        };
        let above_0 = |name: &str, value: f64| {
            if value.is_finite() && value > 0.0 {
                Ok(())
            } else {
                Err(format!("institution {id} needs a finite {name} > 0, got {value}"))
            }
        };
        share("tithe_rate", self.tithe_rate)?;
        share("poor_share", self.poor_share)?;
        above_0("charity_price", self.charity_price)?;
        above_0("services_per_time", self.services_per_time)?;
        at_least_0("charity_wealth_per_household", self.charity_wealth_per_household)?;
        at_least_0("services_per_household", self.services_per_household)?;
        at_least_0("bureaucracy_time_per_household", self.bureaucracy_time_per_household)?;
        at_least_0("poor_gift_per_household", self.poor_gift_per_household)?;
        at_least_0("festival_reserve_per_household", self.festival_reserve_per_household)?;
        at_least_0("research_per_time", self.research_per_time)?;
        Ok(())
    }

    /// # Goods
    ///
    /// The goods this institution names: charity, services, and research,
    /// each when set. Returns them in that order.
    pub fn goods(&self) -> Vec<usize> {
        [self.charity_good, self.services_good, self.research_good].into_iter().flatten().collect()
    }
}

/// # Institution Day
///
/// What one institution did on its last day, see [`Institution::run_day`].
/// Coin amounts are in the market's principal currency.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InstitutionDay {
    /// Believer households counted today.
    pub believer_households: f64,
    /// Coin taken as tithe.
    pub tithe: f64,
    /// Units of charity sold.
    pub charity_sold: f64,
    /// Coin paid for that charity.
    pub charity_income: f64,
    /// Priest time hired, by pop id.
    pub priests: BTreeMap<usize, f64>,
    /// Coin paid to priests.
    pub wages: f64,
    /// Units of services made and given away.
    pub services: f64,
    /// Units of research made, put on the market's tech as experience.
    pub research: f64,
    /// Coin given to pops that held none.
    pub poor_gifts: f64,
    /// Coin given out in a festival.
    pub festival: f64,
}

impl InstitutionDay {
    /// # Priest Time
    ///
    /// Priest time hired today, summed over pops. Returns that sum.
    pub fn priest_time(&self) -> f64 {
        self.priests.values().sum()
    }

    /// # Coin Moved
    ///
    /// Coin that changed hands today: tithe, charity, wages, gifts, and
    /// festival. Each is a transfer. Returns that sum.
    pub fn coin_moved(&self) -> f64 {
        self.tithe + self.charity_income + self.wages + self.poor_gifts + self.festival
    }
}

/// # Institution
///
/// The live state of one institution. Its fixed definition is the
/// [`InstitutionData`] with the same id in [`Factuals::institutions`].
#[derive(Debug, Clone, Default)]
pub struct Institution {
    /// The id, shared with its [`InstitutionData`].
    pub id: usize,
    /// Goods held, by good id. Coin is held here too.
    property: BTreeMap<usize, f64>,
    /// What it did on its last day.
    pub last_day: InstitutionDay,
    /// Nation this institution is joined to, if any.
    pub nation_id: Option<usize>,
}


/// Something that can hold coin and move it.
///
/// Implemented for pops, firms, institutions, and nations so a transfer
/// can run between any pair of actors.
pub trait CoinHolder {
    /// Units of `good` held.
    fn coin_holding(&self, good: usize) -> f64;
    /// Removes up to `amount` of `good`. Returns the units removed.
    fn coin_pay(&mut self, good: usize, amount: f64) -> f64;
    /// Adds `amount` of `good`.
    fn coin_receive(&mut self, good: usize, amount: f64);
}

impl CoinHolder for Pop {
    fn coin_holding(&self, good: usize) -> f64 {
        self.holding(good)
    }
    fn coin_pay(&mut self, good: usize, amount: f64) -> f64 {
        self.pay_up_to(good, amount)
    }
    fn coin_receive(&mut self, good: usize, amount: f64) {
        self.receive_payment(good, amount);
    }
}

impl CoinHolder for Institution {
    fn coin_holding(&self, good: usize) -> f64 {
        self.holding(good)
    }
    fn coin_pay(&mut self, good: usize, amount: f64) -> f64 {
        self.pay_out(good, amount)
    }
    fn coin_receive(&mut self, good: usize, amount: f64) {
        self.receive(good, amount);
    }
}

impl CoinHolder for crate::game::firm::Firm {
    fn coin_holding(&self, good: usize) -> f64 {
        self.holding(good)
    }
    fn coin_pay(&mut self, good: usize, amount: f64) -> f64 {
        self.release_good(good, amount)
    }
    fn coin_receive(&mut self, good: usize, amount: f64) {
        self.receive_good(good, amount);
    }
}

impl CoinHolder for crate::game::nation::Nation {
    fn coin_holding(&self, good: usize) -> f64 {
        self.holding(good)
    }
    fn coin_pay(&mut self, good: usize, amount: f64) -> f64 {
        self.pay_out(good, amount)
    }
    fn coin_receive(&mut self, good: usize, amount: f64) {
        self.receive(good, amount);
    }
}



/// # Transfer Coin
///
/// Moves up to `amount` of `coin` from `from` to `to`.
///
/// Both sides are any [`CoinHolder`]. Returns the units that actually moved.
pub fn transfer_coin(from: &mut impl CoinHolder, to: &mut impl CoinHolder, coin: usize, amount: f64) -> f64 {
    let paid = from.coin_pay(coin, amount.max(0.0));
    if paid > 0.0 {
        to.coin_receive(coin, paid);
    }
    paid
}

/// # Tithe
///
/// Takes `rate` of `from`'s holding of `coin` and moves it to `to`.
///
/// `rate` is `0..=1`. Works for any [`CoinHolder`], so a pop, firm, or
/// nation can be taxed later with the same call. Returns the units moved.
pub fn tithe(from: &mut impl CoinHolder, to: &mut impl CoinHolder, coin: usize, rate: f64) -> f64 {
    let due = rate.clamp(0.0, 1.0) * from.coin_holding(coin);
    transfer_coin(from, to, coin, due)
}

/// # Sell
///
/// Sells up to `units` of `good` to `buyer` at `price` per unit.
///
/// The good is created for the buyer; the seller does not hold it. Coin
/// moves from the buyer to the seller through [`transfer_coin`]. Returns
/// the units bought.
pub fn sell(
    buyer: &mut impl CoinHolder,
    seller: &mut impl CoinHolder,
    coin: usize,
    good: usize,
    price: f64,
    units: f64,
) -> f64 {
    if price <= 0.0 || units <= 0.0 {
        return 0.0;
    }
    let paid = transfer_coin(buyer, seller, coin, units * price);
    let bought = paid / price;
    if bought > 0.0 {
        buyer.coin_receive(good, bought);
    }
    bought
}

/// # Move Coin
///
/// Moves coin between one actor and a set of actors of one kind.
///
/// Both sides are any [`CoinHolder`]. `multi` is the map of the many
/// side (pops, firms, institutions, or nations). `candidates` are ids
/// already listed, in ascending order. `filter` and `amount_of` select
/// and size that side; they see the concrete actor. `from_multi` is true
/// when the many side pays the single side (a tithe or tax) and false
/// when the single side pays the many side (a gift or charity).
/// `budget_share` is the most of the paying side's coin that may move,
/// `0..=1`. `keep` is an absolute floor the single side retains when it
/// is paying; the budget is the lesser of the share and the coin above
/// that floor. `all_or_nothing` pays nothing when the full amount does
/// not fit, otherwise the amounts are scaled down together. `on_paid`
/// runs on each actor that actually moves coin, after the move. Returns
/// the total coin moved.
fn move_coin<T: CoinHolder>(
    single: &mut impl CoinHolder,
    multi: &mut HashMap<usize, T>,
    coin: usize,
    candidates: &[usize],
    filter: impl Fn(&T) -> bool,
    amount_of: impl Fn(&T) -> f64,
    from_multi: bool,
    budget_share: f64,
    keep: f64,
    all_or_nothing: bool,
    mut on_paid: impl FnMut(&mut T),
) -> f64 {
    let selected: Vec<(usize, f64)> = candidates
        .iter()
        .filter_map(|&id| {
            let actor = multi.get(&id)?;
            if !filter(actor) {
                return None;
            }
            let want = amount_of(actor).max(0.0);
            if want <= 0.0 {
                return None;
            }
            Some((id, want))
        })
        .collect();
    if selected.is_empty() {
        return 0.0;
    }
    let wanted: f64 = selected.iter().map(|&(_, want)| want).sum();
    let budget = if from_multi {
        // Each actor pays from its own holding; the budget is applied per
        // actor by coin_pay, so the share here is 1.
        f64::INFINITY
    } else {
        let share = single.coin_holding(coin) * budget_share.clamp(0.0, 1.0);
        let above = (single.coin_holding(coin) - keep.max(0.0)).max(0.0);
        share.min(above)
    };
    if wanted <= 0.0 || budget <= 0.0 {
        return 0.0;
    }
    if all_or_nothing && budget < wanted {
        return 0.0;
    }
    let scale = if from_multi { 1.0 } else { (budget / wanted).min(1.0) };
    let mut moved = 0.0;
    for (id, want) in selected {
        let amount = want * scale;
        if amount <= 0.0 {
            continue;
        }
        let actor = multi.get_mut(&id).expect("listed actor");
        let paid = if from_multi {
            transfer_coin(actor, single, coin, amount)
        } else {
            transfer_coin(single, actor, coin, amount)
        };
        if paid > 0.0 {
            on_paid(actor);
            moved += paid;
        }
    }
    moved
}


impl Institution {
    /// # New
    ///
    /// An institution with this id, holding nothing.
    pub fn new(id: usize) -> Self {
        Self { id, property: BTreeMap::new(), last_day: InstitutionDay::default(), nation_id: None }
    }

    /// # Holding
    ///
    /// Units of `good` held. A good never held is 0. Returns that amount.
    pub fn holding(&self, good: usize) -> f64 {
        self.property.get(&good).copied().unwrap_or(0.0)
    }

    /// Goods held, as (good id, quantity).
    pub fn holdings(&self) -> Vec<(usize, f64)> {
        self.property.iter().map(|(&g, &q)| (g, q)).collect()
    }

    /// # Receive
    ///
    /// Adds `units` of `good`. `units` is finite and `>= 0`.
    pub fn receive(&mut self, good: usize, units: f64) {
        debug_assert!(units.is_finite() && units >= 0.0);
        if units > 0.0 {
            *self.property.entry(good).or_insert(0.0) += units;
        }
    }

    /// # Pay Out
    ///
    /// Removes up to `units` of `good`. Returns the units removed, which is
    /// no more than the units held.
    pub fn pay_out(&mut self, good: usize, units: f64) -> f64 {
        debug_assert!(units.is_finite() && units >= 0.0);
        let Some(held) = self.property.get_mut(&good) else {
            return 0.0;
        };
        let take = units.min(*held).max(0.0);
        *held -= take;
        take
    }


    /// # Run Day
    ///
    /// Runs one day of a church, in this order.
    ///
    /// 1. **Tithe.** Each believer pays [`InstitutionData::tithe_rate`] of the
    ///    coin it holds, savings included, see [`Pop::holding`] and [`Pop::pay_up_to`]. There is no
    ///    threshold, so a poor believer pays too.
    /// 2. **Charity.** A believer with more coin per household than
    ///    [`InstitutionData::charity_wealth_per_household`] buys charity at
    ///    the fixed price, up to one level of its charity desires less the
    ///    charity it holds, paid only from coin above that line.
    /// 3. **Priests.** The church needs enough priest time to make
    ///    [`InstitutionData::services_per_household`] services per believer
    ///    household, plus its bureaucracy time. It hires that from believers'
    ///    unreserved time, each giving the same share of its spare time, and
    ///    pays each the market price of time, as far as its coin covers.
    /// 4. **Services.** The services share of the hired time makes services,
    ///    given free to every listed pop by households.
    /// 5. **Research.** The hired time also makes a little research,
    ///    recorded on [`InstitutionDay::research`]. It goes to the market's
    ///    tech as unfocused experience, see
    ///    [`crate::playstate::PlayState::institutions_day`] and
    ///    [`crate::game::techtree::TechTree::learn_unfocused`]. No research
    ///    good is made or handed to a firm.
    /// 6. **The poor.** Listed pops under [`POOR_LINE`] coin per household
    ///    are drawn at random. Each gets [`InstitutionData::poor_gift_per_household`]
    ///    per household, from at most [`InstitutionData::poor_share`] of the
    ///    church's coin. A gift that does not fit is skipped.
    /// 7. **Festival.** Once the church holds 10 coin per recipient household
    ///    above [`InstitutionData::festival_reserve_per_household`] times believer
    ///    households, it pays 10 per household to every listed pop and keeps the reserve.
    ///
    /// Coin left after that stays as the church's reserve. Pops go in
    /// ascending id order. `pops` holds the actors; only ids listed on
    /// `market` take part. A market with no principal
    /// currency runs nothing. The day is stored on [`Self::last_day`] and
    /// returned.
    pub fn run_day(
        &mut self,
        data: &InstitutionData,
        pops: &mut HashMap<usize, Pop>,
        market: &Market,
        factuals: &Factuals,
    ) -> InstitutionDay {
        let mut day = InstitutionDay::default();
        let Some(coin) = market.principal() else {
            self.last_day = day;
            return self.last_day.clone();
        };
        let mut listed: Vec<usize> = market.pops.iter().copied().filter(|id| pops.contains_key(id)).collect();
        listed.sort_unstable();
        let believers: Vec<usize> = listed
            .iter()
            .copied()
            .filter(|id| {
                let pop = &pops[id];
                pop.demographics.religion == data.religion && pop.demographics.household.count > 0.0
            })
            .collect();
        day.believer_households = believers.iter().map(|id| pops[id].demographics.household.count).sum();

        // 1. Tithe from every believer.
        for id in &believers {
            let pop = pops.get_mut(id).expect("listed believer");
            day.tithe += tithe(pop, self, coin, data.tithe_rate);
        }

        // One day's basic needs, averaged over the listed pops. A unit
        // price multiplies its amount by this.
        let days_needs = {
            let costs: Vec<f64> = listed.iter().map(|&id| pops[&id].day_savings(market)).filter(|c| *c > 0.0).collect();
            if costs.is_empty() { 0.0 } else { costs.iter().sum::<f64>() / costs.len() as f64 }
        };

        // 2. Produce. A Produce module makes any good. No price means free.
        // A number is static. A unit price is its amount times the unit.
        let produce_mod = data.modules.iter().find_map(|module| module.produce());
        let produce_on = produce_mod.is_some() || data.charity_good.is_some();
        if produce_on {
            let (good, price, line_per) = match produce_mod {
                Some((good, price, line)) => (good, price.and_then(|p| p.resolve(days_needs)), line),
                None => (
                    data.charity_good.unwrap(),
                    Some(data.charity_price).filter(|p| *p > 0.0),
                    data.charity_wealth_per_household,
                ),
            };
            for id in &believers {
                let pop = pops.get_mut(id).expect("listed believer");
                let need = (pop.desire_level_for(good) - pop.holding(good)).max(0.0);
                if need <= 0.0 {
                    continue;
                }
                if let Some(price) = price {
                    let line = line_per * pop.demographics.household.count;
                    let spare = pop.holding(coin) - line;
                    if spare <= 0.0 {
                        continue;
                    }
                    let units = need.min(spare / price);
                    if units <= 0.0 {
                        continue;
                    }
                    let bought = sell(pop, self, coin, good, price, units);
                    day.charity_income += bought * price;
                    day.charity_sold += bought;
                } else {
                    pop.receive_payment(good, need);
                    day.charity_sold += need;
                }
            }
        }

        // 3. Priests: the time the services and the bureaucracy need.
        // A Services module attaches a process. Its outputs carry prices.
        // The flat fields are the fallback when no module is present.
        let services_mod = data.modules.iter().find_map(|module| module.services());
        let named_process = services_mod.map(|(process, ..)| process).or_else(|| data.processes.first().copied());
        let services_process = named_process
            .and_then(|id| factuals.processes.get(&id))
            .filter(|process| process.is_institution());
        let services_good = services_process
            .and_then(|process| process.outputs.first().map(|output| output.good))
            .or(data.services_good);
        let services_per_household = services_mod.map(|(.., per)| per).unwrap_or(data.services_per_household);
        let services_per_time = services_process
            .and_then(|process| process.outputs.first().map(|output| output.amount))
            .unwrap_or(data.services_per_time);
        let service_time = if services_good.is_some() && services_per_time.is_finite() && services_per_time > 0.0 {
            services_per_household * day.believer_households / services_per_time
        } else {
            0.0
        };
        let bureau_time = data.bureaucracy_time_per_household * day.believer_households;
        let need_time = service_time + bureau_time;
        let wage = market.price(TIME);
        let wage = if wage.is_finite() && wage > 0.0 { wage } else { 0.0 };
        let affordable = if wage > 0.0 { self.holding(coin) / wage } else { f64::INFINITY };
        let target = need_time.min(affordable);
        let spare_time: f64 = believers.iter().map(|id| pops[id].spare(TIME)).sum();
        if target > 0.0 && spare_time > 0.0 {
            let share = (target / spare_time).min(1.0);
            for id in &believers {
                let pop = pops.get_mut(id).expect("listed believer");
                let want = pop.spare(TIME) * share;
                if want <= 0.0 {
                    continue;
                }
                let worked = pop.pay_up_to(TIME, want);
                let pay = self.pay_out(coin, worked * wage);
                pop.receive_payment(coin, pay);
                day.wages += pay;
                day.priests.insert(*id, worked);
            }
        }
        let hired = day.priest_time();

        // 4. Services. When a Services process is attached, distribute every
        // output according to its PricedOutput row (free when absent or None,
        // sold at resolved price when priced). Otherwise fall back to the
        // flat services_good distributed free.
        if need_time > 0.0 && service_time > 0.0 && services_per_time.is_finite() && services_per_time > 0.0 {
            let runs = hired * (service_time / need_time);
            let households: f64 = listed.iter().map(|id| pops[id].demographics.household.count.max(0.0)).sum();
            if runs > 0.0 && households > 0.0 {
                if let Some(process) = services_process {
                    let priced_outputs = services_mod.map(|(_, outputs, _)| outputs).unwrap_or(&[]);
                    for output in &process.outputs {
                        let made = runs * output.amount;
                        if made <= 0.0 {
                            continue;
                        }
                        let price = priced_outputs
                            .iter()
                            .find(|row| row.good == output.good)
                            .and_then(|row| row.price.as_ref())
                            .and_then(|p| p.resolve(days_needs));
                        if let Some(price) = price {
                            let mut sold_units = 0.0;
                            for id in &listed {
                                let pop = pops.get_mut(id).expect("listed pop");
                                let part = made * pop.demographics.household.count.max(0.0) / households;
                                if part <= 0.0 {
                                    continue;
                                }
                                let bought = sell(pop, self, coin, output.good, price, part);
                                day.charity_income += bought * price;
                                sold_units += bought;
                            }
                            day.services += sold_units;
                        } else {
                            for id in &listed {
                                let pop = pops.get_mut(id).expect("listed pop");
                                let part = made * pop.demographics.household.count.max(0.0) / households;
                                pop.receive_payment(output.good, part);
                            }
                            day.services += made;
                        }
                    }
                } else if let Some(services) = services_good {
                    let made = runs * services_per_time;
                    if made > 0.0 {
                        for id in &listed {
                            let pop = pops.get_mut(id).expect("listed pop");
                            let part = made * pop.demographics.household.count.max(0.0) / households;
                            pop.receive_payment(services, part);
                        }
                        day.services = made;
                    }
                }
            }
        }

        // 5. Research for the market. The amount is recorded here and put on
        // the market's tech as unfocused experience by
        // [`crate::playstate::PlayState::institutions_day`]. No research good
        // is made or handed to a firm.
        let research_per_time = data
            .modules
            .iter()
            .find_map(|module| module.research())
            .unwrap_or(data.research_per_time);
        day.research = crate::game::research::from_time(hired, research_per_time);

        // 6. A gift to poor pops. Eligible pops hold under POOR_LINE coin
        // per household. Recipients are drawn at random from market.day_seed
        // and taken in that order until the budget is full. Each gets
        // poor_gift_per_household per household. The budget is poor_share of
        // the church's coin; a gift that does not fit is skipped.
        let budget = self.holding(coin) * data.poor_share;
        let mut eligible: Vec<(usize, f64)> = listed
            .iter()
            .filter_map(|&id| {
                let pop = pops.get(&id)?;
                let count = pop.demographics.household.count;
                if count <= 0.0 {
                    return None;
                }
                if pop.holding(coin) / count >= POOR_LINE {
                    return None;
                }
                let want = data.poor_gift_per_household * count;
                if want <= 0.0 {
                    return None;
                }
                Some((id, want))
            })
            .collect();
        let mut rng = StdRng::seed_from_u64(market.day_seed);
        eligible.shuffle(&mut rng);
        let mut chosen: Vec<usize> = Vec::new();
        let mut spent = 0.0;
        for (id, want) in eligible {
            if spent + want > budget {
                continue;
            }
            chosen.push(id);
            spent += want;
        }
        day.poor_gifts = move_coin(
            self,
            pops,
            coin,
            &chosen,
            |_| true,
            |pop| data.poor_gift_per_household * pop.demographics.household.count,
            false,
            1.0,
            0.0,
            true,
            |pop| {
                // Double attraction pull toward this church's religion on the next reconsider.
                pop.charity_pull = Some(data.religion);
            },
        );

        // A nation-joined institution grants government pull broadly across
        // every listed pop, not only poor-gift recipients.
        if self.nation_id.is_some() {
            for id in &listed {
                if let Some(pop) = pops.get_mut(id) {
                    pop.government_pull = Some(data.religion);
                }
            }
        }

        // 7. A festival (anti-pooling release). Uses the Festival module when
        // loaded; otherwise falls back to the flat `festival_reserve_per_household`
        // at 10 coin per recipient household so default churches do not pool
        // tithe coin indefinitely.
        let festival = data
            .modules
            .iter()
            .find_map(|module| module.festival())
            .or_else(|| {
                (data.festival_reserve_per_household.is_finite() && data.festival_reserve_per_household >= 0.0)
                    .then_some((data.festival_reserve_per_household, 10.0))
            });
        if let Some((reserve_per, per)) = festival {
            let reserve = reserve_per * day.believer_households;
            day.festival = move_coin(
                self,
                pops,
                coin,
                &listed,
                |pop| pop.demographics.household.count > 0.0,
                |pop| per * pop.demographics.household.count,
                false,
                1.0,
                reserve,
                true,
                |_| {},
            );
        }

        self.last_day = day;
        self.last_day.clone()
    }
}

#[cfg(test)]
mod church_should {
    use std::collections::HashMap;

    use super::{Institution, InstitutionData};
    use crate::game::desire::DemoDesire;
    use crate::game::desire::{DesireTarget, DesireTargetType};
    use crate::game::factuals::Factuals;
    use crate::game::good::TIME;
    use crate::game::household::Household;
    use crate::game::market::Market;
    use crate::game::pop::Pop;
    use crate::game::pop_property::PopPRow;
    use crate::game::religion::Religion;

    const COIN: usize = 45;
    const CHARITY: usize = 108;
    const SERVICES: usize = 109;
    const FAITH: usize = 1;

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    /// A church that only tithes: no charity, services, bureaucracy,
    /// research, gifts, or festival.
    fn tithe_only() -> InstitutionData {
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.bureaucracy_time_per_household = 0.0;
        data.research_per_time = 0.0;
        data.poor_gift_per_household = 0.0;
        data.festival_reserve_per_household = 1e12;
        data
    }

    fn pop(id: usize, religion: usize, households: f64, coin: f64) -> Pop {
        let mut pop = Pop::new(id);
        pop.demographics.household = Household::with_count(households);
        pop.demographics.religion = religion;
        if coin > 0.0 {
            pop.property.insert(COIN, PopPRow::new(coin));
        }
        pop
    }

    fn market(ids: &[usize]) -> Market {
        let mut market = Market::new(1);
        market.currencies.push(COIN);
        for &id in ids {
            market.pops.insert(id);
        }
        market
    }

    fn pops(list: Vec<Pop>) -> HashMap<usize, Pop> {
        list.into_iter().map(|pop| (pop.id, pop)).collect()
    }

    fn total_coin(pops: &HashMap<usize, Pop>, church: &Institution) -> f64 {
        pops.values().map(|pop| pop.holding(COIN)).sum::<f64>() + church.holding(COIN)
    }

    #[test]
    fn take_ten_percent_of_every_believer_s_coin() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 50.0), pop(2, FAITH, 5.0, 8.0)]);
        let market = market(&[1, 2]);
        let mut church = Institution::new(1);
        let day = church.run_day(&tithe_only(), &mut pops, &market, &Factuals::new());
        near(pops[&1].holding(COIN), 45.0);
        near(pops[&2].holding(COIN), 7.2);
        near(day.tithe, 5.8);
        near(church.holding(COIN), 5.8);
        near(total_coin(&pops, &church), 58.0);
    }

    #[test]
    fn leave_a_pop_of_another_religion_alone() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 50.0), pop(2, 0, 5.0, 8.0)]);
        let market = market(&[1, 2]);
        let mut church = Institution::new(1);
        church.run_day(&tithe_only(), &mut pops, &market, &Factuals::new());
        near(pops[&2].holding(COIN), 8.0);
    }

    #[test]
    fn sell_charity_to_a_wealthy_believer() {
        let mut buyer = pop(1, FAITH, 2.0, 30.0);
        buyer.desires[2].push(crate::game::desire::Desire {
            source: crate::game::demographic_source::DemographicSource::Religion(FAITH),
            demo_desire_id: 1,
            priority: 0,
            target: vec![crate::game::desire::DesireTarget::new(CHARITY, crate::game::desire::DesireTargetType::Consume, 1.0)],
            amount: 1.0,
            satisfaction: 0.0,
            last_fill: vec![],
            category: None,
            effect: vec![],
            scalar: crate::game::scalingfactor::ScalingFactor::Household(1.0),
            decay: 0.0,
            tier: 2,
        });
        let mut pops = pops(vec![buyer]);
        let market = market(&[1]);
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.charity_good = Some(CHARITY);
        data.bureaucracy_time_per_household = 0.0;
        data.research_per_time = 0.0;
        data.poor_gift_per_household = 0.0;
        data.festival_reserve_per_household = 1e12;
        let mut church = Institution::new(1);
        let day = church.run_day(&data, &mut pops, &market, &Factuals::new());
        near(day.charity_sold, 1.0);
        near(day.charity_income, 1.0);
        near(pops[&1].holding(CHARITY), 1.0);
        near(pops[&1].holding(COIN), 26.0);
    }

    #[test]
    fn hire_priests_and_give_services() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 100.0)]);
        pops.get_mut(&1).unwrap().property.insert(TIME, PopPRow::new(20.0));
        let market = market(&[1]);
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.services_good = Some(SERVICES);
        data.bureaucracy_time_per_household = 0.0;
        data.research_per_time = 0.0;
        data.poor_gift_per_household = 0.0;
        data.festival_reserve_per_household = 1e12;
        let mut church = Institution::new(1);
        let day = church.run_day(&data, &mut pops, &market, &Factuals::new());
        near(day.priest_time(), 10.0);
        near(day.services, 10.0);
        near(pops[&1].holding(SERVICES), 10.0);
    }

    #[test]
    fn give_a_gift_to_pops_under_two_coin_per_household() {
        // Pop 1: 0/4 = 0, under the line. Pop 2: 1/2 = 0.5, under. Pop 3: 20/2 = 10, over.
        let mut pops = pops(vec![pop(1, FAITH, 4.0, 0.0), pop(2, 0, 2.0, 1.0), pop(3, FAITH, 2.0, 20.0)]);
        let market = market(&[1, 2, 3]);
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.tithe_rate = 0.0;
        let mut church = Institution::new(1);
        church.receive(COIN, 100.0);
        let day = church.run_day(&data, &mut pops, &market, &Factuals::new());
        near(day.poor_gifts, 6.0);
        near(pops[&1].holding(COIN), 4.0);
        near(pops[&2].holding(COIN), 3.0);
        near(pops[&3].holding(COIN), 20.0);
    }

    #[test]
    fn throw_a_festival_once_ten_above_reserve() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 0.0), pop(2, FAITH, 10.0, 100.0)]);
        let market = market(&[1, 2]);
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.poor_gift_per_household = 0.0;
        data.tithe_rate = 0.0;
        data.modules.push(crate::game::module::Module::Festival { reserve_per_household: 10.0, per_household: 10.0 });
        let mut church = Institution::new(1);
        // 20 households, reserve 200, festival needs 200 above that.
        church.receive(COIN, 400.0);
        let day = church.run_day(&data, &mut pops, &market, &Factuals::new());
        near(day.festival, 200.0);
        near(church.holding(COIN), 200.0);
        near(pops[&1].holding(COIN), 100.0);
        near(pops[&2].holding(COIN), 200.0);
    }

    #[test]
    fn hold_the_reserve_when_the_festival_is_short() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 0.0), pop(2, FAITH, 10.0, 100.0)]);
        let market = market(&[1, 2]);
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.poor_gift_per_household = 0.0;
        data.tithe_rate = 0.0;
        data.modules.push(crate::game::module::Module::Festival { reserve_per_household: 10.0, per_household: 10.0 });
        let mut church = Institution::new(1);
        church.receive(COIN, 300.0);
        let day = church.run_day(&data, &mut pops, &market, &Factuals::new());
        near(day.festival, 0.0);
        near(church.holding(COIN), 300.0);
    }

    #[test]
    fn record_research_for_the_market() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 100.0)]);
        pops.get_mut(&1).unwrap().property.insert(TIME, PopPRow::new(20.0));
        let market = market(&[1]);
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.services_good = Some(SERVICES);
        data.bureaucracy_time_per_household = 0.0;
        data.poor_gift_per_household = 0.0;
        data.festival_reserve_per_household = 1e12;
        let mut church = Institution::new(1);
        let day = church.run_day(&data, &mut pops, &market, &Factuals::new());
        near(day.priest_time(), 10.0);
        near(day.research, 0.5);
    }

    #[test]
    fn joined_church_sets_government_pull_broadly_across_all_listed_pops() {
        // Pop 1 is poor (receives gift), Pop 2 is wealthy (does not receive gift).
        let mut pops = pops(vec![pop(1, FAITH, 2.0, 0.0), pop(2, FAITH, 2.0, 100.0)]);
        let market = market(&[1, 2]);
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.tithe_rate = 0.0;
        data.poor_gift_per_household = 1.0;
        data.festival_reserve_per_household = 1e12;
        let mut church = Institution::new(1);
        church.nation_id = Some(1);
        church.receive(COIN, 50.0);

        church.run_day(&data, &mut pops, &market, &Factuals::new());
        assert_eq!(pops[&1].charity_pull, Some(FAITH), "poor recipient gets charity_pull");
        assert_eq!(pops[&2].charity_pull, None, "wealthy non-recipient does not get charity_pull");
        assert_eq!(pops[&1].government_pull, Some(FAITH), "poor recipient gets government_pull");
        assert_eq!(pops[&2].government_pull, Some(FAITH), "wealthy pop also gets government_pull");
    }

    #[test]
    fn guard_against_non_positive_services_per_time() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 100.0)]);
        pops.get_mut(&1).unwrap().property.insert(TIME, PopPRow::new(20.0));
        let market = market(&[1]);
        for bad in [0.0, -2.0, f64::NAN] {
            let mut data = InstitutionData::church(1, "church", FAITH);
            data.services_good = Some(SERVICES);
            data.services_per_time = bad;
            data.bureaucracy_time_per_household = 0.0;
            data.poor_gift_per_household = 0.0;
            data.festival_reserve_per_household = 1e12;
            let mut church = Institution::new(1);
            let day = church.run_day(&data, &mut pops, &market, &Factuals::new());
            assert!(day.services.is_finite() && day.services == 0.0);
            assert!(day.priest_time().is_finite());
        }
    }

    #[test]
    fn services_module_distributes_all_outputs_with_priced_outputs() {
        use crate::game::module::{Module, Price, PricedOutput};
        use crate::game::process::{Process, ProcessOutput, ProcessTag};

        const FREE_OUT: usize = 90;
        const PRICED_OUT: usize = 91;

        let mut pops = pops(vec![pop(1, FAITH, 10.0, 100.0)]);
        pops.get_mut(&1).unwrap().property.insert(TIME, PopPRow::new(20.0));
        let market = market(&[1]);

        let mut factuals = Factuals::new();
        let mut proc = Process::new(77, "liturgy", 0);
        proc.process_tags.push(ProcessTag::Institution);
        proc.outputs.push(ProcessOutput::new(FREE_OUT, 1.0, false));
        proc.outputs.push(ProcessOutput::new(PRICED_OUT, 0.5, false));
        factuals.processes.insert(77, proc);

        let mut data = InstitutionData::church(1, "church", FAITH);
        data.tithe_rate = 0.0;
        data.bureaucracy_time_per_household = 0.0;
        data.poor_gift_per_household = 0.0;
        data.festival_reserve_per_household = 1e12;
        data.modules.push(Module::Services {
            process: 77,
            outputs: vec![PricedOutput {
                good: PRICED_OUT,
                price: Some(Price::Static(2.0)),
            }],
            per_household: 1.0,
        });

        let mut church = Institution::new(1);
        church.receive(COIN, 100.0);
        let day = church.run_day(&data, &mut pops, &market, &factuals);

        // 10 households * 1.0 = 10 runs => 10 FREE_OUT (free) and 5 PRICED_OUT (sold at 2.0 = 10.0 coin).
        near(pops[&1].holding(FREE_OUT), 10.0);
        near(pops[&1].holding(PRICED_OUT), 5.0);
        near(day.charity_income, 10.0);
        near(day.services, 15.0);
    }

    #[test]
    fn default_church_without_festival_module_still_releases_excess_coin() {
        let mut pops = pops(vec![pop(1, FAITH, 10.0, 0.0), pop(2, FAITH, 10.0, 100.0)]);
        let market = market(&[1, 2]);
        let mut data = InstitutionData::church(1, "church", FAITH);
        data.poor_gift_per_household = 0.0;
        data.tithe_rate = 0.0;
        // No Module::Festival loaded; flat festival_reserve_per_household defaults to 10.0.
        let mut church = Institution::new(1);
        church.receive(COIN, 400.0);
        let day = church.run_day(&data, &mut pops, &market, &Factuals::new());
        near(day.festival, 200.0);
        near(church.holding(COIN), 200.0);
    }
}
